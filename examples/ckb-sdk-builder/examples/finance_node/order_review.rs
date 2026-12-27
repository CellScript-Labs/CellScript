//! Replay the committed, byte-compared partial fill offline. Each mutation
//! executes one selected group. No mutated bytes are submitted to a node.
use super::*;
use crate::recipe_builder::ComparedCandidate;
use anyhow::ensure;
use ckb_testtool::{
    ckb_chain_spec::consensus::ConsensusBuilder,
    ckb_script::{ScriptGroupType, TransactionScriptsVerifier, TxVerifyEnv},
    ckb_types::core::{
        hardfork::{HardForks, CKB2021, CKB2023},
        Capacity, DepType, HeaderBuilder,
    },
    context::Context as TestContext,
};
use serde_json::Value;
use std::{collections::HashSet, sync::Arc, time::Duration};

#[path = "../../../../tests/support/cost_measurement.rs"]
#[allow(dead_code)]
mod measurement;
use measurement::{measure_group, resolve_transaction, CycleObservation};

const CEILING: u64 = 6_000_000;

fn bytes(value: &Value) -> Result<Vec<u8>> {
    Ok(hex::decode(value.as_str().and_then(|v| v.strip_prefix("0x")).context("expected packed bytes")?)?)
}

fn snapshot(node: &Backend, receipt: &Value, tx: &TransactionView) -> Result<TestContext> {
    let mut context = TestContext::default();
    let inputs = receipt["inputs"].as_array().context("missing predecessors")?;
    ensure!(inputs.len() == tx.inputs().len(), "missing predecessor");
    for (point, row) in tx.input_pts_iter().zip(inputs) {
        ensure!(point.as_slice() == bytes(&row["out_point"])?, "predecessor mismatch");
        let output = packed::CellOutput::from_slice(&bytes(&row["output"])?)?;
        context.create_cell_with_out_point(point, output, bytes(&row["data"])?.into());
    }
    for dep in tx.cell_deps() {
        ensure!(dep.dep_type() == DepType::Code.into(), "unexpected order dep group");
        let (output, data) = node.read_live(&dep.out_point())?;
        context.create_cell_with_out_point(dep.out_point(), output, data);
    }
    Ok(context)
}

fn groups(ctx: &TestContext, tx: &TransactionView) -> Result<(Vec<Value>, u64)> {
    let resolved = resolve_transaction(ctx, tx).map_err(anyhow::Error::msg)?;
    let consensus = ConsensusBuilder::default()
        .hardfork_switch(HardForks { ckb2021: CKB2021::new_dev_default(), ckb2023: CKB2023::new_dev_default() })
        .build();
    let tip = HeaderBuilder::default().number(0).build();
    let verifier =
        TransactionScriptsVerifier::new(Arc::new(resolved), ctx.clone(), Arc::new(consensus), Arc::new(TxVerifyEnv::new_submit(&tip)));
    let mut groups = Vec::new();
    let mut sum = 0u64;
    for (role, hash, group) in verifier.groups_with_type() {
        // verify_single covers the native Type ID group as well as VM groups.
        let cycles = verifier.verify_single(role, hash, CEILING)?;
        sum = sum.checked_add(cycles).context("group sum overflow")?;
        groups.push(json!({"role":role.to_string(),"script_hash":prefixed(hash.as_slice()),"inputs":group.input_indices,
            "outputs":group.output_indices,"cycles":cycles}));
    }
    let total = ctx.verify_tx(tx, CEILING)?;
    ensure!(sum == total && groups.len() == 6, "partial fill group accounting changed");
    Ok((groups, total))
}

fn occupied(tx: &TransactionView) -> Result<u64> {
    tx.outputs_with_data_iter().try_fold(0u64, |sum, (out, data)| {
        let cost = out.occupied_capacity(Capacity::bytes(data.len())?)?.as_u64();
        ensure!(u64::from(out.capacity()) >= cost, "under-capacity order output");
        sum.checked_add(cost).context("capacity overflow")
    })
}

fn unique(tx: &TransactionView) -> bool {
    let mut used = HashSet::new();
    tx.input_pts_iter().all(|out| used.insert(out))
}

fn rejected(ctx: &TestContext, tx: &TransactionView, lock: &packed::Script) -> Result<Value> {
    let observation = measure_group(ctx, tx, lock, ScriptGroupType::Lock, CEILING);
    ensure!(
        matches!(&observation.observation,CycleObservation::Measured{exit_code,..} if *exit_code!=0),
        "expected an observed group rejection, got {observation:?}"
    );
    Ok(serde_json::to_value(observation)?)
}

