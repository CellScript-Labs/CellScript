//! Two distinct pools net the actual intermediate reserves on the real node.

use super::{
    backend::{cell, prefixed, Backend, CELL_CAPACITY, FEE},
    bundle, checked_operation, checked_operation_for_programs,
    protocol::{self, Pool, Programs, Wallet},
    quote,
    recipe_builder::Candidate,
    recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters},
};
use anyhow::{bail, ensure, Context, Result};
use cellscript::EntryWitnessArg as Arg;
use cellscript_ckb_adapter::recovery::RecoverySubject;
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::json;

#[path = "funded_route_recipe.rs"]
mod recipe;

fn bound(asset: &packed::Script, amount: u128) -> AssetAmountBound {
    AssetAmountBound { asset: asset.clone(), encoding: AmountEncoding::U128Le, amount }
}

struct Intent {
    controller: packed::Script,
    data: Vec<u8>,
    points: Vec<packed::OutPoint>,
}

struct Action {
    label: &'static str,
    owner: packed::Script,
    recipient: packed::Script,
    debits: Vec<AssetAmountBound>,
    credits: Vec<AssetAmountBound>,
    subjects: Vec<RecoverySubject>,
    capacity: u64,
    identity: Vec<u8>,
    single_action: bool,
}

fn submit(
    node: &mut Backend,
    programs: &Programs,
    reference: &TransactionView,
    recipe: Option<&Candidate>,
    action: Action,
) -> Result<Vec<packed::OutPoint>> {
    let id = ckb_hash::blake2b_256([action.label.as_bytes(), action.identity.as_slice()].concat());
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: id.into(),
        operation: action.label.into(),
        owner: action.owner,
        recipient: action.recipient,
        debits: action.debits,
        credits: action.credits,
        subjects: action.subjects,
        maximum_fee_shannons: FEE,
        maximum_capacity_debit_shannons: action.capacity,
        maximum_occupied_capacity_shannons: 100 * CELL_CAPACITY,
    })?;
    if action.single_action {
        let recipe = recipe.context("missing route funding Recipe")?;
        recipe.check_reference(reference)?;
        let observed = recipe
            .transaction
            .inputs()
            .into_iter()
            .map(|input| {
                let (output, data) = &node.live[&input.previous_output()];
                cellscript_ckb_adapter::ProtocolBundleLiveCellObservation {
                    out_point: input.previous_output(),
                    output: output.clone(),
                    data: data.clone(),
                }
            })
            .collect::<Vec<_>>();
        intent.verify_candidate(&recipe.transaction, &observed)?;
        let signed = node.sign(&recipe.transaction)?;
        ensure!(signed.data().as_slice() == node.sign(reference)?.data().as_slice(), "Recipe changed the signed route funding");
        let points = node.commit(&signed, action.label)?;
        recipe.record_settlement(node, serde_json::Value::Null)?;
        node.records.last_mut().context("missing single action commitment")?["application_policy"] = json!({
            "candidate_constraints":"checked-against-actual-resolved-inputs-and-packed-outputs",
            "adapter_path":"ordinary-single-action","custom_groups":1,
            "protocol_bundle_evidence":"not-applicable-fewer-than-two-custom-groups","durable_recovery_journal":"not-used-for-this-funding-step"});
        return Ok(points);
    }
    let installed = programs.all();
    if let Some(recipe) = recipe {
        let prepared = recipe.prepare(node, &installed, reference)?;
        let points = checked_operation_for_programs(node, &installed, &prepared, intent, action.label, None, Some(reference))?;
        recipe.record_settlement(node, prepared.report["offline_report"]["bundle_hash"].clone())?;
        return Ok(points);
    }
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &installed, node, reference)?;
    checked_operation(node, programs, &prepared, intent, action.label)
}

