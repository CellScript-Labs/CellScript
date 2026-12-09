//! Actual CKB time admission for payments owned by the disposable fixture.

use super::{
    backend::{cell, prefixed, Backend},
    original_observation,
    protocol::deploy_and_fund,
    time_observation::{wallet_deadline_status, InputLowerBound, ReferencedHeader, SinceMetric, WalletDeadlineStatus},
};
use anyhow::{bail, ensure, Context, Result};
use cellscript_ckb_adapter::{recovery::RecoveryObservation, CkbSdkAcceptance};
use ckb_sdk::types::{Since, SinceType};
use ckb_types::{
    core::{EpochNumberWithFraction, HeaderView, TransactionView},
    packed,
    prelude::*,
    H256,
};
use serde_json::{json, Value};
use std::{
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LEAD_BLOCKS: u64 = 12;
const MAX_MINED_BLOCKS: usize = 128;

struct Spend {
    label: &'static str,
    signed: TransactionView,
    raw_since: u64,
    lower_bound: InputLowerBound,
    before: Value,
    last_immature: Value,
    admitted: Option<Value>,
}

pub fn run(node: &mut Backend) -> Result<()> {
    let [owner, recipient] = deploy_and_fund(node, &[], [(node.key_labels[0], 7), (node.key_labels[1], 1)])?;
    let birth = committed_header(node, &owner.funding[0].tx_hash())?;
    let initial_tip = tip(node)?;
    ensure!(initial_tip.hash() == birth.hash(), "the temporal fixture needs a freshly confirmed funding transaction");
    let epoch = birth.epoch();
    ensure!(epoch.index() + LEAD_BLOCKS < epoch.length(), "too little room in the fixture's initial epoch for the time probes");
    let absolute_epoch = EpochNumberWithFraction::new(epoch.number(), epoch.index() + LEAD_BLOCKS, epoch.length());
    let relative_epoch = EpochNumberWithFraction::new(0, LEAD_BLOCKS, epoch.length());
    let since = [
        ("absolute-block", Since::new(SinceType::BlockNumber, birth.number() + LEAD_BLOCKS, false)),
        ("relative-block", Since::new(SinceType::BlockNumber, LEAD_BLOCKS, true)),
        ("absolute-epoch", Since::new(SinceType::EpochNumberWithFraction, absolute_epoch.full_value(), false)),
        ("relative-epoch", Since::new(SinceType::EpochNumberWithFraction, relative_epoch.full_value(), true)),
        ("absolute-timestamp", Since::new(SinceType::Timestamp, birth.timestamp().div_ceil(1000) + 2, false)),
        ("relative-timestamp", Since::new(SinceType::Timestamp, 3, true)),
    ];
    let consensus = node.node.rpc("get_consensus", vec![])?;
    let rfc_0028_epoch = consensus["hardfork_features"]
        .as_array()
        .context("missing node hardfork inventory")?
        .iter()
        .find(|feature| feature["rfc"] == "0028")
        .context("node did not disclose RFC 0028 activation")?;
    let enabled: ckb_jsonrpc_types::EpochNumber = serde_json::from_value(rfc_0028_epoch["epoch_number"].clone())?;
    ensure!(enabled.value() <= epoch.number(), "relative time fixture requires the RFC 0028 creation-header timestamp rule");
    reject_reserved_since(node, &owner.funding[0], recipient.key)?;

    let mut probes = Vec::new();
    for ((label, typed), funding) in since.into_iter().zip(&owner.funding) {
        let raw_since = typed.value();
        let signed = payment(node, funding, recipient.key, raw_since, None)?;
        let lower_bound = InputLowerBound::decode(raw_since).map_err(|error| anyhow::anyhow!("SDK since decoding: {error:?}"))?;
        let before = match CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&signed) {
            Err(error) => rejection(error, "Immature(Inputs[0])")?,
            Ok(_) => bail!("{label} was admitted before its lower bound"),
        };
        let last_immature = json!({"tip":header_json(&initial_tip),"response":before});
        probes.push(Spend { label, signed, raw_since, lower_bound, before, last_immature, admitted: None });
    }

    let historical = payment(node, &owner.funding[6], owner.key, 0, Some(birth.hash()))?;
    let observed = ReferencedHeader::from_dependency(&historical, 0, &birth)
        .map_err(|error| anyhow::anyhow!("SDK header observation: {error:?}"))?;
    let wallet_start = clock_millis()?;
    let wallet_cutoff = wallet_start + 1_000;
    ensure!(wallet_deadline_status(wallet_start, wallet_cutoff) == WalletDeadlineStatus::Active, "wrong initial wallet status");
    let initial_admission = CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&historical)?;

    for _ in 0..MAX_MINED_BLOCKS {
        thread::sleep(Duration::from_millis(70));
        node.node.rpc("generate_block", vec![])?;
        node.node.wait_tx_pool_tip("time-probe")?;
        let current = tip(node)?;
        for probe in probes.iter_mut().filter(|probe| probe.admitted.is_none()) {
            match CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&probe.signed) {
                Ok(receipt) => {
                    ensure!(
                        probe.last_immature["tip"]["height"].as_u64() == current.number().checked_sub(1),
                        "did not observe the block before first pool admission"
                    );
                    let acknowledged = CkbSdkAcceptance::new(&node.rpc).send_transaction(&probe.signed)?;
                    ensure!(probe.signed.hash().as_slice() == acknowledged.as_bytes(), "node acknowledged different payment bytes");
                    probe.admitted = Some(json!({"tip":header_json(&current),"receipt":receipt,"acknowledged":acknowledged}));
                }
                Err(error) => {
                    probe.last_immature = json!({"tip":header_json(&current),"response":rejection(error, "Immature(Inputs[0])")?});
                }
            }
        }
        if probes.iter().all(|probe| probe.admitted.is_some()) {
            break;
        }
    }
    for probe in probes {
        let first_admission =
            probe.admitted.with_context(|| format!("{} did not mature inside the bounded mining window", probe.label))?;
        node.complete_submitted(&probe.signed, probe.label, json!({"tx_pool":first_admission["receipt"]}))?;
        let included = committed_header(node, &probe.signed.hash())?;
        let parent_median = median(node, &included.parent_hash())?;
        check_inclusion(probe.lower_bound, &birth, &included, parent_median)?;
        node.records.last_mut().context("missing temporal payment record")?["since_observation"] = json!({
            "raw_since":format!("0x{:016x}",probe.raw_since),
            "funding_creation":header_json(&birth),"initial_tip":header_json(&initial_tip),
            "immature_pool_response":probe.before,"last_immature":probe.last_immature,"first_pool_admission":first_admission,
            "included":header_json(&included),"parent_median_millis":parent_median,
        });
    }
    let later_tip = tip(node)?;
    let wallet_later = clock_millis()?;
    ensure!(
        wallet_deadline_status(wallet_later, wallet_cutoff) == WalletDeadlineStatus::Expired,
        "fixture wallet clock did not reach its cutoff"
    );
    ensure!(later_tip.number() > observed.block_number, "historical reference did not precede the current tip");
    let header = node.rpc.get_header(observed.hash.clone().into())?.context("node lost the historical header")?.into();
    ensure!(ReferencedHeader::from_dependency(&historical, 0, &header) == Ok(observed), "historical dependency changed");
    let later_admission = CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&historical)?;
    node.commit(&historical, "historical-header-dep-after-local-cutoff")?;
    let committed = committed_header(node, &historical.hash())?;
    node.records.last_mut().context("missing historical dependency record")?["historical_time_observation"] = json!({
        "wallet_start_millis":wallet_start,"wallet_cutoff_millis":wallet_cutoff,"wallet_after_millis":wallet_later,
        "wallet_deadline_status":"expired","header_dep":header_json(&birth),"later_tip":header_json(&later_tip),
        "initial_admission":initial_admission,"later_admission":later_admission,"included":header_json(&committed),
        "same_signed_bytes_at_both_admission_checks":true,
    });
    Ok(())
}

