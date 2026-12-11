//! An immutable Type ID authorizes one ordered pair of deployed pool policies.

use super::super::liquidity_migration::{quote_authorized_migration, MigrationPolicy, MIGRATION_PLAN_BYTES};
use super::super::quote;
use super::{
    super::backend::{cell, prefixed, Backend, Program},
    target::{self, MigrationCommand, Pending, BUDGET, LIMITS},
    *,
};
use cellscript::{package::frozen_interface::EntrySelection, runtime_errors::CellScriptRuntimeError};
use cellscript_ckb_adapter::CkbSdkAcceptance;
use std::{collections::BTreeMap, fs, path::Path};

const MODE: u64 = 15;

struct PolicyCell {
    point: packed::OutPoint,
    lookalike: packed::OutPoint,
    identity: packed::Script,
}

impl PolicyCell {
    fn dependency(&self, node: &mut Backend, binding: MigrationPolicy) -> Result<packed::CellDep> {
        let (output, data) = node.refresh(&self.point)?;
        ensure!(
            output.type_().to_opt().as_ref() == Some(&self.identity) && data.as_ref() == binding.encode().as_slice(),
            "the live migration policy differs from its exact Type ID and authorized pair"
        );
        Ok(packed::CellDep::new_builder().out_point(self.point.clone()).build())
    }
}

fn publish_policy(
    node: &mut Backend,
    programs: &Programs,
    owner: &Wallet,
    funding: &packed::OutPoint,
    identity: packed::Script,
    binding: MigrationPolicy,
) -> Result<PolicyCell> {
    let duplicate_type = protocol::type_id_for_output(funding, 1);
    let lock = programs.minimum.script(&[]);
    let payload = binding.encode().to_vec();
    let outputs = vec![
        cell(lock.clone(), Some(identity.clone()), payload.clone()),
        cell(lock, Some(duplicate_type), payload),
        cell(node.owner(owner.key), None, vec![]),
    ];
    let tx = node.build(std::slice::from_ref(funding), outputs, 2, vec![])?;
    let points = node.commit(&node.sign(&tx)?, "publish-exact-migration-policy-and-lookalike")?;
    let policy = PolicyCell { point: points[0].clone(), lookalike: points[1].clone(), identity };
    ensure!(node.refresh(&policy.point)?.0.lock() == programs.minimum.script(&[]), "migration policy is not immutable");
    let unsigned = node.build(std::slice::from_ref(&policy.point), vec![cell(node.owner(owner.key), None, vec![])], 0, vec![])?;
    node.reject(
        &unsigned,
        &programs.minimum,
        "migration-policy-cell-cannot-be-spent",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    Ok(policy)
}

fn bind_entries(node: &Backend, identity: &packed::Script, cellc: &Path) -> Result<[Program; 2]> {
    let finance = node.run_dir.join("packages/finance");
    let literal = identity.calc_script_hash().as_slice().iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    fs::write(
        finance.join("migration-deployment/src/lib.cell"),
        format!("module finance_migration_deployment;\npublic fn migration_policy_type() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"),
    )?;
    let package = finance.join("migration-policy");
    let artifacts = node.run_dir.join("artifacts");
    let compile =
        |entry: &str, name: &str| Program::compile_entry(&package, name, EntrySelection::Lock(entry.into()), cellc, node, &artifacts);
    let source = compile("export", "migration-export")?;
    let destination = compile("import", "migration-import")?;
    ensure!(source.code() != destination.code(), "migration requires distinct independently deployed policies");
    Ok([source, destination])
}

fn initialise(
    node: &mut Backend,
    programs: &Programs,
    entries: &[&Program],
    controller: &Program,
    wallet: &mut Wallet,
    assets: [packed::Script; 2],
    configuration: (u64, u64, [u128; 2]),
) -> Result<Pool> {
    let (fee, nonce, [a, b]) = configuration;
    let (mut pool, tx) = protocol::initialise_with_controller(programs, controller, node, wallet, assets, fee, nonce, a, b)?;
    use crate::pool_operation_recipe::{initialise as genesis_recipe, Entries};
    let candidate = genesis_recipe(node, Entries { controller: (controller, &pool.controller), lp: (&programs.lp, &pool.lp) }, tx)?;
    let points = candidate.submit(node, entries, "initialise-pool-with-migration-policy", &BUDGET)?;
    pool.points = points[..3].to_vec();
    wallet.a = points[3].clone();
    wallet.b = points[4].clone();
    wallet.lp = Some(points[5].clone());
    Ok(pool)
}

struct AuthorizedRoute<'a> {
    entries: [&'a Program; 2],
    binding: MigrationPolicy,
    policy: PolicyCell,
}

impl AuthorizedRoute<'_> {
    fn candidate(
        &self,
        node: &mut Backend,
        programs: &Programs,
        pools: [&Pool; 2],
        owner: &Wallet,
        funding: &packed::OutPoint,
        request: Request,
    ) -> Result<Pending> {
        let source = snapshot(node, programs, pools[0])?;
        let destination = snapshot(node, programs, pools[1])?;
        let dep = self.policy.dependency(node, self.binding)?;
        let index = u64::try_from(node.deps.len())?;
        let (quote, proof) = quote_authorized_migration(&source, &destination, request, LIMITS, index)
            .map_err(|error| anyhow::anyhow!("authorized migration quote: {error:?}"))?;
        let transaction = target::candidate(
            node,
            programs,
            owner,
            pools,
            funding,
            MigrationCommand { plan: &quote, proof: &proof, request, entries: self.entries, mode: MODE, policy_dep: Some(dep) },
        )?;
        Ok(Pending { request, quote, proof: proof.into(), transaction })
    }
}