fn initialise_pool(
    programs: &Programs,
    node: &mut Backend,
    wallet: &mut Wallet,
    assets: [packed::Script; 2],
    second: bool,
) -> Result<Pool> {
    let (a, b, fee, nonce) = if second { (200_000, 600_000, 50, 102) } else { (100_000, 500_000, 30, 101) };
    let (mut pool, unsigned) = protocol::initialise(programs, node, wallet, assets, fee, nonce, a, b)?;
    let points = submit(
        node,
        programs,
        &unsigned,
        None,
        Action {
            label: "initialise-authentic-route-pool",
            owner: node.owner(wallet.key),
            recipient: node.owner(wallet.key),
            debits: vec![bound(&pool.assets[0], a), bound(&pool.assets[1], b)],
            credits: vec![AssetAmountBound {
                asset: pool.lp.clone(),
                amount: pool.state.total_lp - quote::LOCKED_MINIMUM,
                encoding: AmountEncoding::PoolShares {
                    pool: pool.identity.calc_script_hash().unpack(),
                    controller_code: pool.controller.code_hash().unpack(),
                },
            }],
            subjects: vec![RecoverySubject::Lock(pool.controller.clone())],
            capacity: 3 * CELL_CAPACITY + FEE,
            identity: pool.identity.as_slice().to_vec(),
            single_action: false,
        },
    )?;
    pool.points = points[..3].to_vec();
    wallet.a = points[3].clone();
    wallet.b = points[4].clone();
    wallet.lp = Some(points[5].clone());
    Ok(pool)
}

struct RouteRequest {
    mode: u64,
    maximum: u128,
    desired: u128,
    over_budget: bool,
}

fn prepare(programs: &Programs, node: &mut Backend, pools: &[Pool; 2], user: &mut Wallet, request: &RouteRequest) -> Result<Intent> {
    let RouteRequest { mode, maximum, desired, .. } = *request;
    let data = programs.route.data(
        "RouteIntent",
        &[
            ("pool_a", pools[0].identity.calc_script_hash().as_slice().to_vec()),
            ("controller_a", pools[0].controller.calc_script_hash().as_slice().to_vec()),
            ("pool_b", pools[1].identity.calc_script_hash().as_slice().to_vec()),
            ("controller_b", pools[1].controller.calc_script_hash().as_slice().to_vec()),
            ("asset_x", pools[0].assets[0].calc_script_hash().as_slice().to_vec()),
            ("asset_y", pools[0].assets[1].calc_script_hash().as_slice().to_vec()),
            ("asset_z", pools[1].assets[1].calc_script_hash().as_slice().to_vec()),
            ("authorizer", node.owner(user.key).calc_script_hash().as_slice().to_vec()),
            ("maximum_input_x", maximum.to_le_bytes().to_vec()),
            ("minimum_output_z", desired.to_le_bytes().to_vec()),
            ("exact_output_z", (if mode == 0 { 0u128 } else { desired }).to_le_bytes().to_vec()),
            ("maximum_fee", FEE.to_le_bytes().to_vec()),
            ("maximum_capacity_debit", (2 * CELL_CAPACITY).to_le_bytes().to_vec()),
            ("nonce", mode.to_le_bytes().to_vec()),
        ],
    )?;
    let controller = programs.route.script(&ckb_hash::blake2b_256(&data));
    let funding = user.funding()?;
    let held = protocol::value(node, &user.a)?;
    let capacity = cell(controller.clone(), None, vec![]);
    let inputs = [user.a.clone(), funding];
    let outputs = [
        cell(
            controller.clone(),
            Some(pools[0].assets[0].clone()),
            programs.asset.data("AssetData", &[("amount", held.to_le_bytes().to_vec())])?,
        ),
        (capacity.0.as_builder().capacity(5 * CELL_CAPACITY).build(), capacity.1),
        cell(controller.clone(), None, data.clone()),
        cell(node.owner(user.key), None, vec![]),
    ];
    let opened = recipe::fund(node, programs, &inputs, &outputs)?;
    let unsigned = node.build(&inputs, outputs.into(), 3, vec![programs.asset.witness(&[])?])?;
    let points = submit(
        node,
        programs,
        &unsigned,
        Some(&opened),
        Action {
            label: "fund-authenticated-x-only-route-intent",
            owner: node.owner(user.key),
            recipient: controller.clone(),
            debits: vec![bound(&pools[0].assets[0], held)],
            credits: vec![bound(&pools[0].assets[0], held)],
            subjects: vec![RecoverySubject::Type(pools[0].assets[0].clone())],
            capacity: 7 * CELL_CAPACITY + FEE,
            identity: controller.as_slice().to_vec(),
            single_action: true,
        },
    )?;
    Ok(Intent { controller, data, points: points[..3].to_vec() })
}