fn negative_controls(ctx: &TestContext, tx: &TransactionView) -> Result<Value> {
    let lock = |i| -> Result<_> {
        let input = tx.inputs().get(i).context("input")?;
        Ok(ctx.get_cell(&input.previous_output()).context("missing predecessor")?.0.lock())
    };
    let controller = lock(0)?;
    let signer = lock(2)?;
    let mut outputs: Vec<_> = tx.outputs().into_iter().collect();
    let mut data: Vec<_> = tx.outputs_data().into_iter().collect();
    let mut inputs: Vec<_> = tx.inputs().into_iter().collect();
    inputs[3] = inputs[2].clone();
    ensure!(!unique(&tx.as_advanced_builder().set_inputs(inputs).build()), "duplicate spend accepted");
    let original = outputs[3].clone();
    outputs[3] = original.clone().as_builder().capacity(1u64).build();
    ensure!(occupied(&tx.as_advanced_builder().set_outputs(outputs.clone()).build()).is_err(), "under-capacity output accepted");
    outputs[3] = original.as_builder().lock(signer.clone()).build();
    let misdirected = tx.as_advanced_builder().set_outputs(outputs).build();
    let wrong_recipient = rejected(ctx, &misdirected, &controller)?;
    let stale_signature = rejected(ctx, &misdirected, &signer)?;
    data[3] = Bytes::from(1u128.to_le_bytes().to_vec()).pack();
    let underpaid = tx.as_advanced_builder().set_outputs_data(data.clone()).build();
    let insufficient = rejected(ctx, &underpaid, &controller)?;
    let mut outputs: Vec<_> = tx.outputs().into_iter().collect();
    outputs.remove(3);
    data.remove(3);
    let missing = tx.as_advanced_builder().set_outputs(outputs).set_outputs_data(data).build();
    let absent = rejected(ctx, &missing, &controller)?;
    Ok(json!({"missing_payment":absent,"wrong_recipient":wrong_recipient,"insufficient_payment":insufficient,
        "stale_signature":stale_signature,"overlap":"exclusive-input-preflight","under_capacity":"occupied-capacity-preflight"}))
}

pub(super) fn review(node: &Backend, candidate: &ComparedCandidate, elapsed: Duration) -> Result<Value> {
    let receipt = node.records.last().context("missing signed order")?;
    let layout = &candidate.recipe.layout;
    let inputs = [("order", "state"), ("escrow", "sold-asset"), ("wallet", "funding"), ("wallet", "payment")];
    let outputs = [
        ("order", "state"),
        ("escrow", "sold-asset"),
        ("wallet", "purchased"),
        ("wallet", "maker-payment"),
        ("wallet", "payment-change"),
        ("change", "capacity"),
    ];
    for (i, (action, port)) in inputs.iter().enumerate() {
        ensure!(layout.input_index(action, port)? == i, "changed input role");
    }
    for (i, (action, port)) in outputs.iter().enumerate() {
        ensure!(layout.output_index(action, port)? == i, "changed output role");
    }
    candidate.recipe.check_reference(&candidate.reference)?;
    let tx = packed::Transaction::from_slice(&bytes(&receipt["transaction"])?)?.into_view();
    ensure!(
        unique(&tx) && tx.data().raw().as_slice() == candidate.reference.data().raw().as_slice(),
        "changed signed inputs or outputs"
    );
    ensure!(receipt["node_admission"]["signing"]["changed_lock_witness_indexes"] == json!([2]), "changed signing role");
    let ctx = snapshot(node, receipt, &tx)?;
    let (groups, cycles) = groups(&ctx, &tx)?;
    ensure!(receipt["node_admission"]["tx_pool"]["tx_pool_cycles"] == cycles, "local and node totals differ");
    let controls = negative_controls(&ctx, &tx)?;
    Ok(json!({"schema":"cellscript-partial-fill-review-v1","scope":"local-replay-of-signed-transaction",
        "serialized_transaction_hash":receipt["serialized_transaction_hash"],"groups":groups,"transaction_cycles":cycles,
        "occupied_output_shannons":occupied(&tx)?,"transaction_bytes":tx.data().as_slice().len(),"witness_bytes":receipt["witness_bytes"],
        "planner":{"actions":layout.execution_order().len(),"input_ports":inputs.len(),"output_ports":outputs.len(),
            "compose_and_compare_ns":u64::try_from(elapsed.as_nanos())?},"negative_controls":controls}))
}
