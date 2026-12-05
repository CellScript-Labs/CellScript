//! Wallet-funded native CKB/token settlement on the disposable CKB node.

use super::{
    backend::{cell, copy_package, prefixed, Backend, Cell, Program, FEE},
    native_capacity::{
        capacity_report, measure, quote_change, quote_native_swap, AmountMode, CapacityAmounts, CapacityError, CapacityReport,
        NativeReserve, ReserveCommitments,
    },
    protocol::{deploy_and_fund, issue_asset, token_cell, value, Wallet},
    quote::{self, Direction},
    CommitBudget,
};
use anyhow::{bail, ensure, Context, Result};
use cellscript_ckb_adapter::{CkbSdkAcceptance, ProtocolBundleLiveCellObservation};
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::{json, Value};
use std::path::Path;

const CKB: u64 = 100_000_000;
const INITIAL_PRINCIPAL: u64 = 500 * CKB;
const INITIAL_TOKEN_STOCK: u128 = 200_000;
const BUDGET: CommitBudget = CommitBudget { cycles: 5_000_000, transaction_bytes: 4096, witness_bytes: 512 };

pub fn compile(node: &Backend, root: &Path, cellc: &Path) -> Result<Program> {
    let finance = node.run_dir.join("packages/finance");
    for name in ["asset", "layouts"] {
        copy_package(&root.join("examples/finance").join(name), &finance.join(name))?;
    }
    Program::compile(&finance.join("asset"), "asset", true, cellc, &node.chain, &node.genesis, &node.run_dir.join("artifacts"))
}

pub fn run(node: &mut Backend, asset: &Program) -> Result<()> {
    let funds = [(node.key_labels[0], 12), (node.key_labels[1], 12)];
    let [mut provider, mut trader] = deploy_and_fund(node, &[asset], funds)?;
    let funding = provider.funding()?;
    let (token, issued) = issue_asset(asset, node, provider.key, provider.key, funding, "native-settlement-asset-issuance")?;
    let funding = provider.funding()?;
    let owner = node.owner(provider.key);
    let reserve = cell(owner.clone(), None, vec![]);
    let storage = measured(&reserve)?.occupied;
    let initial_reserve = with_capacity(reserve, storage + INITIAL_PRINCIPAL);
    let provider_token = minimum_cell(token_cell(asset, node, &token, provider.key, INITIAL_TOKEN_STOCK)?)?;
    let trader_token = minimum_cell(token_cell(asset, node, &token, trader.key, 1_000_000 - INITIAL_TOKEN_STOCK)?)?;
    let tx = node.build(
        &[issued, funding],
        vec![initial_reserve, provider_token, trader_token, cell(owner, None, vec![])],
        3,
        vec![asset.witness(&[])?],
    )?;
    let points = node.commit_with_budget(&node.sign(&tx)?, "native-settlement-fund-inventory", Some(&BUDGET))?;
    let [mut reserve, stock, wallet_stock] = [points[0].clone(), points[1].clone(), points[2].clone()];
    provider.a = stock;
    trader.a = wallet_stock;
    let total_lp = quote::initialise(u128::from(INITIAL_PRINCIPAL), INITIAL_TOKEN_STOCK, 30, 1)?.next.total_lp;
    for (name, direction, mode) in [
        (
            "native-for-token-exact-input",
            Direction::AForB,
            AmountMode::ExactInput { input: u128::from(85 * CKB), minimum_output: 20_000 },
        ),
        (
            "token-for-native-exact-input",
            Direction::BForA,
            AmountMode::ExactInput { input: 10_000, minimum_output: u128::from(20 * CKB) },
        ),
        (
            "native-for-token-exact-output",
            Direction::AForB,
            AmountMode::ExactOutput { output: 17_000, maximum_input: u128::from(80 * CKB) },
        ),
        (
            "token-for-native-exact-output",
            Direction::BForA,
            AmountMode::ExactOutput { output: u128::from(40 * CKB), maximum_input: 20_000 },
        ),
    ] {
        let venue = Venue { asset, token: &token, total_lp };
        settle(node, venue, &mut provider, &mut trader, &mut reserve, name, (direction, mode))?;
    }
    let commitments = commitments(storage);
    let before_storage = read_reserve(node, &reserve, commitments)?;
    resize(node, &mut provider, &mut reserve, before_storage, 32, "native-storage-expand")?;
    let expanded = read_reserve(node, &reserve, self::commitments(storage + 32 * CKB))?;
    resize(node, &mut provider, &mut reserve, expanded, 0, "native-storage-contract")?;
    ensure!(read_reserve(node, &reserve, commitments)? == before_storage, "storage round trip changed the reserve");
    let final_supply =
        super::protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&token)))?;
    ensure!(final_supply == 1_000_000, "asset supply changed in wallet settlement");
    Ok(())
}