fn reject_policy_changes(node: &mut Backend, route: &AuthorizedRoute<'_>, pending: &Pending) -> Result<()> {
    let valid = &pending.transaction;
    let expected = CellScriptRuntimeError::AssertionFailed as i64;
    let mut deps = valid.cell_deps().into_iter().collect::<Vec<_>>();
    let policy = deps.pop().context("missing migration CellDep")?;
    ensure!(policy.out_point() == route.policy.point, "migration policy does not occupy the signed selector");
    let missing = valid.as_advanced_builder().set_cell_deps(deps.clone()).build();
    node.reject_one_of(&missing, &route.entries, "migration-policy-rejects-missing-dependency", expected)?;

    deps.push(policy.as_builder().out_point(route.policy.lookalike.clone()).build());
    let impostor = valid.as_advanced_builder().set_cell_deps(deps).build();
    node.reject_one_of(&impostor, &route.entries, "migration-policy-rejects-byte-identical-lookalike", expected)?;

    let mut moved = pending.proof.clone();
    moved[MIGRATION_PLAN_BYTES..].copy_from_slice(&32u64.to_le_bytes());
    let wrong_index = target::replace_plan(valid, &moved, true)?;
    node.reject_one_of(&wrong_index, &route.entries, "migration-policy-rejects-out-of-range-selector", expected)?;
    Ok(())
}

