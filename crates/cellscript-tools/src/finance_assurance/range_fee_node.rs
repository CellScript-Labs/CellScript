//! Compare the live policy, trader and LP accounting in signed range swaps.

use super::{
    super::{
        delegated_settlement::{reserve_amount, word},
        hex0x, hex_field, offline_report,
    },
    *,
};
use ckb_types::{packed, prelude::*};

#[path = "range_fee_claim_node.rs"]
mod claims;
#[path = "range_extension_node.rs"]
mod extension;
#[path = "range_extension_pair_node.rs"]
mod pair;
#[path = "range_fee_vault_node.rs"]
mod vault;

const INITIAL: &str = "range-fee-initial-base";
const OVERRIDE: &str = "range-fee-exact-output-override";
const UPDATED: &str = "range-fee-updated-base";
const EXTENSION_A: &str = "range-extension-exact-input-a";
const EXTENSION_B: &str = "range-extension-exact-output-b";
const PREFUND: &str = "range-extension-prefund";
const WITHDRAW: &str = "range-extension-withdraw";
const GENESIS: &str = "range-fee-genesis";
const POLICY_OPEN: &str = "range-fee-open-policy";
const POLICY_UPDATE: &str = "range-fee-update-policy";
const PARTIAL_COLLECTION: &str = "range-treasury-partial-collection";
const SINGLE_COLLECTION: &str = "range-treasury-single-asset-collection";
const FINAL_COLLECTION: &str = "range-treasury-final-collection";
const BOOTSTRAP: &str = "disposable-miner-bootstrap-code-deployment-and-untyped-signed-wallet-funding";
const SIGNING_CODE: &str = "0x709f3fda12f561cfacf92273c57a98fede188a3f1a59b1f888d113f9cce08649";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Treasury {
    share: u64,
    beneficiary: [u8; 32],
}

struct Policy {
    tip: packed::OutPoint,
    output: packed::CellOutput,
    network: [u8; 32],
    revision: u64,
    rates: [u64; 2],
    treasury: Option<Treasury>,
}

fn signed(case: &Value) -> Result<packed::Transaction> {
    let transaction = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    ensure!(hex_field(case, "raw_transaction_hash")? == transaction.raw().calc_tx_hash().as_slice(), "transaction identity differs");
    Ok(transaction)
}

fn policy(case: &Value, previous: Option<&Policy>, code: &Value, treasury: bool) -> Result<Policy> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let output = raw.outputs().get(0).context("missing successor policy")?;
    let script = output.type_().to_opt().context("missing fee policy Type")?;
    let owner = output.lock();
    let data = raw.outputs_data().get(0).context("missing fee policy data")?.raw_data();
    ensure!(
        data.len() == (if treasury { 96 } else { 56 })
            && *code == hex0x(script.code_hash().as_slice())
            && script.hash_type().as_slice() == [4]
            && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
            && owner.hash_type().as_slice() == [4],
        "incorrect live policy Type, data or governance Lock"
    );
    let witness = tx.witnesses().get(0).context("missing signing witness")?.raw_data();
    ensure!(
        packed::WitnessArgs::from_slice(&witness)?.lock().to_opt().is_some_and(|signature| signature.raw_data().len() == 65),
        "policy case lacks a standard signature witness"
    );
    let point = packed::OutPoint::new(raw.calc_tx_hash(), 0u32);
    let actual = Policy {
        tip: point,
        output,
        network: data[..32].try_into()?,
        revision: word(&data, 32)?,
        rates: [word(&data, 40)?, word(&data, 48)?],
        treasury: if treasury { Some(Treasury { share: word(&data, 56)?, beneficiary: data[64..96].try_into()? }) } else { None },
    };
    if let Some(previous) = previous {
        ensure!(
            raw.inputs().get(0).context("missing prior fee policy")?.previous_output() == previous.tip
                && actual.output == previous.output
                && actual.network == previous.network
                && actual.treasury == previous.treasury
                && previous.revision.checked_add(1) == Some(actual.revision),
            "policy update changes authority, identity, capacity, network or revision"
        );
    } else {
        let fee_payer = raw.inputs().get(0).context("missing initial fee policy input")?;
        let origin = crate::crypto::ckb_blake2b256(&[fee_payer.as_slice(), &0u64.to_le_bytes()].concat())?;
        ensure!(script.args().raw_data().as_ref() == origin, "fee policy Type does not commit its opening input");
        ensure!(
            actual.revision == 0
                && actual.rates == (if treasury { [800, 900] } else { [0, 0] })
                && actual.treasury.is_none_or(|value| value.share == 7500
                    && value.beneficiary != [0; 32]
                    && value.beneficiary.as_slice() != actual.output.lock().calc_script_hash().as_slice()),
            "unexpected opening fee policy"
        );
    }
    Ok(actual)
}

fn resolved_inputs(case: &Value, raw: &packed::RawTransaction) -> Result<Vec<(packed::CellOutput, Vec<u8>)>> {
    let previous = case["inputs"].as_array().context("missing resolved range inputs")?;
    ensure!(previous.len() == raw.inputs().len(), "incomplete signed predecessor inventory");
    raw.inputs()
        .into_iter()
        .zip(previous)
        .map(|(input, previous)| {
            ensure!(hex_field(previous, "out_point")? == input.previous_output().as_slice(), "incorrect resolved predecessor");
            Ok((packed::CellOutput::from_slice(&hex_field(previous, "output")?)?, hex_field(previous, "data")?))
        })
        .collect()
}

fn protocols(pool_data: &[u8]) -> Result<[u128; 2]> {
    ensure!(pool_data.len() == 504, "unexpected PoolState length");
    Ok([reserve_amount(&pool_data[336..])?, reserve_amount(&pool_data[352..])?])
}

fn require_policy(raw: &packed::RawTransaction, policy: &Policy) -> Result<()> {
    ensure!(
        raw.cell_deps().into_iter().any(|dep| dep.out_point() == policy.tip && dep.dep_type().as_slice() == [0]),
        "missing current policy CellDep"
    );
    Ok(())
}