struct Venue<'a> {
    asset: &'a Program,
    token: &'a packed::Script,
    total_lp: u128,
}

fn settle(
    node: &mut Backend,
    venue: Venue<'_>,
    provider: &mut Wallet,
    trader: &mut Wallet,
    reserve: &mut packed::OutPoint,
    name: &str,
    request: (Direction, AmountMode),
) -> Result<()> {
    let (direction, mode) = request;
    let first = trader.funding()?;
    let second = trader.funding()?;
    let inputs = [reserve.clone(), provider.a.clone(), trader.a.clone(), first, second];
    let observations = observe(node, &inputs)?;
    let old_reserve = &observations[0];
    let occupancy = measure(&old_reserve.output, old_reserve.data.len()).map_err(capacity_error)?.occupied;
    let commitments = commitments(occupancy);
    let native = NativeReserve::from_cell(&old_reserve.output, old_reserve.data.len(), commitments).map_err(capacity_error)?;
    let provider_amount = value(node, &provider.a)?;
    let trader_amount = value(node, &trader.a)?;
    let quote = quote_native_swap(native, provider_amount, venue.total_lp, 30, direction, mode)
        .map_err(|error| anyhow::anyhow!("native settlement quote: {error:?}"))?;
    let (native_delta, trader_tokens) = match direction {
        Direction::AForB => (i128::try_from(quote.swap.amount_in)?, trader_amount + quote.swap.amount_out),
        Direction::BForA => (
            -i128::try_from(quote.swap.amount_out)?,
            trader_amount.checked_sub(quote.swap.amount_in).context("insufficient trader token balance")?,
        ),
    };
    let next_reserve = with_capacity((old_reserve.output.clone(), old_reserve.data.clone()), quote.reserve.physical().total);
    let next_stock = minimum_cell(token_cell(venue.asset, node, venue.token, provider.key, quote.swap.next.reserve_b)?)?;
    let next_trader = minimum_cell(token_cell(venue.asset, node, venue.token, trader.key, trader_tokens)?)?;
    let change = cell(node.owner(trader.key), None, vec![]);
    let fixed = [next_reserve, next_stock, next_trader];
    let tx = node.build(
        &inputs,
        [fixed.to_vec(), vec![change.clone()]].concat(),
        3,
        vec![packed::WitnessArgs::default(), venue.asset.witness(&[])?],
    )?;
    let report = capacity_report(&tx, &observations).map_err(capacity_error)?;
    let expected_change =
        quote_change(report.inputs.total, fixed.iter().cloned().map(|(output, data)| (output, data.len())), FEE, &change.0, 0)
            .map_err(capacity_error)?
            .context("expected a trader change output")?;
    ensure!(
        u64::from(tx.outputs().get(3).context("missing change output")?.capacity()) == expected_change,
        "wallet change differs from quote"
    );
    let provider_hash: [u8; 32] = node.owner(provider.key).calc_script_hash().unpack();
    let trader_hash: [u8; 32] = node.owner(trader.key).calc_script_hash().unpack();
    let delta = |hash| {
        let parts = report.by_lock[&hash];
        i128::from(parts.outputs.total) - i128::from(parts.inputs.total)
    };
    ensure!(
        report.fee == FEE && delta(provider_hash) == native_delta && delta(trader_hash) == -native_delta - i128::from(FEE),
        "native payment or fee was assigned to the wrong wallet"
    );
    ensure!(
        report.by_lock[&provider_hash].inputs.occupied == report.by_lock[&provider_hash].outputs.occupied,
        "payment exposed the provider's storage deposit"
    );
    if name == "native-for-token-exact-input" {
        reject_underfunded_cell(node, &tx, &observations)?;
    }
    let signed = node.sign(&tx)?;
    let points = node.commit_with_budget(&signed, name, Some(&BUDGET))?;
    ensure!(read_reserve(node, &points[0], commitments)? == quote.reserve, "committed native reserve differs from the quote");
    for (point, owner, amount) in [(&points[1], provider.key, quote.swap.next.reserve_b), (&points[2], trader.key, trader_tokens)] {
        let (output, _) = node.refresh(point)?;
        ensure!(
            output.lock() == node.owner(owner)
                && output.type_().to_opt().as_ref() == Some(venue.token)
                && value(node, point)? == amount,
            "committed token balance differs from the quote"
        );
    }
    let (change_output, _) = node.refresh(&points[3])?;
    ensure!(
        change_output.lock() == node.owner(trader.key) && u64::from(change_output.capacity()) == expected_change,
        "committed change differs from the quote"
    );
    *reserve = points[0].clone();
    provider.a = points[1].clone();
    trader.a = points[2].clone();
    let asset_amount = if direction == Direction::AForB { quote.swap.amount_out } else { quote.swap.amount_in };
    let unused_input_cap = match mode {
        AmountMode::ExactInput { .. } => 0,
        AmountMode::ExactOutput { maximum_input, .. } => maximum_input - quote.swap.amount_in,
    };
    let record = node.records.last_mut().context("missing native settlement")?;
    record["native_settlement"] = json!({
        "native_shannons":native_delta.unsigned_abs().to_string(),"token_units":asset_amount.to_string(),
        "unused_input_cap":unused_input_cap.to_string(),"fee_payer":"trader","change_shannons":expected_change,
        "provider_capacity_delta":native_delta.to_string(),"trader_capacity_delta":delta(trader_hash).to_string(),
        "reserve_principal_before":native.tradable(),"reserve_principal_after":quote.reserve.tradable(),
        "reserve_storage_deposit":commitments.storage_deposit,"reserve_claim_backing":commitments.claims,"reserve_fee_liability":commitments.fees,
        "capacity":report_json(&report),
    });
    Ok(())
}