pub(crate) fn run(
    node: &mut Backend,
    programs: &Programs,
    owner: &mut Wallet,
    peer: &mut Wallet,
    assets: [packed::Script; 2],
    cellc: &Path,
    elf_hashes: &mut BTreeMap<String, String>,
) -> Result<()> {
    operations::split_wallets(node, programs, owner, peer, &assets)?;
    let funding = owner.funding()?;
    let identity = protocol::type_id_for_output(&funding, 0);
    let entries = bind_entries(node, &identity, cellc)?;
    let refs = [&entries[0], &entries[1]];
    for program in refs {
        elf_hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    }
    protocol::deploy_code(node, &refs, "deploy-source-and-destination-migration-policies")?;
    let mut all = programs.all();
    all.extend(refs);

    let mut source = initialise(node, programs, &all, refs[0], owner, assets.clone(), (31, 821, [10_000, 50_000]))?;
    std::mem::swap(&mut peer.a, &mut peer.b);
    let mut destination =
        initialise(node, programs, &all, refs[1], peer, [assets[1].clone(), assets[0].clone()], (45, 822, [10_000, 20_000]))?;
    let binding = MigrationPolicy {
        genesis: node.network_domain,
        source_pool: source.identity.calc_script_hash().unpack(),
        destination_pool: destination.identity.calc_script_hash().unpack(),
        source_code: source.controller.code_hash().unpack(),
        destination_code: destination.controller.code_hash().unpack(),
    };
    let policy = publish_policy(node, programs, owner, &funding, identity, binding)?;
    let route = AuthorizedRoute { entries: refs, binding, policy };

    let owner_hash = node.owner(owner.key).calc_script_hash().unpack();
    let request = Request {
        owner: owner_hash,
        shares_to_burn: 2_000,
        minimum_withdrawal: [700, 3500],
        minimum_new_shares: 200,
        rebalance: Some(Rebalance {
            currency_in: destination.assets[0].calc_script_hash().unpack(),
            amount_in: 1200,
            minimum_output: 1900,
        }),
    };
    let holder_lp = owner.lp.clone();
    let legacy = operations::initialise(node, programs, owner, assets.clone(), 823)?;
    let legacy_funding = owner.funding()?;
    let legacy_candidate = route.candidate(node, programs, [&legacy, &destination], owner, &legacy_funding, request)?;
    node.reject_one_of(
        &legacy_candidate.transaction,
        &[&programs.pool, refs[1]],
        "migration-policy-rejects-source-without-migration-entry",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;
    owner.lp = holder_lp;

    let unapproved = initialise(node, programs, &all, refs[1], peer, destination.assets.clone(), (45, 824, [10_000, 20_000]))?;
    let unapproved_funding = owner.funding()?;
    let wrong_pool = route.candidate(node, programs, [&source, &unapproved], owner, &unapproved_funding, request)?;
    node.reject_one_of(
        &wrong_pool.transaction,
        &refs,
        "migration-policy-rejects-same-code-at-an-unapproved-pool",
        CellScriptRuntimeError::AssertionFailed as i64,
    )?;

    let funding = owner.funding()?;
    let before = route.candidate(node, programs, [&source, &destination], owner, &funding, request)?;
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &all, node, &before.transaction)?;
    let (signed, _) = prepared.sign(&all, node)?;
    CkbSdkAcceptance::new(&node.rpc).test_tx_pool_accept(&signed).context("authorized migration preflight")?;
    reject_policy_changes(node, &route, &before)?;

    let peer_funding = peer.funding()?;
    let (trade, state, _) = protocol::swap(programs, node, &destination, peer, peer_funding, 30, Direction::AForB)?;
    let points = bundle::submit_checked_with_budget(node, &all, &trade, "migration-policy-competing-destination-swap", &BUDGET)?;
    operations::apply_swap(&mut destination, peer, points, state);
    let stale = node.submit_stale_original(&signed)?;
    let rebuilt = route.candidate(node, programs, [&source, &destination], owner, &funding, request)?;
    ensure!(
        rebuilt.proof == before.proof
            && rebuilt.quote.predecessors[0] == before.quote.predecessors[0]
            && rebuilt.quote.predecessors[1] != before.quote.predecessors[1]
            && signed.hash() != rebuilt.transaction.hash(),
        "migration rebuild did not preserve the signed plan and its source"
    );
    node.records.push(json!({"case":"migration-policy-stale-destination","status":"stale-input-rejected","observation":stale,
        "old_raw_hash":prefixed(signed.hash().as_slice()),"rebuilt_raw_hash":prefixed(rebuilt.transaction.hash().as_slice())}));
    target::confirm(node, programs, &all, [&mut source, &mut destination], owner, &rebuilt, "migration-policy-authorized-swap")?;

    let funding = owner.funding()?;
    let remaining = protocol::value(node, owner.lp.as_ref().context("source shares missing before exit")?)?;
    let request = Request { shares_to_burn: remaining, rebalance: None, ..request };
    let exit = route.candidate(node, programs, [&source, &destination], owner, &funding, request)?;
    target::confirm(node, programs, &all, [&mut source, &mut destination], owner, &exit, "migration-policy-authorized-skip-and-exit")?;
    ensure!(owner.lp.is_none() && source.state.total_lp == quote::LOCKED_MINIMUM, "source LP exit is incomplete");

    for pool in [&source, &destination, &legacy, &unapproved] {
        let total =
            protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&pool.lp)))?;
        ensure!(total == pool.state.total_lp, "confirmed migration has an inconsistent LP supply");
    }
    for asset in &assets {
        let total = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset)))?;
        ensure!(total == 1_000_000, "authorized migration changed token supply");
    }
    route.policy.dependency(node, route.binding)?;
    node.records.push(json!({"case":"migration-policy-authorization","status":"matched",
        "type_hash":prefixed(route.policy.identity.calc_script_hash().as_slice()),
        "out_point":prefixed(route.policy.point.as_slice()),"policy_bytes":prefixed(&route.binding.encode()),
        "source_pool":prefixed(&route.binding.source_pool),"destination_pool":prefixed(&route.binding.destination_pool),
        "source_code":prefixed(&route.binding.source_code),"destination_code":prefixed(&route.binding.destination_code)}));
    Ok(())
}