fn check_live_fee_quote(
    case: &Value,
    raw: &packed::RawTransaction,
    policy: &Policy,
    pool_input: usize,
    prior: &[u8],
    rate: u64,
) -> Result<()> {
    let quote = &case["live_fee_quote"];
    // Previous node reports had signed policy evidence without an SDK observation.
    if quote.is_null() {
        return Ok(());
    }
    let pool = raw.inputs().get(pool_input).context("missing quoted pool predecessor")?.previous_output();
    let code = packed::OutPoint::from_slice(&hex_field(quote, "policy_executable")?)?;
    ensure!(
        hex_field(quote, "pool")? == pool.as_slice()
            && hex_field(quote, "tick_root")? == prior[240..272]
            && hex_field(quote, "policy")? == policy.tip.as_slice()
            && code != policy.tip
            && raw.cell_deps().into_iter().any(|dep| dep.out_point() == code && dep.dep_type().as_slice() == [0])
            && quote["revision"] == policy.revision
            && quote["rate_bps"] == rate
            && quote["share_bps"] == policy.treasury.map_or(0, |terms| terms.share)
            && quote["beneficiary"] == json!(policy.treasury.map(|terms| hex0x(&terms.beneficiary))),
        "live fee quote differs from the signed pool, policy dependency or applied rate"
    );
    check_quote_reference(case, &quote["reference"], &policy.network)
}

fn check_quote_reference(case: &Value, reference: &Value, network: &[u8; 32]) -> Result<()> {
    let committed = case["commitment"]["block_number"]
        .as_str()
        .and_then(|height| height.strip_prefix("0x"))
        .and_then(|height| u64::from_str_radix(height, 16).ok())
        .context("missing fee commitment height")?;
    ensure!(
        reference["confirmed"] == true
            && hex_field(reference, "genesis")? == network.as_slice()
            && hex_field(reference, "block_hash")?.len() == 32
            && reference["block_number"].as_u64().is_some_and(|height| height < committed),
        "live fee quote lacks a confirmed reference before commitment"
    );
    Ok(())
}

fn witness_args(tx: &packed::Transaction, index: usize) -> Result<packed::WitnessArgs> {
    let witness = tx.witnesses().get(index).context("missing signed witness")?.raw_data();
    Ok(packed::WitnessArgs::from_slice(&witness)?)
}

fn require_beneficiary(tx: &packed::Transaction, funding: &packed::CellOutput, data: &[u8], treasury: Treasury) -> Result<()> {
    let owner = funding.lock();
    ensure!(
        funding.type_().is_none()
            && data.is_empty()
            && owner.calc_script_hash().as_slice() == treasury.beneficiary
            && owner.hash_type().as_slice() == [4]
            && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE,
        "collection must spend the beneficiary's standard signing Cell"
    );
    ensure!(witness_args(tx, 3)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65), "beneficiary signature missing");
    Ok(())
}

