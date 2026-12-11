//! Storage capacity transitions against an actual native pool on the private node.

use super::super::backend::{prefixed, FEE};
use super::*;
use cellscript::package::frozen_interface::EntrySelection;
use cellscript::runtime_errors::CellScriptRuntimeError;
use ckb_types::core::TransactionView;
use std::{collections::BTreeMap, path::Path};

#[path = "../../../finance_client/native_pool_storage.rs"]
mod client;
#[path = "native_pool_storage_recipe.rs"]
mod recipe;
use client::{storage_change, StorageBinding, StorageOperation, StorageSnapshot};

pub(crate) fn run(node: &mut Backend, root: &Path, cellc: &Path, hashes: &mut BTreeMap<String, String>) -> Result<()> {
    let deployment = Programs::compile(root, &node.run_dir, cellc, node, false)?;
    let storage = Program::compile_entry(
        &node.run_dir.join("packages/finance/native-pool-storage"),
        "native-pool-storage",
        EntrySelection::Artifact("storage-page".into()),
        cellc,
        node,
        &node.run_dir.join("artifacts"),
    )?;
    let all = deployment.all().into_iter().chain([&storage]).collect::<Vec<_>>();
    for program in &all {
        hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    }
    let installed = [&programs(&deployment)[..], &[&storage]].concat();
    let funds = [(node.key_labels[0], 6), (node.key_labels[1], 8)];
    let [mut provider, mut trader] = protocol::deploy_and_fund(node, &installed, funds)?;
    let token = fund_wallets(node, &deployment.asset, &mut provider, &mut trader)?;
    let mut pool = initialise(node, &deployment, token, &mut provider)?;
    let owner = node.owner(trader.key);
    let binding = StorageBinding {
        owner: owner.calc_script_hash().unpack(),
        pool_type: pool.cells.identity.calc_script_hash().unpack(),
        pool_lock: pool.cells.controller.calc_script_hash().unpack(),
    };
    let record0 = StorageSnapshot::new(pool.revision, &node.refresh(&pool.points[0])?.1);
    let funding = [trader.funding()?, trader.funding()?, trader.funding()?, trader.funding()?];
    let first = packed::CellInput::new_builder().previous_output(funding[0].clone()).build();
    let page_type = storage.script(&binding.origin(&first));
    let page = |records: &[StorageSnapshot]| binding.page(&storage.metadata, owner.clone(), page_type.clone(), records);
    let wallet = || cell(owner.clone(), None, vec![]);
    let witness = |operation, pool_index, fee| storage.witness(&binding.witness(operation, pool_index, fee)).map(|args| vec![args]);
    let small = page(&[record0])?;
    let minimum = u64::from(small.0.capacity());
    let pool_dependency = |pool: &Pool| packed::CellDep::new_builder().out_point(pool.points[0].clone()).build();
    let indexed_pool = |node: &Backend, tx: TransactionView, pool: &Pool| {
        debug_assert_eq!(tx.cell_deps().len(), node.deps.len());
        tx.as_advanced_builder().cell_dep(pool_dependency(pool)).build()
    };
    let open = indexed_pool(
        node,
        node.build(&funding, vec![small, wallet()], 1, witness(StorageOperation::Open, node.deps.len() as u64, FEE)?)?,
        &pool,
    );
    check_change(node, &open, &funding, 0, minimum, 1, &owner)?;
    let opened = recipe::compose(node, &storage, &page_type, StorageOperation::Open, Some(pool_dependency(&pool)), open)?.submit(
        node,
        &installed,
        "native-storage-open-four-fragments",
        &BUDGET,
    )?;

    trade(
        node,
        &deployment,
        &mut pool,
        &mut trader,
        Direction::AForB,
        AmountMode::ExactInput { input: 20 * CKB, minimum_output: 1 },
        None,
    )?;
    let current_cells = pool.points.to_vec();
    let before = current_cells.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    let record1 = StorageSnapshot::new(pool.revision, &before[0].1);
    let large = page(&[record0, record1])?;
    let maximum = u64::from(large.0.capacity());
    ensure!(maximum - minimum == 40 * CKB as u64, "unexpected expanded page capacity");
    let expand_witness = witness(StorageOperation::Expand, node.deps.len() as u64, FEE)?;
    let foreign = [opened[0].clone(), provider.funding()?];
    let wrong = indexed_pool(node, node.build(&foreign, vec![large.clone(), wallet()], 1, expand_witness.clone())?, &pool);
    node.reject(&wrong, &storage, "native-storage-reject-foreign-sponsor", CellScriptRuntimeError::ScriptRoleMismatch as i64)?;
    let changed = page(&[StorageSnapshot { data_hash: [0x42; 32], ..record0 }, record1])?;
    let wrong = indexed_pool(node, node.build(&opened, vec![changed, wallet()], 1, expand_witness.clone())?, &pool);
    node.reject(&wrong, &storage, "native-storage-reject-history-replacement", CellScriptRuntimeError::AssertionFailed as i64)?;
    let expand = indexed_pool(node, node.build(&opened, vec![large, wallet()], 1, expand_witness)?, &pool);
    check_change(node, &expand, &opened[1..], minimum, maximum, 1, &owner)?;
    let expanded = recipe::compose(node, &storage, &page_type, StorageOperation::Expand, Some(pool_dependency(&pool)), expand)?
        .submit(node, &installed, "native-storage-expand", &BUDGET)?;

    let contract = node.build(&expanded, vec![page(&[record1])?, wallet()], 1, witness(StorageOperation::Contract, 0, FEE)?)?;
    check_change(node, &contract, &expanded[1..], maximum, minimum, 1, &owner)?;
    let contracted = recipe::compose(node, &storage, &page_type, StorageOperation::Contract, None, contract)?.submit(
        node,
        &installed,
        "native-storage-contract",
        &BUDGET,
    )?;
    let wrong =
        node.build(&contracted, vec![cell(node.owner(provider.key), None, vec![])], 0, witness(StorageOperation::Close, 0, FEE)?)?;
    node.reject(&wrong, &storage, "native-storage-reject-refund-redirect", CellScriptRuntimeError::ScriptRoleMismatch as i64)?;
    let close = node.build(&contracted, vec![wallet()], 0, witness(StorageOperation::Close, 0, FEE)?)?;
    check_change(node, &close, &contracted[1..], minimum, 0, 0, &owner)?;
    let close = recipe::compose(node, &storage, &page_type, StorageOperation::Close, None, close)?;
    close_with_reinclusion(node, &installed, close, &contracted)?;
    let after = current_cells.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    ensure!(before == after, "storage activity changed live pool or reserve bytes");
    node.records.push(json!({"case":"native-storage-pool-and-refund-reconciliation","status":"matched",
        "small_occupied_shannons":minimum,"large_occupied_shannons":maximum,"wallet_fee_shannons":FEE,
        "native_principal_shannons":pool.state.reserve_a,"token_inventory":pool.state.reserve_b,"lp_supply":pool.state.total_lp,
        "unchanged_pool_outpoints":current_cells.iter().map(|point|point.as_slice().to_vec()).collect::<Vec<_>>() }));
    Ok(())
}