fn payment(node: &Backend, input: &packed::OutPoint, key: u8, since: u64, header: Option<packed::Byte32>) -> Result<TransactionView> {
    let change = cell(node.owner(key), None, vec![]);
    let unsigned = node.build(std::slice::from_ref(input), vec![change], 0, vec![])?;
    let input = unsigned.inputs().get(0).context("missing payment input")?.as_builder().since(since).build();
    let tx = unsigned.as_advanced_builder().set_inputs(vec![input]).set_header_deps(header.into_iter().collect()).build();
    node.sign(&tx)
}

fn rejection(error: ckb_sdk::RpcError, expected: &str) -> Result<Value> {
    let ckb_sdk::RpcError::Rpc(response) = error else { bail!("temporal candidate failed outside node preflight: {error}") };
    let response = serde_json::to_value(response)?;
    let details = response["data"].as_str().unwrap_or_default();
    ensure!(response["code"] == -302 && details.contains(expected), "temporal candidate failed for another reason: {response}");
    Ok(response)
}

fn reject_reserved_since(node: &mut Backend, funding: &packed::OutPoint, recipient: u8) -> Result<()> {
    const RESERVED_FLAG: u64 = 0x0100_0000_0000_0000;
    ensure!(InputLowerBound::decode(RESERVED_FLAG).is_err(), "SDK admitted a reserved since flag");
    let tx = payment(node, funding, recipient, RESERVED_FLAG, None)?;
    let error = match CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&tx) {
        Err(error) => rejection(error, "InvalidSince(Inputs[0])")?,
        Ok(_) => bail!("node admitted a reserved since flag"),
    };
    let (output, data) = node.refresh(funding)?;
    node.records.push(json!({"case":"reserved-since-flag","status":"node-rejected","raw_since":format!("0x{RESERVED_FLAG:016x}"),
        "node_error":error,"transaction":prefixed(tx.data().as_slice()),
        "raw_transaction_hash":prefixed(tx.hash().as_slice()),
        "serialized_transaction_hash":prefixed(&ckb_hash::blake2b_256(tx.data().as_slice())),
        "inputs":[{"out_point":prefixed(funding.as_slice()),"output":prefixed(output.as_slice()),"data":prefixed(&data)}]}));
    Ok(())
}