fn trade(
    case: &Value,
    policy: &Policy,
    expected_mode: u64,
    vault: Option<&mut vault::Vault>,
    extension: Option<(&mut extension::Ledger, Option<&mut claims::Ledger>)>,
) -> Result<Value> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let external = vault.is_some();
    let shape = (raw.inputs().len(), raw.outputs().len());
    let adjusts_fees = extension.is_some();
    let claims = (56..=59).contains(&expected_mode);
    let (pool_input, pool_output, holder, receipt_slot, payout_slot, refund_slot) =
        if claims { (3, 4, 2, 7, 2, 3) } else { (0, 0, 3, 3, 4, 5) };
    ensure!(
        if claims {
            shape == (10, 13) && adjusts_fees
        } else if adjusts_fees {
            shape == (8, 10)
        } else {
            shape == (5, 7) || (external && shape == (8, 10))
        },
        "unexpected signed trade layout"
    );
    ensure!(raw.outputs().len() == raw.outputs_data().len(), "incomplete signed trade output data");
    require_policy(&raw, policy)?;
    let inputs = resolved_inputs(case, &raw)?;
    let outputs = raw.outputs().into_iter().zip(raw.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let (state, before) = &inputs[pool_input];
    let (successor, after) = &outputs[pool_output];
    let (funding, balance) = &inputs[holder];
    let (receipt, order) = &outputs[receipt_slot];
    let (payout, paid) = &outputs[payout_slot];
    let (refund, change) = &outputs[refund_slot];
    let owner = funding.lock();
    let pool = state.type_().to_opt().context("missing Pool Type")?.calc_script_hash();
    let policy_type = policy.output.type_().to_opt().context("missing authenticated fee policy Type")?;
    ensure!(
        *state == *successor
            && before.len() == 504
            && after.len() == 504
            && before[..200] == after[..200]
            && before[64..96] == policy.network
            && &before[128..160] == policy_type.calc_script_hash().as_slice()
            && word(before, 168)?
                == (if external {
                    3
                } else if policy.treasury.is_some() {
                    2
                } else {
                    1
                })
            && word(before, 192)? == 1
            && before[368..432] == after[368..432]
            && before[464..496] == after[464..496]
            && word(before, 496)?.checked_add(1) == Some(word(after, 496)?),
        "range successor changes the immutable scope or unrelated balances"
    );
    ensure!(
        order.len() == 104
            && &order[..32] == pool.as_slice()
            && &order[32..64] == owner.calc_script_hash().as_slice()
            && word(order, 64)? == expected_mode
            && receipt.lock() == owner
            && payout.lock() == owner
            && (claims || (*refund == *funding && change.len() == 16))
            && balance.len() == 16
            && paid.len() == 16,
        "signed order or wallet binding differs"
    );
    let (sold, exact_output) = (usize::from(!expected_mode.is_multiple_of(2)), expected_mode % 4 >= 2);
    let cap = word(before, 176)?;
    let (specified, limit) = (u128::from(word(order, 72)?), u128::from(word(order, 80)?));
    let tape = witness_args(&tx, shape.0.max(shape.1) + pool_output)?.output_type().to_opt().context("missing fee tape")?.raw_data();
    let (gross, adjustment) = if let Some((extension, claim)) = extension {
        let route = &case["live_fee_quote"]["route_extension"];
        let (gross, observation) = extension.trade(&tx, &inputs, sold, &tape, claim, route)?;
        (gross, Some(observation))
    } else {
        (reserve_amount(balance)?.checked_sub(reserve_amount(change)?).context("wallet balance increased")?, None)
    };
    let amount_out = reserve_amount(paid)?;
    ensure!(
        gross > 0
            && amount_out > 0
            && if exact_output { amount_out == specified && gross <= limit } else { gross <= specified && amount_out >= limit },
        "settlement violates the signed limits"
    );
    let fees = |bytes: &[u8], asset: usize| reserve_amount(&bytes[304 + 16 * asset..]);
    let principal = |bytes: &[u8], asset: usize| reserve_amount(&bytes[272 + 16 * asset..]);
    let fee = fees(after, sold)?.checked_sub(fees(before, sold)?).context("accrued LP fees fell")?;
    let net = principal(after, sold)?.checked_sub(principal(before, sold)?).context("sold principal fell")?;
    let prior_protocol = protocols(before)?;
    let next_protocol = protocols(after)?;
    let accrued = if let Some(vault) = vault {
        ensure!(
            vault.pool == pool && prior_protocol == [0; 2] && next_protocol == [0; 2],
            "independent custody changes the pool protocol liabilities"
        );
        let accrued = gross
            .checked_sub(net)
            .and_then(|remaining| remaining.checked_sub(fee))
            .context("pool credits exceed signed wallet debit")?;
        if accrued == 0 {
            ensure!(shape == (5, 7), "zero fee must not spend the independent vault");
        } else {
            ensure!(shape == (8, 10), "positive protocol fee requires the independent vault");
            let mut balances = vault.balances;
            balances[sold] = balances[sold].checked_add(accrued).context("vault balance overflow")?;
            vault.advance(&raw, &inputs, (5, 6), balances)?;
        }
        accrued
    } else {
        next_protocol[sold].checked_sub(prior_protocol[sold]).context("protocol fee inventory fell during a swap")?
    };
    let pool_credit = if external { gross - accrued } else { gross };
    ensure!(
        net.checked_add(fee).and_then(|sum| sum.checked_add(accrued)) == Some(gross)
            && next_protocol[1 - sold] == prior_protocol[1 - sold]
            && principal(before, 1 - sold)?.checked_sub(principal(after, 1 - sold)?) == Some(amount_out)
            && fees(before, 1 - sold)? == fees(after, 1 - sold)?,
        "wallet and position accounting diverge"
    );
    for (asset, output) in [refund, payout].into_iter().enumerate() {
        let asset = if asset == 0 { sold } else { 1 - sold };
        let (prior, contents) = &inputs[pool_input + 1 + asset];
        let (next, result) = &outputs[pool_output + 1 + asset];
        let ty = prior.type_().to_opt().context("untyped pool reserve")?;
        let opening = reserve_amount(contents)?;
        ensure!(
            prior == next
                && contents.len() == 112
                && result.len() == 112
                && contents[16..] == result[16..]
                && ((claims && asset == sold) || output.type_().to_opt() == Some(ty.clone()))
                && ty.calc_script_hash().as_slice() == &before[asset * 32..(asset + 1) * 32]
                && (if asset == sold { opening.checked_add(pool_credit) } else { opening.checked_sub(amount_out) })
                    == Some(reserve_amount(result)?),
            "physical reserve transition differs from the signed wallet trade"
        );
    }
    let rate = word(&tape, 8)?;
    let header = if adjusts_fees {
        64
    } else if policy.treasury.is_some() {
        24
    } else {
        16
    };
    ensure!(
        policy.revision == word(&tape, 0)?
            && rate == policy.rates[usize::from(exact_output)]
            && policy.rates.into_iter().all(|bps| bps <= cap)
            && tape.len() > header
            && (tape.len() - header).is_multiple_of(1066),
        "effective rate or revision differs from the signed policy dependency"
    );
    check_live_fee_quote(case, &raw, policy, pool_input, before, rate)?;
    let route = &case["live_fee_quote"];
    if !route["route_amounts"].is_null() || !route["route_protocol_fee"].is_null() {
        ensure!(
            route["route_amounts"] == json!([gross, amount_out]) && route["route_protocol_fee"] == json!(accrued),
            "live governed route amounts or protocol fee differ from signed settlement"
        );
    }
    if let Some(terms) = policy.treasury {
        let max_cut = (fee + accrued) * u128::from(terms.share) / 10_000;
        let steps = (tape.len() - header) / 1066;
        ensure!(
            word(&tape, 16)? == terms.share && accrued <= max_cut && max_cut - accrued < steps as u128,
            "protocol accrual is outside the per-step rounding bounds"
        );
    } else {
        ensure!(accrued == 0, "ordinary governed swaps accrued protocol fees");
    }
    let mut bounds = [word(before, 216)?, word(after, 216)?];
    bounds.sort_unstable();
    let mut root = &before[240..272];
    let mut crossings = Vec::new();
    for step in tape[header..].chunks_exact(1066) {
        let next = &step[1034..];
        let tick = word(step, 0)?;
        // The fee-growth opening can be unchanged on a zero-fee crossing.
        if bounds[0] < tick && tick <= bounds[1] {
            crossings.push(tick);
        } else {
            ensure!(next == root, "tick root changed outside the crossed interval");
        }
        root = next;
    }
    ensure!(root == &after[240..272], "incorrect successor tick root");
    let mut observation = json!({"revision":policy.revision,"bps":rate,"gross":gross,"payout":amount_out,
        "lp_fee":fee,"crossings":crossings,"tick_root":hex0x(root)});
    if policy.treasury.is_some() {
        observation["protocol_fee"] = json!(accrued);
    }
    if let Some(adjustment) = adjustment {
        observation["extension"] = adjustment;
    }
    Ok(observation)
}