fn close_with_reinclusion(
    node: &mut Backend,
    installed: &[&Program],
    close: crate::recipe_builder::ComparedCandidate,
    contracted: &[packed::OutPoint],
) -> Result<()> {
    let before_tip = node.rpc.get_tip_header()?;
    let refund_inputs = contracted.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    let close = close.submit_for_replay(node, installed, "native-storage-close", &BUDGET)?;
    let hash = prefixed(close.signed.hash().as_slice());
    let first = node.node.rpc("get_transaction", vec![json!(hash)])?;
    ensure!(first["tx_status"]["status"] == "committed", "first closure did not commit");

    node.node.rpc("truncate", vec![json!(before_tip.hash)])?;
    let absent = node.node.rpc("get_transaction", vec![json!(hash)])?;
    ensure!(absent["tx_status"]["status"] != "committed", "rolled-back closure is still committed");
    node.live.remove(&close.points[0]);
    let restored = contracted.iter().map(|point| node.refresh(point)).collect::<Result<Vec<_>>>()?;
    ensure!(restored == refund_inputs, "rollback did not restore the same page and wallet funding");

    node.node.rpc("generate_block", vec![])?;
    let repeated = close.reinclude(node, "native-storage-reinclude-identical-close", &BUDGET)?;
    let second = node.node.rpc("get_transaction", vec![json!(hash)])?;
    ensure!(
        close.points == repeated
            && second["tx_status"]["status"] == "committed"
            && first["tx_status"]["block_hash"] != second["tx_status"]["block_hash"],
        "identical close did not reinclude into a different block"
    );
    node.records.push(json!({"case":"native-storage-rollback-reconciliation","status":"matched",
        "original":{"block_hash":first["tx_status"]["block_hash"]},
        "reincluded":{"block_hash":second["tx_status"]["block_hash"]},
        "restored_inputs":true,"same_refund_outpoint":prefixed(close.points[0].as_slice())}));
    Ok(())
}

fn check_change(
    node: &Backend,
    tx: &TransactionView,
    funding: &[packed::OutPoint],
    prior: u64,
    next: u64,
    change: usize,
    owner: &packed::Script,
) -> Result<()> {
    let fragments = funding.iter().map(|point| u64::from(node.live[point].0.capacity())).collect::<Vec<_>>();
    let expected = storage_change(&fragments, prior, next, FEE, owner.clone())?;
    let output = tx.outputs().get(change).context("missing owner refund")?;
    ensure!(output.lock() == *owner && u64::from(output.capacity()) == expected, "native storage refund differs from quote");
    Ok(())
}