fn resize(
    node: &mut Backend,
    provider: &mut Wallet,
    reserve: &mut packed::OutPoint,
    before: NativeReserve,
    len: usize,
    name: &str,
) -> Result<()> {
    let funding = provider.funding()?;
    let inputs = [reserve.clone(), funding];
    let observations = observe(node, &inputs)?;
    let shape = cell(node.owner(provider.key), None, vec![0x7a; len]);
    let storage = measured(&shape)?.occupied;
    let quote = before.storage_budget(&shape.0, len, storage).map_err(capacity_error)?;
    let change = cell(node.owner(provider.key), None, vec![]);
    let tx = node.build(&inputs, vec![with_capacity(shape, quote.physical().total), change], 1, vec![])?;
    let report = capacity_report(&tx, &observations).map_err(capacity_error)?;
    ensure!(report.fee == FEE, "unexpected storage update fee");
    let points = node.commit_with_budget(&node.sign(&tx)?, name, Some(&BUDGET))?;
    let after = read_reserve(node, &points[0], commitments(storage))?;
    ensure!(after == quote && after.tradable() == before.tradable(), "storage update changed native principal");
    let (actual_change, _) = node.refresh(&points[1])?;
    let storage_delta = i128::from(after.physical().occupied) - i128::from(before.physical().occupied);
    let expected_change = i128::from(u64::from(observations[1].output.capacity())) - storage_delta - i128::from(FEE);
    ensure!(
        actual_change.lock() == node.owner(provider.key) && i128::from(u64::from(actual_change.capacity())) == expected_change,
        "storage funding or recovered capacity did not return to its owner"
    );
    let record = node.records.last_mut().context("missing storage update")?;
    record["storage_change"] = json!({"data_bytes":len,"principal_shannons":after.tradable(),
        "occupied_before":before.physical().occupied,"occupied_after":after.physical().occupied,
        "fee_payer":"same-provider-lock","storage_delta_shannons":storage_delta.to_string(),
        "funding_change_shannons":expected_change.to_string(),"capacity":report_json(&report)});
    *reserve = points[0].clone();
    Ok(())
}