fn collection(case: &Value, previous: &Value, policy: &Policy, ledger: Option<&mut claims::Ledger>) -> Result<Value> {
    let treasury = policy.treasury.context("missing treasury terms")?;
    let tx = signed(case)?;
    let raw = tx.raw();
    let predecessor = signed(previous)?.raw();
    ensure!(
        raw.inputs().len() >= 4 && raw.outputs().len() >= 7 && raw.outputs().len() == raw.outputs_data().len(),
        "unexpected in-pool collection layout"
    );
    if ledger.is_none() {
        ensure!(raw.inputs().len() == 4 && raw.outputs().len() == 7, "unexpected wallet collection layout");
    }
    require_policy(&raw, policy)?;
    let inputs = resolved_inputs(case, &raw)?;
    let state_index = u32::from(raw.inputs().get(0).context("missing collection predecessor")?.previous_output().index()) as usize;
    for (index, input) in raw.inputs().into_iter().take(3).enumerate() {
        let (previous, data) = &inputs[index];
        let index = state_index + index;
        ensure!(
            input.previous_output() == packed::OutPoint::new(predecessor.calc_tx_hash(), index as u32)
                && predecessor.outputs().get(index).as_ref() == Some(previous)
                && predecessor.outputs_data().get(index).is_some_and(|bytes| bytes.raw_data().as_ref() == data),
            "collection spends a different pool successor"
        );
    }
    let outputs = raw.outputs().into_iter().zip(raw.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let (state, before) = &inputs[0];
    let (next_state, after) = &outputs[0];
    let (funding, funding_data) = &inputs[3];
    let (receipt, command) = &outputs[3];
    let owner = funding.lock();
    let pool = state.type_().to_opt().context("missing collected pool Type")?.calc_script_hash();
    let opening = protocols(before)?;
    let closing = protocols(after)?;
    ensure!(
        *state == *next_state
            && before[..336] == after[..336]
            && before[368..496] == after[368..496]
            && word(before, 496)?.checked_add(1) == Some(word(after, 496)?),
        "collection changed principal, positions, tick history or another liability"
    );
    require_beneficiary(&tx, funding, funding_data, treasury)?;
    let receipt_type = receipt.type_().to_opt().context("collection receipt is untyped")?;
    let receipt_code = predecessor
        .outputs()
        .get(state_index + 3)
        .and_then(|output| output.type_().to_opt())
        .context("missing predecessor receipt")?
        .code_hash();
    let previous_pool = raw.inputs().get(0).context("missing collection predecessor")?.previous_output();
    let receipt_args = crate::crypto::ckb_blake2b256(&[pool.as_slice(), previous_pool.as_slice()].concat())?;
    ensure!(
        receipt_type.code_hash() == receipt_code
            && receipt_type.hash_type().as_slice() == [4]
            && receipt_type.args().raw_data().as_ref() == receipt_args
            && receipt.lock() == owner
            && command.len() == 104
            && &command[..32] == pool.as_slice()
            && command[32..64] == treasury.beneficiary
            && word(command, 64)? == 44 + u64::from(ledger.is_some())
            && command[88..104] == [0; 16],
        "collection changed beneficiary or used the wrong receipt"
    );
    let amounts = [word(command, 72)?, word(command, 80)?].map(u128::from);
    ensure!(amounts != [0; 2], "collected no fees");
    if let Some(ledger) = ledger {
        ledger.deposit(&tx, &inputs, 4, &owner, amounts)?;
    } else {
        for (asset, amount) in amounts.into_iter().enumerate() {
            let (payout, paid) = &outputs[4 + asset];
            let reserve = &inputs[1 + asset].0;
            let sent = if amount == 0 {
                ensure!(payout.type_().is_none() && paid.is_empty(), "unexpected zero payout Cell");
                0
            } else {
                ensure!(reserve.type_().is_some() && payout.type_() == reserve.type_() && paid.len() == 16, "wrong paid asset");
                reserve_amount(paid)?
            };
            ensure!(payout.lock() == owner && sent == amount, "incorrect wallet payout");
        }
    }
    for (asset, amount) in amounts.into_iter().enumerate() {
        let (reserve, resolved) = &inputs[1 + asset];
        let (next_reserve, retained) = &outputs[1 + asset];
        ensure!(
            opening[asset].checked_sub(amount) == Some(closing[asset])
                && reserve == next_reserve
                && resolved.len() == 112
                && retained.len() == 112
                && resolved[16..] == retained[16..]
                && reserve_amount(resolved)?.checked_sub(amount) == Some(reserve_amount(retained)?),
            "beneficiary collection does not reconcile to the reserve delta"
        );
    }
    Ok(json!({"opening":opening,"paid":amounts,"closing":closing,"tick_root":hex0x(&after[240..272])}))
}

fn extension_executables(cases: &BTreeMap<&str, &Value>, programs: &Value) -> Result<(packed::OutPoint, Option<packed::OutPoint>)> {
    let vault = programs["concentrated-extension"].as_str().context("missing deployed extension executable hash")?;
    let child = programs["concentrated-extension-child"].as_str();
    let mut found = bootstrap_executables(cases, [Some(vault), child].into_iter().flatten().collect::<Vec<_>>().as_slice())?;
    Ok((
        found.remove(vault).context("missing deployed extension executable")?,
        child.map(|hash| found.remove(hash).context("missing deployed child executable")).transpose()?,
    ))
}

fn bootstrap_executables(cases: &BTreeMap<&str, &Value>, hashes: &[&str]) -> Result<BTreeMap<String, packed::OutPoint>> {
    let mut found = BTreeMap::new();
    for (name, case) in cases {
        if !name.starts_with(BOOTSTRAP) {
            continue;
        }
        ensure!(case["status"] == "node-committed", "missing confirmed extension deployment");
        let raw = signed(case)?.raw();
        for (slot, data) in raw.outputs_data().into_iter().enumerate() {
            let data = data.raw_data();
            if data.is_empty() {
                continue;
            }
            let digest = hex0x(&crate::crypto::ckb_blake2b256(&data)?);
            if hashes.contains(&digest.as_str()) {
                let point = packed::OutPoint::new(raw.calc_tx_hash(), u32::try_from(slot)?);
                ensure!(found.insert(digest, point).is_none(), "multiple deployed copies of an extension executable");
            }
        }
    }
    Ok(found)
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let lane = developer["selected_lane"].as_str().context("missing concentrated fee lane")?;
    if matches!(lane, "concentrated-extension-pair-type" | "concentrated-extension-pair-child") {
        return pair::check(developer_dir, architect_dir, developer, architect, cellc, false);
    }
    if matches!(lane, "concentrated-mixed-extension-type" | "concentrated-mixed-extension-child") {
        return pair::check(developer_dir, architect_dir, developer, architect, cellc, true);
    }
    let external = matches!(lane, "concentrated-independent-treasury" | "concentrated-independent-claims");
    let pays_claims = matches!(lane, "concentrated-protocol-claims" | "concentrated-independent-claims");

    let claim_extension = matches!(lane, "concentrated-claim-extension-type" | "concentrated-claim-extension-child");
    let pays_extension = claim_extension || matches!(lane, "concentrated-extension-type" | "concentrated-extension-child");
    let treasury = external || pays_claims || pays_extension || lane == "concentrated-protocol-treasury";
    let mut replays = Vec::new();
    let mut cases = BTreeMap::new();
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing governed case name")?;
        ensure!(
            execution_observation(dev.clone()) == execution_observation(arc.clone()),
            "{name}: signed bytes or node observations differ"
        );
        ensure!(cases.insert(name, dev).is_none(), "repeated fee case {name}");
        if compare_bundle(dev, arc, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: bundle lacks commitment");
            replays.push(dev);
        }
    }
    let collection_verifier = if external { "concentrated-fee-vault" } else { "concentrated-swap" };
    let owner_verifier = if pays_claims { "claims" } else { collection_verifier };
    let rejected_treasury = [
        ("range-treasury-rejects-diverted-payment", owner_verifier, 47),
        ("range-treasury-rejects-governor-collection", owner_verifier, 47),
        ("range-treasury-rejects-excess-collection", collection_verifier, 5),
    ];
    for (name, program, exit) in [
        ("range-fee-rejects-governor-change", "concentrated-fee-policy", 47),
        ("range-fee-rejects-stale-revision", "concentrated-swap", 5),
        ("range-fee-rejects-missing-policy", "concentrated-swap", 5),
    ]
    .into_iter()
    .chain(rejected_treasury.into_iter().filter(|_| treasury))
    .chain(
        [
            ("range-extension-rejects-low-debit-cap", "concentrated-extension", 5),
            ("range-extension-rejects-excess-charge", "concentrated-extension", 5),
            ("range-extension-rejects-unfunded-rebate", "concentrated-extension", 5),
            ("range-extension-rejects-noncanonical-zero", "concentrated-extension", 5),
        ]
        .into_iter()
        .filter(|_| pays_extension),
    )
    .chain(claim_extension.then_some(("range-extension-rejects-diverted-claim-rebate", "concentrated-extension", 47)))
    {
        let case = cases.get(name).with_context(|| format!("missing {name}"))?;
        let reported = &case["expected_verifiers"];
        let programs = if program == "claims" && reported == &json!([collection_verifier, program]) {
            vec![collection_verifier, program]
        } else {
            vec![program]
        };
        let expected_hashes = programs.iter().map(|name| &developer["protocol_elf_hashes"][*name]).collect::<Vec<_>>();
        let reason = case["observation"]["reason"].as_str().context("missing signed Script rejection reason")?.to_ascii_lowercase();
        ensure!(
            case["status"] == "node-dry-run-rejected"
                && case["submitted"] == false
                && *reported == json!(programs)
                && case["expected_verifier_code_hashes"] == json!(expected_hashes)
                && expected_hashes.iter().any(|hash| hash
                    .as_str()
                    .and_then(|bytes| bytes.strip_prefix("0x"))
                    .is_some_and(|bytes| bytes.len() == 64 && reason.contains(bytes)))
                && case["observation"]["matched_expected"] == true
                && case["observation"]["expected"]["error_code"] == exit,
            "{name}: missing signed verifier rejection"
        );
    }
    let fee_code = &developer["protocol_elf_hashes"]["concentrated-fee-policy"];
    let has_live_reader = developer["application_compiled_source_hashes"]["finance_client/concentrated_fee_quotes.rs"].is_string();
    let has_governed_route = developer["application_compiled_source_hashes"]["finance_client/governed_route.rs"].is_string();
    let has_extension_route =
        developer["application_compiled_source_hashes"]["finance_client/concentrated_extension_quotes.rs"].is_string();
    let committed = |name: &str| {
        let case = cases.get(name).copied().context("missing governed fee settlement")?;
        ensure!(replays.contains(&case), "{name}: missing paired committed governed bundle");
        if has_live_reader && matches!(name, INITIAL | OVERRIDE | UPDATED | EXTENSION_A | EXTENSION_B) {
            ensure!(case["live_fee_quote"].is_object(), "{name}: missing live fee quote");
        }
        if has_governed_route
            && (!pays_extension || has_extension_route)
            && matches!(name, INITIAL | OVERRIDE | UPDATED | EXTENSION_A | EXTENSION_B)
        {
            let route = &case["live_fee_quote"];
            ensure!(
                route["route_amounts"].is_array() && route["route_protocol_fee"].is_number(),
                "{name}: missing live governed route amounts or protocol fee"
            );
        }
        Ok(case)
    };
    let first = policy(committed(POLICY_OPEN)?, None, fee_code, treasury)?;
    let policy_update = committed(POLICY_UPDATE)?;
    let updated = policy(policy_update, Some(&first), fee_code, treasury)?;
    let refresh = &policy_update["live_policy_refresh"];
    ensure!(!has_live_reader || refresh.is_object(), "missing live policy replacement observation");
    if !refresh.is_null() {
        ensure!(
            hex_field(refresh, "retired")? == first.tip.as_slice()
                && hex_field(refresh, "current")? == updated.tip.as_slice()
                && refresh["revision"] == updated.revision
                && refresh["old_dependency"] == "unavailable",
            "policy refresh differs from the signed policy replacement"
        );
    }
    if pays_extension {
        let executables = has_extension_route.then(|| extension_executables(&cases, &developer["protocol_elf_hashes"])).transpose()?;
        let mut ledger = extension::Ledger::open(committed(GENESIS)?, &first, &developer["protocol_elf_hashes"])?;
        let prefund_case = committed(PREFUND)?;
        let prefund = ledger.manage(prefund_case, committed("range-extension-seed-wallet")?, [1, 3], [8, 40])?;
        let mut claim = if claim_extension {
            let openings = [committed("range-extension-open-claim-a")?, committed("range-extension-open-claim-b")?];
            let mut claim = claims::Ledger::open(openings, committed(GENESIS)?, &first, &developer["protocol_elf_hashes"], true)?;
            claim.fund_extension(committed("range-extension-fund-claim-a")?, 0, 103, openings[0])?;
            claim.fund_extension(committed("range-extension-fund-claim-b")?, 1, 150, openings[1])?;
            Some(claim)
        } else {
            None
        };
        let mut observed = Vec::new();
        let mut previous = committed("range-fee-adjacent-position")?;
        let mut previous_index = 0;
        for (name, mode, policy) in [
            (INITIAL, 53, &first),
            (OVERRIDE, 54, &updated),
            (UPDATED, 53, &updated),
            (EXTENSION_A, 52, &updated),
            (EXTENSION_B, 55, &updated),
        ] {
            let case = committed(name)?;
            let raw = signed(case)?.raw();
            if let Some((vault, child)) = &executables {
                let route = &case["live_fee_quote"]["route_extension"];
                let dependency = |point: &packed::OutPoint| {
                    raw.cell_deps().into_iter().any(|dep| dep.out_point() == *point && dep.dep_type().as_slice() == [0])
                };
                ensure!(
                    hex_field(route, "executable")? == vault.as_slice()
                        && route["child"] == json!(child.as_ref().map(|point| hex0x(point.as_slice())))
                        && dependency(vault)
                        && child.as_ref().is_none_or(dependency),
                    "{name}: live extension executables differ from the deployed signed dependencies"
                );
            }
            let predecessor = signed(previous)?.raw();
            let previous_hash = predecessor.calc_tx_hash();
            let offset = if claim_extension { 3 } else { 0 };
            let inputs = resolved_inputs(case, &raw)?;
            for (index, input) in raw.inputs().into_iter().skip(offset).take(3).enumerate() {
                ensure!(
                    input.previous_output() == packed::OutPoint::new(previous_hash.clone(), (previous_index + index) as u32)
                        && predecessor.outputs().get(previous_index + index).as_ref() == Some(&inputs[offset + index].0)
                        && predecessor
                            .outputs_data()
                            .get(previous_index + index)
                            .is_some_and(|data| data.raw_data().as_ref() == inputs[offset + index].1),
                    "{name}: extension swap lost the live pool or reserve predecessor"
                );
            }
            observed.push(trade(case, policy, mode + 4 * u64::from(claim_extension), None, Some((&mut ledger, claim.as_mut())))?);
            previous_index = if claim_extension { 4 } else { 0 };
            previous = case;
        }
        let withdrawal = ledger.manage(committed(WITHDRAW)?, prefund_case, [3, 4], [0; 2])?;
        let partial = committed(PARTIAL_COLLECTION)?;
        let final_payment = committed(FINAL_COLLECTION)?;
        let collections = [collection(partial, previous, &updated, None)?, collection(final_payment, partial, &updated, None)?];
        ensure!(
            collections[0]["paid"] == json!([1, 1]) && collections[1]["closing"] == json!([0, 0]),
            "extension lifecycle did not leave fees available to the exact protocol beneficiary"
        );
        let management = json!([prefund, withdrawal]);
        let trades = json!(observed);
        for report in [developer, architect] {
            ensure!(
                report["concentrated_pools"]["governed_fees"] == trades
                    && report["concentrated_pools"]["extension_management"] == management
                    && report["concentrated_pools"]["protocol_collections"] == json!(collections),
                "extension observations differ from signed reserves and wallet transactions"
            );
        }
        return qualify_pair(developer_dir, architect_dir, developer, architect, &replays, cellc, DeveloperReplay::Shared);
    }
    let mut vault =
        external.then(|| vault::Vault::open(committed(GENESIS)?, &first, &developer["protocol_elf_hashes"])).transpose()?;
    let offset = if external { 12 } else { 4 * u64::from(treasury) };
    let observed = [
        trade(committed(INITIAL)?, &first, 37 + offset, vault.as_mut(), None)?,
        trade(committed(OVERRIDE)?, &updated, 38 + offset, vault.as_mut(), None)?,
        trade(committed(UPDATED)?, &updated, 37 + offset, vault.as_mut(), None)?,
    ];
    ensure!(
        (treasury || observed[0]["lp_fee"] == 0)
            && observed[1]["lp_fee"].as_u64().unwrap_or(0) > 0
            && observed[2]["lp_fee"].as_u64().unwrap_or(0) > 0
            && developer["concentrated_pools"]["governed_fees"] == json!(observed)
            && architect["concentrated_pools"]["governed_fees"] == json!(observed),
        "paired summaries differ from signed settlement"
    );
    if treasury {
        let last_swap = committed(UPDATED)?;
        let mut ledger = if pays_claims {
            Some(claims::Ledger::open(
                [committed("range-fee-open-claim-a")?, committed("range-fee-open-claim-b")?],
                committed(GENESIS)?,
                &updated,
                &developer["protocol_elf_hashes"],
                false,
            )?)
        } else {
            None
        };
        let mut collections = vec![PARTIAL_COLLECTION];
        if pays_claims {
            collections.push(SINGLE_COLLECTION);
        }
        collections.push(FINAL_COLLECTION);
        let mut prior = last_swap;
        let mut reconciled = Vec::new();
        for name in collections {
            let payment = committed(name)?;
            reconciled.push(if let Some(vault) = &mut vault {
                vault.collect(payment, &updated, last_swap, ledger.as_mut())?
            } else {
                collection(payment, prior, &updated, ledger.as_mut())?
            });
            prior = payment;
        }
        if let Some(mut ledger) = ledger {
            let redemptions = (1..=5)
                .map(|index| -> Result<_> { ledger.redeem(committed(format!("range-fee-redeem-claim-{index}").as_str())?, &updated) })
                .collect::<Result<Vec<_>>>()?;
            ensure!(
                ledger.closed()
                    && redemptions.iter().any(|step| step["remaining_ticket"] == 2)
                    && developer["concentrated_pools"]["claim_redemptions"] == json!(redemptions)
                    && architect["concentrated_pools"]["claim_redemptions"] == json!(redemptions),
                "signed fee Claim history does not reconcile to the expected payments and zero debt"
            );
        }
        ensure!(
            reconciled[0]["paid"] == json!([1, 1])
                && (!pays_claims || (reconciled[1]["paid"] == json!([1, 0]) && reconciled[2]["paid"] == json!([0, 3])))
                && reconciled.last().context("missing final collection")?["closing"] == json!([0, 0])
                && developer["concentrated_pools"]["protocol_collections"] == json!(reconciled)
                && architect["concentrated_pools"]["protocol_collections"] == json!(reconciled),
            "paired collection summaries differ from signed balances"
        );
    }
    qualify_pair(developer_dir, architect_dir, developer, architect, &replays, cellc, DeveloperReplay::Shared)
}