fn check_inclusion(bound: InputLowerBound, birth: &HeaderView, included: &HeaderView, parent_median: u64) -> Result<()> {
    use InputLowerBound::{Absolute, Disabled, Relative};
    use SinceMetric::{BlockNumber, EpochFraction, TimestampSeconds};
    let mature = match bound {
        Absolute(BlockNumber(height)) => included.number() >= height,
        Relative(BlockNumber(count)) => included.number() >= birth.number() + count,
        Absolute(EpochFraction(epoch)) => included.epoch().to_rational() >= epoch.normalize().to_rational(),
        Relative(EpochFraction(delay)) => {
            included.epoch().to_rational() >= birth.epoch().to_rational() + delay.normalize().to_rational()
        }
        Absolute(TimestampSeconds(seconds)) => parent_median >= seconds * 1000,
        Relative(TimestampSeconds(seconds)) => parent_median >= birth.timestamp() + seconds * 1000,
        Disabled => false,
    };
    ensure!(mature, "included payment did not meet its decoded lower bound: {bound:?}");
    Ok(())
}

pub(super) fn committed_header(node: &Backend, tx: &packed::Byte32) -> Result<HeaderView> {
    let status = node.node.rpc("get_transaction", vec![json!(prefixed(tx.as_slice()))])?;
    let RecoveryObservation::Included(inclusion) = original_observation(&status)? else { bail!("payment was not included") };
    let header: HeaderView = node.rpc.get_header(inclusion.block_hash.clone())?.context("missing inclusion header")?.into();
    ensure!(
        header.hash().as_slice() == inclusion.block_hash.as_bytes() && header.number() == inclusion.block_number,
        "header bytes do not match their inclusion coordinates"
    );
    Ok(header)
}

fn tip(node: &Backend) -> Result<HeaderView> {
    let observed = node.rpc.get_tip_header()?;
    let hash = observed.hash.clone();
    let header: HeaderView = observed.into();
    ensure!(header.hash().as_slice() == hash.as_bytes(), "tip header differs from the observed hash");
    Ok(header)
}

fn median(node: &Backend, hash: &packed::Byte32) -> Result<u64> {
    let hash: H256 = hash.clone().into();
    Ok(node.rpc.get_block_median_time(hash)?.context("missing canonical parent median")?.value())
}

fn header_json(header: &HeaderView) -> Value {
    json!({"hash":prefixed(header.hash().as_slice()),"height":header.number(),"timestamp_millis":header.timestamp(),
        "epoch":header.epoch().number(),"epoch_index":header.epoch().index(),"epoch_length":header.epoch().length()})
}

fn clock_millis() -> Result<u64> {
    Ok(u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?)
}