fn pool_witness(programs: &Programs, mode: u64, q: quote::SwapQuote, [input, output]: [u64; 2]) -> Result<packed::WitnessArgs> {
    programs.pool.witness(&[
        Arg::U64(if mode == 0 { 5 } else { 7 }),
        Arg::U64(input),
        Arg::U64(output),
        Arg::U128(q.amount_in),
        Arg::U128(if mode == 0 { 0 } else { q.amount_out }),
        Arg::U128(0),
        Arg::U128(0),
        Arg::U128(if mode == 0 { q.amount_out } else { 0 }),
        Arg::Hash([0; 32]),
    ])
}

fn execute_route(
    programs: &Programs,
    node: &mut Backend,
    pools: &mut [Pool; 2],
    user: &mut Wallet,
    request: RouteRequest,
    tails: &[packed::OutPoint],
    manager: Option<packed::OutPoint>,
) -> Result<()> {
    let mode = request.mode;
    let known = [pools[0].points.clone(), pools[1].points.clone(), vec![user.a.clone()]].concat();
    let clock = super::operations::Clock::start(node, programs, &known)?;
    let intent = prepare(programs, node, pools, user, &request)?;
    let rejection_clock = super::operations::Clock::start(node, programs, &pools[0].points)?;
    let legs = pools.each_ref().map(|pool| quote::RouteLeg {
        pool_id: pool.identity.calc_script_hash().unpack(),
        asset_a: pool.assets[0].calc_script_hash().unpack(),
        asset_b: pool.assets[1].calc_script_hash().unpack(),
        state: pool.state,
        direction: quote::Direction::AForB,
    });
    let quoted = if mode == 0 {
        node.measure_quote("two-pool-route-exact-input", || quote::route_exact_in(legs, request.maximum, request.desired))?
    } else {
        node.measure_quote("two-pool-route-exact-output", || quote::route_exact_out(legs, request.desired, request.maximum))?
    };
    let quotations = quoted.legs;
    if quotations[0].amount_out != quotations[1].amount_in {
        bail!("intermediate reserve flows are not equal");
    }
    let spent = quotations[0].amount_in;
    let received = quotations[1].amount_out;
    let authority = user.funding()?;
    let mut outputs = vec![];
    for (index, pool) in pools.iter().enumerate() {
        let next = quotations[index].next;
        outputs.extend([
            cell(
                pool.controller.clone(),
                Some(pool.identity.clone()),
                protocol::pool_data(programs, node, pool, next, pool.revision + 1)?,
            ),
            protocol::reserve(programs, pool, 0, next.reserve_a)?,
            protocol::reserve(programs, pool, 1, next.reserve_b)?,
        ]);
    }
    let amount_data = |amount: u128| programs.asset.data("AssetData", &[("amount", amount.to_le_bytes().to_vec())]);
    let remaining =
        protocol::value(node, &intent.points[0])?.checked_sub(spent).context("route spend exceeds the intent's asset balance")?;
    outputs.extend([
        cell(intent.controller.clone(), Some(pools[0].assets[0].clone()), amount_data(remaining)?),
        cell(intent.controller.clone(), Some(pools[1].assets[1].clone()), amount_data(received)?),
        cell(intent.controller.clone(), None, vec![]),
        cell(intent.controller.clone(), None, intent.data.clone()),
        node.live[&authority].clone(),
    ]);
    let mut inputs = [pools[0].points.clone(), pools[1].points.clone(), intent.points.clone(), vec![authority.clone()]].concat();
    let approval = if let Some(hook) = &programs.route_hook {
        Some(hook.append_manager(node, &mut inputs, &mut outputs, manager.context("missing route manager funding")?, mode)?)
    } else {
        None
    };
    let headers = approval.map_or_else(Vec::new, |_| vec![node.network_domain.pack()]);
    let unsigned = node.build_with_header_deps(
        &inputs,
        outputs.clone(),
        8,
        vec![
            pool_witness(programs, mode, quotations[0], [0, 0])?,
            programs.asset.witness(&[])?,
            programs.asset.witness(&[])?,
            pool_witness(programs, mode, quotations[1], [3, 3])?,
            packed::WitnessArgs::default(),
            programs.asset.witness(&[])?,
            programs.route.witness(&[Arg::U64(mode), Arg::U64(8), Arg::U64(9)])?,
        ],
        &headers,
    )?;
    let unsigned = if let Some(hook) = &programs.route_hook { hook.bind_dependency(node, &unsigned)? } else { unsigned };
    if request.over_budget {
        let hook = programs.route_hook.as_ref().context("missing policy for the over-budget route")?;
        anyhow::ensure!(spent * 10_000 > pools[0].state.reserve_a * 125, "fixture does not exceed the first pool's policy");
        hook.reject_budget(node, &programs.route, &unsigned)?;
        return recover_rejected_intent(programs, node, user, intent, &pools[0].assets[0], authority);
    }
    if let Some(hook) = programs.route_hook.as_ref().filter(|_| mode == 0) {
        hook.check_mutations(node, &programs.route, &unsigned)?;
    }
    let unsigned = if node.c4 {
        let input_prefix = unsigned.inputs().len();
        let output_prefix = unsigned.outputs().len();
        let extended = super::operations::append_unrelated(node, &unsigned, tails, 8)?;
        super::operations::permutation_pair(
            node,
            programs,
            extended,
            input_prefix,
            output_prefix,
            8,
            if mode == 0 { "c3-exact-input" } else { "c3-exact-output" },
        )?
    } else {
        unsigned
    };
    let mut redirected = unsigned.outputs().into_iter().collect::<Vec<_>>();
    redirected[7] = redirected[7].clone().as_builder().lock(node.owner(node.key_labels[1])).build();
    node.reject(
        &unsigned.as_advanced_builder().set_outputs(redirected).build(),
        &programs.route,
        "actual-route-rejects-redirected-final-z-credit",
        cellscript::runtime_errors::CellScriptRuntimeError::ScriptRoleMismatch.code() as i64,
    )?;
    if node.c4 {
        super::operations::reject_tail_fee(
            node,
            &unsigned,
            &programs.route,
            if mode == 0 {
                "actual-c3-c4-exact-input-rejects-tail-fee-slack"
            } else {
                "actual-c3-c4-exact-output-rejects-tail-fee-slack"
            },
        )?;
    }
    rejection_clock.record(
        node,
        programs,
        if mode == 0 { "c3-exact-input-late-reject-recipient" } else { "c3-exact-output-late-reject-recipient" },
    )?;
    let routed = recipe::settle(
        node,
        programs,
        recipe::Settlement { inputs: &inputs, outputs: &outputs, tails, headers: &headers, quotations: &quotations, mode },
    )?;
    let points = submit(
        node,
        programs,
        &unsigned,
        Some(&routed),
        Action {
            label: if mode == 0 {
                "actual-two-distinct-pool-exact-input-route"
            } else {
                "actual-two-distinct-pool-exact-output-route"
            },
            owner: intent.controller.clone(),
            recipient: intent.controller.clone(),
            debits: vec![bound(&pools[0].assets[0], request.maximum)],
            credits: vec![bound(&pools[1].assets[1], request.desired)],
            subjects: vec![
                RecoverySubject::Lock(intent.controller.clone()),
                RecoverySubject::Type(pools[0].identity.clone()),
                RecoverySubject::Type(pools[1].identity.clone()),
            ],
            capacity: 2 * CELL_CAPACITY,
            identity: intent.controller.as_slice().to_vec(),
            single_action: false,
        },
    )?;
    let record = node.records.last_mut().context("missing routed commitment")?;
    record["route_flows"] = json!({"amount_mode":if mode==0{"exact-input"}else{"exact-output"},"spent_x":spent.to_string(),"intermediate_y":quotations[0].amount_out.to_string(),
        "received_z":received.to_string(),"taker_y_input":false,"new_output_used_as_input":false,"pool_identities":[prefixed(pools[0].identity.as_slice()),prefixed(pools[1].identity.as_slice())]});
    if let Some(approval) = approval {
        record["route_hook"] = json!({"approval": prefixed(&approval), "manager": prefixed(inputs[10].as_slice())});
    }
    for (index, pool) in pools.iter_mut().enumerate() {
        pool.points = points[index * 3..index * 3 + 3].to_vec();
        pool.state = quotations[index].next;
        pool.revision += 1;
    }
    let authority = user.funding()?;
    let x = protocol::value(node, &points[6])?;
    let z = protocol::value(node, &points[7])?;
    let release_inputs = [points[8].clone(), points[6].clone(), points[7].clone(), points[9].clone(), authority];
    let release_outputs = [
        protocol::token(programs, node, &pools[0].assets[0], user.key, x)?,
        protocol::token(programs, node, &pools[1].assets[1], user.key, z)?,
        cell(node.owner(user.key), None, vec![]),
    ];
    let released = recipe::release(node, programs, &release_inputs, &release_outputs, true)?;
    let unsigned = node.build(
        &release_inputs,
        release_outputs.into(),
        2,
        vec![
            programs.route.witness(&[Arg::U64(2), Arg::U64(3), Arg::U64(4)])?,
            programs.asset.witness(&[])?,
            programs.asset.witness(&[])?,
        ],
    )?;
    let points = submit(
        node,
        programs,
        &unsigned,
        Some(&released),
        Action {
            label: "actual-route-authorizer-unwraps-residual-assets-and-capacity",
            owner: intent.controller.clone(),
            recipient: node.owner(user.key),
            debits: vec![bound(&pools[0].assets[0], x), bound(&pools[1].assets[1], z)],
            credits: vec![bound(&pools[0].assets[0], x), bound(&pools[1].assets[1], z)],
            subjects: vec![RecoverySubject::Lock(intent.controller.clone())],
            capacity: 20 * CELL_CAPACITY,
            identity: intent.controller.as_slice().to_vec(),
            single_action: false,
        },
    )?;
    user.a = points[0].clone();
    clock.record(
        node,
        programs,
        if mode == 0 { "c3-exact-input-funded-route-and-unwrap" } else { "c3-exact-output-funded-route-and-unwrap" },
    )?;
    Ok(())
}