// Both reports have already qualified against their own independent artifact run.
pub(super) fn compare_custody(in_pool: &Value, independent: &Value) -> Result<()> {
    let pays_claims = in_pool["selected_lane"] == "concentrated-protocol-claims";
    if pays_claims {
        ensure!(
            in_pool["protocol_elf_hashes"]["claims"].is_string()
                && in_pool["protocol_elf_hashes"]["claims"] == independent["protocol_elf_hashes"]["claims"],
            "Claim code differs across custody alternatives"
        );
        ensure!(
            in_pool["concentrated_pools"]["claim_redemptions"] == independent["concentrated_pools"]["claim_redemptions"],
            "custody alternatives disagree on Claim redemptions"
        );
    }
    for field in crate::finance_assurance::RUN_IDENTITY_FIELDS {
        ensure!(in_pool[*field] == independent[*field], "custody alternatives differ in {field}");
    }
    for program in ["asset", "reserve", "concentrated-state-lock", "concentrated-position", "concentrated-fee-policy"] {
        ensure!(
            in_pool["protocol_elf_hashes"][program] == independent["protocol_elf_hashes"][program],
            "custody alternatives use different {program} artifacts"
        );
    }
    for field in ["governed_fees", "protocol_collections"] {
        let economics = |report: &Value| -> Result<Vec<Value>> {
            let observations = report["concentrated_pools"][field].as_array().context("missing custody economics")?;
            observations
                .iter()
                .map(|observation| {
                    let mut fields = observation.as_object().context("missing custody observation")?.clone();
                    fields.remove("tick_root");
                    Ok(Value::Object(fields))
                })
                .collect()
        };
        ensure!(economics(in_pool)? == economics(independent)?, "custody alternatives disagree on {field}");
    }

    let outcomes = |report: &Value| -> Result<BTreeMap<String, String>> {
        let mut cases = BTreeMap::new();
        let mut bootstrap = 0;
        for case in report["cases"].as_array().context("missing custody cases")? {
            let name = case["case"].as_str().context("missing case name")?.to_owned();
            let status = case["status"].as_str().context("missing case status")?.to_owned();
            if name.starts_with(BOOTSTRAP) {
                bootstrap += 1;
                let expected = if bootstrap == 1 { BOOTSTRAP.to_owned() } else { format!("{BOOTSTRAP}-part-{bootstrap}") };
                ensure!(
                    cases.is_empty()
                        && name == expected
                        && status == "node-committed"
                        && offline_report(case).is_none()
                        && signed(case)?.raw().outputs().into_iter().all(|output| output.type_().to_opt().is_none()),
                    "invalid custody deployment and wallet funding case"
                );
                continue;
            }
            ensure!(cases.insert(name, status).is_none(), "repeated custody case");
        }
        ensure!(bootstrap > 0, "missing custody deployment and wallet funding");
        Ok(cases)
    };
    let in_pool_outcomes = outcomes(in_pool)?;
    ensure!(in_pool_outcomes == outcomes(independent)?, "the custody lanes must cover the same node cases and outcomes");
    ensure!(
        in_pool_outcomes.values().filter(|status| *status == "node-committed").count() == if pays_claims { 21 } else { 12 }
            && in_pool_outcomes.values().filter(|status| *status == "node-dry-run-rejected").count() == 6,
        "incomplete custody comparison"
    );

    for name in [POLICY_OPEN, POLICY_UPDATE] {
        let [a, b] = [signed(case(in_pool, name)?)?.raw(), signed(case(independent, name)?)?.raw()];
        let a_policy = a.outputs().get(0).context("missing in-pool fee policy")?;
        let b_policy = b.outputs().get(0).context("missing independent fee policy")?;
        ensure!(
            a_policy.lock() == b_policy.lock()
                && a_policy.capacity() == b_policy.capacity()
                && a.outputs_data().get(0) == b.outputs_data().get(0),
            "different governance terms or authority in {name}"
        );
    }
    for name in [INITIAL, OVERRIDE, UPDATED] {
        let [a, b] = [case(in_pool, name)?, case(independent, name)?];
        let raw = |case| -> Result<_> { Ok(signed(case)?.raw()) };
        let [raw_a, raw_b] = [raw(a)?, raw(b)?];
        for (left, right) in [
            (hex_field(&a["inputs"][0], "data")?, hex_field(&b["inputs"][0], "data")?),
            (
                raw_a.outputs_data().get(0).context("missing pool successor")?.raw_data().to_vec(),
                raw_b.outputs_data().get(0).context("missing pool successor")?.raw_data().to_vec(),
            ),
        ] {
            ensure!(
                left.len() == 504
                    && right.len() == 504
                    && left[176..240] == right[176..240]
                    && left[272..336] == right[272..336]
                    && left[368..504] == right[368..504],
                "{name}: price, tick, liquidity, fee growth, principal or LP inventory differs"
            );
        }
        let order = |raw: &packed::RawTransaction| -> Result<_> {
            Ok(raw.outputs_data().get(3).context("missing signed trader order")?.raw_data())
        };
        ensure!(
            order(&raw_a)?[72..] == order(&raw_b)?[72..]
                && raw_a.outputs().get(4) == raw_b.outputs().get(4)
                && raw_a.outputs().get(5) == raw_b.outputs().get(5),
            "{name}: different signed limits, asset payouts or wallet refund"
        );
    }

    println!("case\tin-pool (cycles, tx bytes, witness bytes, inputs, outputs)\tindependent (same units)");
    for name in [GENESIS, INITIAL, OVERRIDE, UPDATED, PARTIAL_COLLECTION, FINAL_COLLECTION].into_iter().chain(
        [
            SINGLE_COLLECTION,
            "range-fee-open-claim-a",
            "range-fee-open-claim-b",
            "range-fee-redeem-claim-1",
            "range-fee-redeem-claim-2",
            "range-fee-redeem-claim-3",
            "range-fee-redeem-claim-4",
            "range-fee-redeem-claim-5",
        ]
        .into_iter()
        .filter(|_| pays_claims),
    ) {
        println!("{name}\t{:?}\t{:?}", measurements(case(in_pool, name)?)?, measurements(case(independent, name)?)?);
    }
    Ok(())
}

