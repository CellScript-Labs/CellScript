use super::{
    backend::{cell, copy_package, prefixed, Backend, Cell, Program},
    bundle,
    cell_index::{CellIndex, Filter},
    cell_index_rpc::sync_node_tip,
    pool_client::{script_hash, PoolKey, KEY_BYTES, STATE_BYTES},
    protocol::{deploy_and_fund, issue_asset, reserve_cell, token_cell, value, Wallet},
};
use anyhow::{ensure, Context, Result};
use cellscript::EntryWitnessArg as Arg;
use cellscript_ckb_adapter::CkbSdkAcceptance;
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::{json, Value};
use std::{fs, path::Path};

pub struct Programs {
    asset: Program,
    reserve: Program,
    state_lock: Program,
    pool: Program,
}

impl Programs {
    pub fn compile(node: &Backend, root: &Path, cellc: &Path) -> Result<Self> {
        let packages = node.run_dir.join("packages");
        let finance = packages.join("finance");
        copy_package(&root.join("examples/finance"), &finance)?;
        copy_package(&root.join("examples/finance_math"), &packages.join("finance_math"))?;
        let artifacts = node.run_dir.join("artifacts");
        let compile =
            |name, action| Program::compile(&finance.join(name), name, action, cellc, &node.chain, &node.genesis, &artifacts);
        let asset = compile("asset", true)?;
        let reserve = compile("reserve", false)?;
        let state_lock = compile("concentrated-state-lock", false)?;
        let mut bindings = String::from("module finance_concentrated_deployment;\n");
        for (name, hash) in [
            ("asset_code_hash", ckb_hash::blake2b_256(asset.code())),
            ("reserve_code_hash", ckb_hash::blake2b_256(reserve.code())),
            ("state_lock_code_hash", ckb_hash::blake2b_256(state_lock.code())),
            ("network_domain", node.network_domain),
        ] {
            let literal = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            bindings.push_str(&format!("public fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
        }
        fs::write(finance.join("concentrated-deployment/src/lib.cell"), bindings)?;
        let pool = compile("concentrated-pool", true)?;
        ensure!(pool.code().len() <= 64 * 1024, "concentrated pool exceeds its ELF budget");
        Ok(Self { asset, reserve, state_lock, pool })
    }

    pub fn all(&self) -> [&Program; 4] {
        [&self.asset, &self.reserve, &self.state_lock, &self.pool]
    }

    fn outputs(&self, key: &PoolKey, identity: &packed::Script, revision: u64, surplus: [u128; 2]) -> Result<Vec<Cell>> {
        let lock = self.state_lock.script(identity.calc_script_hash().as_slice());
        let data = self.pool.data("PoolState", &key.idle_state_fields(revision, surplus))?;
        ensure!(data.len() == STATE_BYTES && data[..KEY_BYTES] == key.bytes(), "pool key differs from generated state encoding");
        Ok(vec![
            cell(lock.clone(), Some(identity.clone()), data),
            reserve_cell(&self.reserve, &key.assets[0], identity, &lock, surplus[0])?,
            reserve_cell(&self.reserve, &key.assets[1], identity, &lock, surplus[1])?,
        ])
    }
}

struct Pool {
    key: PoolKey,
    identity: packed::Script,
    state: packed::OutPoint,
    assets: [packed::OutPoint; 2],
}

pub fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let funding = [4, 2, 4, 2];
    let keys: [u8; 4] = node.key_labels.as_slice().try_into().context("expected four fixture issuers")?;
    let [mut first, mut first_issuer, mut second, mut second_issuer] =
        deploy_and_fund(node, &programs.all(), std::array::from_fn(|index| (keys[index], funding[index])))?;

    let first_pool = genesis(node, programs, &mut first, &mut first_issuer, 0, 30, 60)?;
    let second_pool = genesis(node, programs, &mut second, &mut second_issuer, 1, 9, 10)?;
    ensure!(
        first_pool.identity != second_pool.identity && first_pool.identity.code_hash() == second_pool.identity.code_hash(),
        "pool identities must differ while sharing the deployed code"
    );
    ensure!(
        first_pool.key.assets.iter().all(|asset| !second_pool.key.assets.contains(asset)),
        "the pools must use distinct asset pairs"
    );
    let first_donation = donation(node, programs, &first_pool, &mut first, [50, 20])?;
    let second_donation = donation(node, programs, &second_pool, &mut second, [51, 20])?;
    ensure!(
        !first_donation.input_pts_iter().any(|point| second_donation.input_pts_iter().any(|other| point == other)),
        "donations unexpectedly share an input"
    );
    let (first_signed, first_admission) = submit(node, programs, &first_donation)?;
    let (second_signed, second_admission) = submit(node, programs, &second_donation)?;
    let first_outputs = node.complete_submitted(&first_signed, "concentrated-first-idle-donation", first_admission)?;
    let second_outputs = node.complete_submitted(&second_signed, "concentrated-second-idle-donation", second_admission)?;

    let filters = [&first_pool, &second_pool].map(|pool| Filter::TypeHash(script_hash(&pool.identity)));
    let mut index = CellIndex::new(node.network_domain, filters.to_vec(), 64).map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let tip = sync_node_tip(&mut index, &node.rpc, 4096).map_err(|error| anyhow::anyhow!("{error:?}"))?;
    ensure!(index.cells().count() == 2, "index should track two live states");
    let mut pools = Vec::new();
    for (pool, outputs, reserves) in [(first_pool, first_outputs, [50, 20]), (second_pool, second_outputs, [51, 20])] {
        let indexed = index.get(&outputs[0]).context("pool successor missing from block index")?;
        ensure!(index.get(&pool.state).is_none(), "spent pool predecessor still appears live");
        let (state, data) = node.refresh(&outputs[0])?;
        ensure!(indexed.output == state && indexed.data == data, "indexed state differs from the live Cell RPC");
        let observed = pool
            .key
            .inspect_candidate(node.network_domain, &pool.identity, &programs.state_lock.script(&[]).code_hash(), &state, &data)
            .context("live pool state does not match the canonical profile")?;
        ensure!(observed.revision == 1 && observed.occupied_shannons == 61_000_000_000, "unexpected pool revision or capacity");
        for (asset_index, amount) in reserves.into_iter().enumerate() {
            let point = &outputs[asset_index + 1];
            let actual = node.refresh(point)?;
            let expected = reserve_cell(&programs.reserve, &pool.key.assets[asset_index], &pool.identity, &state.lock(), amount)?;
            ensure!(actual == expected, "continuing reserve differs from the canonical output");
            ensure!(value(node, &outputs[asset_index + 3])? + amount == 1_000_000, "asset balance changed");
        }
        pools.push(json!({"type_hash":prefixed(&script_hash(&pool.identity)), "state_out_point":prefixed(outputs[0].as_slice()),
            "asset_type_hashes":pool.key.assets.each_ref().map(|asset| prefixed(&script_hash(asset))),
            "block_hash":prefixed(&indexed.created_in.hash), "block_height":indexed.created_in.height,
            "fee_bps":observed.fee_bps,"tick_spacing":observed.tick_spacing,"revision":observed.revision,
            "occupied_state_shannons":observed.occupied_shannons,"idle_reserves":reserves}));
    }
    Ok(json!({"pools":pools,"shared_pool_elf_bytes":programs.pool.code().len(),"index_tip_hash":prefixed(&tip.hash),
        "donation_inputs_disjoint":true,"both_donations_submitted_before_mining":true}))
}

fn genesis(
    node: &mut Backend,
    programs: &Programs,
    wallet: &mut Wallet,
    second_issuer: &mut Wallet,
    state_index: usize,
    fee: u64,
    spacing: u64,
) -> Result<Pool> {
    let a = issue_asset(&programs.asset, node, wallet.key, wallet.key, wallet.funding()?, "concentrated-asset-a-issuance")?;
    let b =
        issue_asset(&programs.asset, node, second_issuer.key, wallet.key, second_issuer.funding()?, "concentrated-asset-b-issuance")?;
    let mut assets = [a, b];
    assets.sort_by_key(|(asset, _)| script_hash(asset));
    let [(a, a_point), (b, b_point)] = assets;
    let deployment = ckb_hash::blake2b_256(
        [programs.asset.code(), programs.reserve.code(), programs.state_lock.code()].map(ckb_hash::blake2b_256).concat(),
    );
    let key = PoolKey { assets: [a, b], network: node.network_domain, deployment, fee, spacing };
    let funding = wallet.funding()?;
    let origin = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let identity = key.genesis_script(programs.pool.script(&[]).code_hash(), &origin, state_index as u64);
    let mut outputs = vec![cell(node.owner(wallet.key), None, vec![]); state_index];
    outputs.extend(programs.outputs(&key, &identity, 0, [0, 0])?);
    for point in [&a_point, &b_point] {
        outputs.push(node.refresh(point)?);
    }
    let change = outputs.len();
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let mut witnesses = vec![packed::WitnessArgs::default(); state_index];
    witnesses.push(programs.pool.witness(&[Arg::U64(0), Arg::U64(state_index as u64)])?);
    let tx = node.build(&[funding, a_point, b_point], outputs, change, witnesses)?;
    let (signed, admission) = submit(node, programs, &tx)?;
    let points = node.complete_submitted(&signed, &format!("concentrated-genesis-at-output-{state_index}"), admission)?;
    let (state, data) = node.refresh(&points[state_index])?;
    let observed = key
        .inspect_candidate(node.network_domain, &identity, &programs.state_lock.script(&[]).code_hash(), &state, &data)
        .context("live genesis state differs from the canonical profile")?;
    ensure!(observed.revision == 0, "unexpected pool genesis revision");
    Ok(Pool {
        key,
        identity,
        state: points[state_index].clone(),
        assets: [points[state_index + 3].clone(), points[state_index + 4].clone()],
    })
}

fn donation(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &mut Wallet,
    reserves: [u128; 2],
) -> Result<TransactionView> {
    let inputs = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), u32::from(pool.state.index()) + 1),
        packed::OutPoint::new(pool.state.tx_hash(), u32::from(pool.state.index()) + 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
        wallet.funding()?,
    ];
    for point in &inputs {
        node.refresh(point)?;
    }
    let mut outputs = programs.outputs(&pool.key, &pool.identity, 1, reserves)?;
    for (index, amount) in reserves.into_iter().enumerate() {
        let change = value(node, &pool.assets[index])?.checked_sub(amount).context("wallet cannot fund idle donation")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[index], wallet.key, change)?);
    }
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    node.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?])
}

fn submit(node: &Backend, programs: &Programs, tx: &TransactionView) -> Result<(TransactionView, Value)> {
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, tx)?;
    let (signed, signing) = prepared.sign(&programs.all(), node)?;
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
    let pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
    let witness_bytes = signed.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    ensure!(
        dry.aggregate_cycles <= 5_000_000
            && pool.tx_pool_cycles <= 5_000_000
            && signed.data().as_slice().len() <= 4096
            && witness_bytes <= 512,
        "concentrated pool transaction exceeded its fixed fixture budget"
    );
    let submission = acceptance.submit_signed_protocol_bundle(&signed, &signing, &pool)?;
    Ok((
        signed,
        json!({"formal_bundle":prepared.report,"signing":signing,"signed_node_execution":dry,"tx_pool":pool,"submission":submission}),
    ))
}