fn recover_rejected_intent(
    programs: &Programs,
    node: &mut Backend,
    user: &mut Wallet,
    intent: Intent,
    asset: &packed::Script,
    authority: packed::OutPoint,
) -> Result<()> {
    let balance = protocol::value(node, &intent.points[0])?;
    let mut inputs = intent.points;
    inputs.push(authority);
    let outputs = [protocol::token(programs, node, asset, user.key, balance)?, cell(node.owner(user.key), None, vec![])];
    let released = recipe::release(node, programs, &inputs, &outputs, false)?;
    let tx = node.build(&inputs, outputs.into(), 1, vec![programs.route.witness(&[Arg::U64(2), Arg::U64(2), Arg::U64(3)])?])?;
    let installed = programs.all();
    let prepared = released.prepare(node, &installed, &tx)?;
    let points = released.submit(
        node,
        &installed,
        prepared,
        &tx,
        "route-hook-authorizer-recovers-the-rejected-intent",
        &super::CommitBudget { cycles: 12_000_000, transaction_bytes: 8192, witness_bytes: 1024 },
    )?;
    user.a = points[0].clone();
    anyhow::ensure!(protocol::value(node, &user.a)? == balance, "rejected route did not refund the full X position");
    Ok(())
}

pub fn run(programs: &Programs, node: &mut Backend, provider: &mut Wallet, assets: [packed::Script; 2]) -> Result<()> {
    eprintln!("[finance-node] genuine third issuer and separate X-only route authorizer");
    let key = node.key_labels[2];
    let funding = if programs.route_hook.is_some() { 10 } else { 8 };
    let inputs = (0..=funding).map(|_| provider.funding()).collect::<Result<Vec<_>>>()?;
    let mut outputs = (0..funding)
        .map(|_| {
            let cell = cell(node.owner(key), None, vec![]);
            (cell.0.as_builder().capacity(10 * CELL_CAPACITY).build(), cell.1)
        })
        .collect::<Vec<_>>();
    outputs.push(cell(node.owner(provider.key), None, vec![]));
    let unsigned = node.build(&inputs, outputs, funding, vec![])?;
    let points = node.commit(&node.sign(&unsigned)?, "real-signed-route-authorizer-capacity-funding")?;
    let mut user =
        Wallet { key, funding: points[..funding].to_vec(), a: packed::OutPoint::default(), b: packed::OutPoint::default(), lp: None };
    let z = programs.asset.script(node.owner(key).calc_script_hash().as_slice());
    let funding = user.funding()?;
    let unsigned = node.build(
        &[funding],
        vec![protocol::token(programs, node, &z, provider.key, 1_000_000)?, cell(node.owner(key), None, vec![])],
        1,
        vec![programs.asset.witness(&[])?],
    )?;
    let z_wallet = node.commit(&node.sign(&unsigned)?, "genuine-third-asset-issued-with-real-distinct-issuer-signature")?[0].clone();
    let first = initialise_pool(programs, node, provider, assets.clone(), false)?;
    let mut second_provider =
        Wallet { key: provider.key, funding: std::mem::take(&mut provider.funding), a: provider.b.clone(), b: z_wallet, lp: None };
    let second = initialise_pool(programs, node, &mut second_provider, [assets[1].clone(), z.clone()], true)?;
    provider.funding = second_provider.funding;
    provider.b = second_provider.a;
    let funding = provider.funding()?;
    let remaining = protocol::value(node, &provider.a)?.checked_sub(5000).context("provider lacks the requested route funding")?;
    let unsigned = node.build(
        &[provider.a.clone(), funding],
        vec![
            protocol::token(programs, node, &assets[0], key, 5000)?,
            protocol::token(programs, node, &assets[0], provider.key, remaining)?,
            cell(node.owner(provider.key), None, vec![]),
        ],
        2,
        vec![programs.asset.witness(&[])?],
    )?;
    let points = node.commit(&node.sign(&unsigned)?, "distinct-route-user-receives-only-x-and-no-y-or-z")?;
    user.a = points[0].clone();
    provider.a = points[1].clone();
    if node
        .live
        .values()
        .any(|(output, _)| output.lock() == node.owner(key) && output.type_().to_opt().is_some_and(|s| s == assets[1] || s == z))
    {
        bail!("route authorizer unexpectedly owns Y or Z before routing");
    }
    let mut pools = [first, second];
    for mode in 0..=1 {
        eprintln!("[finance-node] real two-pool route amount mode {mode}");
        let tails = if node.c4 {
            super::operations::fund_unrelated(node, provider, if mode == 0 { "c3-exact-input" } else { "c3-exact-output" })?
        } else {
            vec![]
        };
        let manager = programs.route_hook.as_ref().map(|_| provider.funding()).transpose()?;
        let (maximum, desired) = if mode == 0 { (1000, 10000) } else { (1200, 12000) };
        execute_route(
            programs,
            node,
            &mut pools,
            &mut user,
            RouteRequest { mode, maximum, desired, over_budget: false },
            &tails,
            manager,
        )?;
    }
    if programs.route_hook.is_some() {
        let request = RouteRequest { mode: 0, maximum: 1600, desired: 10000, over_budget: true };
        execute_route(programs, node, &mut pools, &mut user, request, &[], Some(provider.funding()?))?;
    }
    let total = protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&z)))?;
    if total != 1_000_000 {
        bail!("third asset supply changed");
    }
    node.records.push(json!({"case":"actual-pure-two-pool-route-accounting","status":"matched","third_asset_total":total.to_string(),"distinct_full_asset_identities":[prefixed(assets[0].as_slice()),prefixed(assets[1].as_slice()),prefixed(z.as_slice())],"route_modes":["exact-input","exact-output"],"financial_execution":"actual-node-send-and-commit"}));
    Ok(())
}