fn case<'a>(report: &'a Value, name: &str) -> Result<&'a Value> {
    report["cases"]
        .as_array()
        .context("missing custody cases")?
        .iter()
        .find(|case| case["case"] == name)
        .with_context(|| format!("missing custody comparison {name}"))
}

fn measurements(case: &Value) -> Result<[u64; 5]> {
    let transaction = signed(case)?;
    let raw = transaction.raw();
    let witness = case["witness_bytes"].as_u64().context("missing witness byte count")?;
    ensure!(
        case["transaction_bytes"].as_u64() == Some(transaction.as_slice().len() as u64) && witness > 0,
        "inconsistent signed byte measurements"
    );
    Ok([
        case["node_admission"]["signed_node_execution"]["aggregate_cycles"].as_u64().context("missing signed node cycles")?,
        transaction.as_slice().len() as u64,
        witness,
        raw.inputs().len() as u64,
        raw.outputs().len() as u64,
    ])
}

pub(super) fn compare_extension(type_route: &Value, child_route: &Value) -> Result<()> {
    if type_route["selected_lane"] == "concentrated-extension-pair-type" {
        return pair::compare(type_route, child_route, false);
    }
    if type_route["selected_lane"] == "concentrated-mixed-extension-type" {
        return pair::compare(type_route, child_route, true);
    }
    let claim = type_route["selected_lane"] == "concentrated-claim-extension-type";
    for field in crate::finance_assurance::RUN_IDENTITY_FIELDS {
        ensure!(type_route[*field] == child_route[*field], "extension routes use different {field}");
    }
    for program in ["asset", "reserve", "concentrated-state-lock", "concentrated-position", "concentrated-fee-policy"] {
        ensure!(
            type_route["protocol_elf_hashes"][program] == child_route["protocol_elf_hashes"][program],
            "extension routes use different {program} artifacts"
        );
    }
    for report in [type_route, child_route] {
        let records = report["cases"].as_array().context("missing signed extension cases")?;
        let rejected = records.iter().filter(|case| case["status"] == "node-dry-run-rejected").count();
        let committed = records
            .iter()
            .filter(|case| case["status"] == "node-committed" && crate::finance_assurance::offline_report(case).is_some())
            .count();
        ensure!(
            rejected == 10 + usize::from(claim) && committed == 15 + 4 * usize::from(claim),
            "incomplete signed extension coverage ({committed} settlements, {rejected} rejections)"
        );
    }
    ensure!(
        type_route["concentrated_pools"]["extension_management"] == child_route["concentrated_pools"]["extension_management"],
        "extension prefunding or withdrawal differs"
    );
    let collections = |report: &Value| -> Result<Vec<_>> {
        let rows = report["concentrated_pools"]["protocol_collections"].as_array().context("missing protocol collections")?;
        Ok(rows.iter().map(|row| (row["opening"].clone(), row["paid"].clone(), row["closing"].clone())).collect())
    };
    ensure!(collections(type_route)? == collections(child_route)?, "extension routes paid different protocol amounts");
    let normalized = |report: &Value| -> Result<Vec<Value>> {
        report["concentrated_pools"]["governed_fees"]
            .as_array()
            .context("missing extension fee trades")?
            .iter()
            .map(|trade| {
                let mut fields = trade.as_object().context("missing extension trade fields")?.clone();
                fields.remove("tick_root");
                Ok(Value::Object(fields))
            })
            .collect()
    };
    ensure!(normalized(type_route)? == normalized(child_route)?, "extension amounts, prices or swap fees disagree");
    for name in [POLICY_OPEN, POLICY_UPDATE] {
        let [a, b] = [signed(case(type_route, name)?)?.raw(), signed(case(child_route, name)?)?.raw()];
        let a_output = a.outputs().get(0).context("missing extension rate policy")?;
        let b_output = b.outputs().get(0).context("missing extension rate policy")?;
        ensure!(
            a_output.lock() == b_output.lock()
                && a_output.capacity() == b_output.capacity()
                && a.outputs_data().get(0) == b.outputs_data().get(0),
            "extension governor or signed terms differ"
        );
    }
    println!("case\tType (cycles, tx bytes, witness bytes, inputs, outputs)\tchild (same units)");
    for name in
        [GENESIS, PREFUND, INITIAL, OVERRIDE, UPDATED, EXTENSION_A, EXTENSION_B, WITHDRAW, PARTIAL_COLLECTION, FINAL_COLLECTION]
    {
        let a = case(type_route, name)?;
        let b = case(child_route, name)?;
        if matches!(name, INITIAL | OVERRIDE | UPDATED | EXTENSION_A | EXTENSION_B) {
            let command = |case: &Value| -> Result<_> {
                let tx = signed(case)?;
                let raw = tx.raw();
                let slot = raw.inputs().len().max(raw.outputs().len()) + if claim { 4 } else { 0 };
                let tape = witness_args(&tx, slot)?.output_type().to_opt().context("missing signed extension tape")?.raw_data();
                Ok(tape.get(24..56).context("truncated extension command")?.to_vec())
            };
            ensure!(command(a)? == command(b)?, "{name}: the extension routes signed different adjustments or wallet caps");
            let a = signed(a)?.raw();
            let b = signed(b)?.raw();
            let output = |raw: &packed::RawTransaction, index| -> Result<_> {
                Ok(raw.outputs_data().get(index).context("missing extension comparison output")?.raw_data())
            };
            let (state, receipt, payout, rebate) = if claim { (4, 7, 2, 8) } else { (0, 3, 4, 5) };
            let a_state = output(&a, state)?;
            let b_state = output(&b, state)?;
            ensure!(
                a_state.len() == 504
                    && b_state.len() == 504
                    && a_state[200..240] == b_state[200..240]
                    && a_state[272..] == b_state[272..]
                    && output(&a, receipt)?[64..] == output(&b, receipt)?[64..]
                    && a.outputs().get(payout) == b.outputs().get(payout)
                    && a.outputs().get(rebate) == b.outputs().get(rebate)
                    && output(&a, payout)? == output(&b, payout)?
                    && output(&a, rebate)? == output(&b, rebate)?,
                "{name}: extension routes changed signed swap limits, LP growth or actual wallet settlement"
            );
        }
        println!("{name}\t{:?}\t{:?}", measurements(a)?, measurements(b)?);
    }
    Ok(())
}