fn reject_underfunded_cell(node: &mut Backend, tx: &TransactionView, observed: &[ProtocolBundleLiveCellObservation]) -> Result<()> {
    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    let exact_floor = u64::from(outputs[2].capacity());
    outputs[2] = outputs[2].clone().as_builder().capacity(exact_floor - 1).build();
    let change = u64::from(outputs[3].capacity());
    outputs[3] = outputs[3].clone().as_builder().capacity(change + 1).build();
    let dust = tx.as_advanced_builder().set_outputs(outputs).build();
    ensure!(
        capacity_report(&dust, observed) == Err(CapacityError::BelowOccupied { total: exact_floor - 1, occupied: exact_floor }),
        "SDK did not reject the one-shannon shortfall"
    );
    let signed = node.sign(&dust)?;
    let error = match CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&signed) {
        Err(ckb_sdk::RpcError::Rpc(error)) => serde_json::to_value(error)?,
        Err(error) => bail!("node did not return a transaction rejection: {error}"),
        Ok(_) => bail!("node accepted an under-occupied Cell"),
    };
    let detail = error["data"].as_str().unwrap_or_default();
    ensure!(detail.contains("InsufficientCellCapacity"), "node rejected the shortfall for a different reason: {error}");
    node.records.push(json!({"case":"native-settlement-rejects-one-shannon-shortfall","status":"node-rejected",
        "shortfall_shannons":1,"occupied_shannons":exact_floor,"node_error":error,
        "transaction":prefixed(signed.data().as_slice()),
        "raw_transaction_hash":prefixed(signed.hash().as_slice()),
        "serialized_transaction_hash":prefixed(&ckb_hash::blake2b_256(signed.data().as_slice())),
        "inputs":observed.iter().map(|cell| json!({"out_point":prefixed(cell.out_point.as_slice()),
            "output":prefixed(cell.output.as_slice()),"data":prefixed(&cell.data)})).collect::<Vec<_>>()}));
    Ok(())
}

fn observe(node: &mut Backend, inputs: &[packed::OutPoint]) -> Result<Vec<ProtocolBundleLiveCellObservation>> {
    inputs
        .iter()
        .map(|point| {
            let (output, data) = node.refresh(point)?;
            Ok(ProtocolBundleLiveCellObservation { out_point: point.clone(), output, data })
        })
        .collect()
}

fn with_capacity((output, data): Cell, capacity: u64) -> Cell {
    (output.as_builder().capacity(capacity).build(), data)
}

fn minimum_cell(cell: Cell) -> Result<Cell> {
    let capacity = measured(&cell)?.occupied;
    Ok(with_capacity(cell, capacity))
}

fn measured(cell: &Cell) -> Result<CapacityAmounts> {
    measure(&cell.0, cell.1.len()).map_err(capacity_error)
}

fn commitments(storage_deposit: u64) -> ReserveCommitments {
    ReserveCommitments { storage_deposit, claims: 0, fees: 0 }
}

fn read_reserve(node: &mut Backend, point: &packed::OutPoint, commitments: ReserveCommitments) -> Result<NativeReserve> {
    let (output, data) = node.refresh(point)?;
    NativeReserve::from_cell(&output, data.len(), commitments).map_err(capacity_error)
}

fn capacity_error(error: CapacityError) -> anyhow::Error {
    anyhow::anyhow!("native capacity: {error:?}")
}

fn report_json(report: &CapacityReport) -> Value {
    let amounts =
        |capacity: CapacityAmounts| json!({"total":capacity.total,"occupied":capacity.occupied,"available":capacity.available});
    json!({"input":amounts(report.inputs),"output":amounts(report.outputs),"fee_shannons":report.fee,
        "locks":report.by_lock.iter().map(|(hash, entry)| json!({"lock":prefixed(hash),"input":amounts(entry.inputs),"output":amounts(entry.outputs)})).collect::<Vec<_>>()})
}
