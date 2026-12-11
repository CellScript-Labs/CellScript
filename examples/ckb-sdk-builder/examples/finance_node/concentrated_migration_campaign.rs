//! Generated migrations, competing same-pool commands, and owner fee collection.

use super::*;
use crate::{
    concentrated_settlement::{pair_receipt_fields, prepare_swap_pair, swap_witnesses, PairProof, SwapWitness},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::ChainSnapshot,
};
use serde::Deserialize;
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub(crate) const ORACLE: &str = include_str!("../../../../tests/support/finance_position_migration_campaign.mjs");

pub(super) struct Authorization<'a> {
    pub(super) minimum: &'a Program,
    pub(super) funding: packed::OutPoint,
    pub(super) permit: packed::Script,
}

#[derive(Clone, Copy, Deserialize)]
struct Trade {
    left: bool,
    exact_input: bool,
    amount: u64,
    limit: u64,
}

impl Trade {
    fn rebalance(self, bounds: [u64; 2]) -> Result<Rebalance> {
        let direction = if self.left { Direction::AToB } else { Direction::BToA };
        let amount = if self.exact_input {
            Amount::ExactInput { gross: self.amount, minimum_output: self.limit }
        } else {
            Amount::ExactOutput { output: self.amount, maximum_input: self.limit }
        };
        Ok(Rebalance {
            direction,
            amount,
            step_limit: 2,
            price_limit: range::price_at_tick(bounds[usize::from(!self.left)]).context("invalid campaign price limit")?,
        })
    }

    fn request(self, leg: &Leg<'_>) -> Result<Request> {
        let terms = self.rebalance(leg.position.position.boundaries)?;
        Ok(Request {
            direction: terms.direction,
            amount: terms.amount,
            fee_bps: leg.pool.key.fee,
            price_limit: terms.price_limit,
            step_limit: terms.step_limit,
        })
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Operation {
    Donate { amounts: [u64; 2] },
    Pair { orders: [Trade; 2], donations: [[u64; 2]; 3] },
    Migrate { withdraw: u64, deposit: u64, rebalance: Option<Trade> },
    Collect { pool: usize },
}

fn reference(root: &Path, seed: u64) -> Result<Value> {
    let support = root.join("tests/support");
    let entry = support.join("finance_position_migration_campaign.mjs");
    ensure!(
        fs::read(&entry)? == ORACLE.as_bytes()
            && fs::read(support.join("finance_concentrated_reference_math.mjs"))?
                == crate::concentrated_campaign::REFERENCE_MATH.as_bytes(),
        "migration oracle differs from application source"
    );
    let mut child = Command::new("node").arg(entry).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    child.stdin.take().context("missing oracle input")?.write_all(seed.to_string().as_bytes())?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "migration oracle: {}", String::from_utf8_lossy(&output.stderr));
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn observed(node: &mut Backend, legs: &[Leg<'_>; 2], actors: [u8; 2]) -> Result<Value> {
    let mut pools = Vec::new();
    for leg in legs {
        let live = leg.snapshot(node)?;
        let account = live.funding.account;
        let state = live.balances;
        let shares = live.funding.opening.liquidity;
        let bounds = live.funding.opening.boundaries;
        if shares != 0 {
            ensure!((bounds[0]..bounds[1]).contains(&state.tick) && state.liquidity == shares, "unexpected funded migration tick");
        }
        let pending = if shares == 0 {
            account
        } else {
            let initialized = live.ticks.initialized().collect::<BTreeMap<_, _>>();
            let range = TickRange::new(bounds[0], bounds[1], leg.pool.key.spacing).context("invalid campaign Position range")?;
            let lower = initialized.get(&bounds[0]).context("missing lower campaign tick")?;
            let upper = initialized.get(&bounds[1]).context("missing upper campaign tick")?;
            let inside = range
                .inside_growth(state.tick, state.growth, lower.growth_outside, upper.growth_outside)
                .context("invalid campaign fee growth")?;
            account.accrue(shares, inside, state.growth).context("invalid campaign accrual")?
        };
        pools.push(json!({"bounds":bounds,"price":state.price.to_string(),"tick":state.tick,
            "liquidity":state.liquidity,"revision":state.revision,"principal":state.principal.map(|v|v.to_string()),
            "inventory":state.position_fees.map(|v|v.to_string()),"growth":state.growth.map(|v|v.to_string()),
            "checkpoint":account.checkpoint.map(|v|v.to_string()),"owed":account.owed.map(|v|v.to_string()),
            "fraction":account.fraction.map(|v|v.to_string()),"claimable":pending.owed.map(|v|v.to_string())}));
    }
    let wallets = actors
        .into_iter()
        .map(|label| {
            let lock = node.owner(label);
            legs[0]
                .pool
                .key
                .assets
                .iter()
                .map(|asset| {
                    let own = node.live.values().filter(|(output, data)| {
                        output.lock() == lock && output.type_().to_opt().as_ref() == Some(asset) && data.len() == 16
                    });
                    sum_amounts(own).map(|value| value.to_string())
                })
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"pools":pools,"wallets":wallets}))
}

fn pair(
    node: &mut Backend,
    installed: &[&Program],
    target: &mut Leg<'_>,
    trader: &mut Wallet,
    orders: [Trade; 2],
    donations: [[u64; 2]; 3],
    label: &str,
) -> Result<Value> {
    let [first, second] = orders.map(|order| order.request(target));
    let requests = [first?, second?];
    let live = target.snapshot(node)?;
    let owner = node.owner(trader.key);
    let identity = script_hash(&target.pool.identity);
    let [a, b] = [&trader.a, &trader.b].map(|point| value(node, point));
    let opening = [a?, b?];
    let plan =
        prepare_swap_pair(identity, live.balances, live.ticks, opening, requests, donations).context("campaign ordered pair quote")?;
    let tape = PairProof::parse(&plan.proof, target.pool.key.fee).context("invalid campaign pair tape")?;
    ensure!(
        tape.donations == donations && tape.tapes.iter().all(|tape| tape.len() == crate::concentrated_settlement::STEP_BYTES),
        "ordered campaign pair left its single active interval"
    );
    let mut intermediate = opening;
    let sold = usize::from(!orders[0].left);
    for (side, wallet) in intermediate.iter_mut().enumerate() {
        *wallet -= u128::from(donations[0][side] + donations[1][side]);
    }
    intermediate[sold] -= u128::from(plan.amounts[0][0]);
    intermediate[1 - sold] += u128::from(plan.amounts[0][1]);

    let programs = target.programs;
    let mut outputs = pool_cells(programs, &target.pool, plan.successor)?;
    let receipt = receipt_script(identity, &target.position.cells[0], programs.swap.script(&[]).code_hash());
    let fields = pair_receipt_fields(identity, script_hash(&owner), requests[0], donations);
    outputs.push(cell(owner.clone(), Some(receipt), programs.swap.data("SwapReceipt", &fields)?));
    for (asset, amount) in target.pool.key.assets.iter().zip(plan.closing) {
        outputs.push(token_cell(&programs.asset, node, asset, trader.key, amount)?);
    }
    let change = outputs.len();
    outputs.push(cell(owner, None, vec![]));
    let fee = trader.funding()?;
    let inputs = target.position.cells[..3].iter().chain([&trader.a, &trader.b, &fee]).cloned().collect::<Vec<_>>();
    let coords = [Arg::U64(0), Arg::U64(0)];
    let witness = SwapWitness {
        state_input: 0,
        state_output: 0,
        pool_entry: programs.pool.witness(&coords)?,
        receipt_entry: programs.swap.witness(&coords)?,
        range_entries: None,
        proof: &plan.proof,
    };
    let witnesses = swap_witnesses([witness], inputs.len(), outputs.len())
        .map_err(|error| anyhow::anyhow!("migration pair witnesses: {error:?}"))?;
    let tx = node.build(&inputs, outputs, change, witnesses)?;
    let points = bundle::submit_checked_with_budget(node, installed, &tx, label, &SWAP_BUDGET)?;
    target.position.cells[..3].clone_from_slice(&points[..3]);
    target.position.balances = plan.successor;
    [trader.a, trader.b] = [points[4].clone(), points[5].clone()];
    ensure!(target.snapshot(node)?.ticks.root_hash() == plan.index.root_hash(), "confirmed pair has different tick history");
    Ok(json!({"amounts":plan.amounts,"intermediate":intermediate.map(|value|value.to_string())}))
}

fn collect(node: &mut Backend, installed: &[&Program], leg: &mut Leg<'_>, owner: &mut Wallet, label: &str) -> Result<Value> {
    let quote = quote_position_fees(node, leg.programs, &leg.pool, &leg.position.script)?;
    ensure!(
        quote.predecessors.each_ref().map(|cell| cell.out_point.clone()).as_slice() == leg.position.cells,
        "fee collection selected different live migration Cells"
    );
    let paid = quote.accrued.owed;
    let settlement = quote.collection(paid)?;
    let account = settlement.account;
    let programs = leg.programs;
    let mut outputs = pool_cells(programs, &leg.pool, settlement.pool)?;
    let data = programs.position.data("PositionState", &quote.position.fields_with_fees(account))?;
    outputs.push((quote.predecessors[3].output.clone(), data.into()));
    for (asset, amount) in leg.pool.key.assets.iter().zip(paid) {
        outputs.push(token_cell(&programs.asset, node, asset, owner.key, amount)?);
    }
    outputs.push(cell(node.owner(owner.key), None, vec![]));
    let mut inputs = leg.position.cells.clone();
    inputs.push(owner.funding()?);
    let coord = [Arg::U64(0), Arg::U64(0)];
    let witness = programs.pool.witness(&coord)?.as_builder().output_type(Some(Bytes::copy_from_slice(&quote.proof)).pack()).build();
    let tx = node.build(
        &inputs,
        outputs,
        6,
        vec![
            witness,
            packed::WitnessArgs::default(),
            packed::WitnessArgs::default(),
            position_witness(&programs.position, &leg.position.script, None)?,
        ],
    )?;
    let points = bundle::submit_checked_with_budget(node, installed, &tx, label, &BUDGET)?;
    leg.position.cells.clone_from_slice(&points[..4]);
    leg.position.balances = settlement.pool;
    leg.position.account = account;
    Ok(json!({"paid":paid}))
}

fn migrate_order(base: Order, command: Operation, target: &Leg<'_>) -> Result<Order> {
    let Operation::Migrate { withdraw, deposit, rebalance } = command else { anyhow::bail!("expected migration command") };
    let rebalance = rebalance.map(|swap| swap.rebalance(target.position.position.boundaries)).transpose()?;
    Ok(Order { withdraw, deposit, rebalance, ..base })
}

pub(super) fn run(
    node: &mut Backend,
    installed: &[&Program],
    mut legs: [Leg<'_>; 2],
    [mut owner, mut trader]: [Wallet; 2],
    authorization: Authorization<'_>,
    (root, seed): (&Path, u64),
) -> Result<()> {
    let reference = reference(root, seed)?;
    let records = reference["records"].as_array().context("missing generated migration records")?;
    ensure!(records.len() == 10, "unexpected generated migration history extent");
    let actors = [owner.key, trader.key];
    let base = Order {
        genesis: node.network_domain,
        pools: legs.each_ref().map(|leg| script_hash(&leg.pool.identity)),
        positions: legs.each_ref().map(|leg| script_hash(&leg.position.script)),
        owner: script_hash(&node.owner(owner.key)),
        policy_type: script_hash(&authorization.permit),
        policy_dep_index: node.deps.len().try_into()?,
        withdraw: 1,
        deposit: 1,
        minimum_withdrawal: [1, 1],
        maximum_deposit: [16; 2],
        maximum_fee: FEE,
        maximum_capacity_debit: CELL_CAPACITY,
        rebalance: None,
    };
    let outputs = vec![
        cell(authorization.minimum.script(&[]), Some(authorization.permit), base.permit_bytes().to_vec()),
        cell(node.owner(owner.key), None, vec![]),
    ];
    let permit = node.build(&[authorization.funding], outputs, 1, vec![])?;
    let points = node.commit(&node.sign(&permit)?, "publish-migration-campaign-permit")?;
    node.deps.push(packed::CellDep::new_builder().out_point(points[0].clone()).build());

    let opening = observed(node, &legs, actors)?;
    ensure!(opening == reference["opening"], "migration campaign opening differs: {opening}");
    let commands = records.iter().map(|row| &row["command"]).collect::<Vec<_>>();
    node.records.push(json!({"case":"migration-campaign-opening","status":"matched","seed":reference["seed"],"state":opening,
        "commands":commands,"pools":base.pools.map(|hash|prefixed(&hash)),"positions":base.positions.map(|hash|prefixed(&hash)),
        "owners":actors.map(|actor|prefixed(&script_hash(&node.owner(actor)))),
        "assets":legs[0].pool.key.assets.each_ref().map(|asset|prefixed(&script_hash(asset))),"permit":prefixed(points[0].as_slice())}));
    let first_order = migrate_order(base, serde_json::from_value(records[2]["command"].clone())?, &legs[1])?;
    let mut original = None;
    let mut rebuild_order = None;
    for (index, expected) in records.iter().enumerate() {
        let command: Operation = serde_json::from_value(expected["command"].clone())?;
        let label = format!("migration-campaign-step-{index:02}");
        if index == 1 {
            let quote = plan(node, [&legs[0], &legs[1]], first_order)?;
            let fee = owner.funding.last().context("missing campaign migration funding")?;
            let tx = build(node, owner.key, [&legs[0], &legs[1]], first_order, &quote, fee)?;
            let prepared = bundle::prepare(&node.run_dir.join("artifacts"), installed, node, &tx)?;
            let tip = current_tip(node)?;
            let origin = ChainSnapshot { genesis: node.network_domain, tip: tip.hash, height: tip.height, confirmed: true };
            ensure!(
                observe_freshness(&node.rpc, origin, &prepared.observed_inputs)? == QuoteFreshness::Current,
                "original migration quote already stale"
            );
            original = Some((prepared, origin, quote.predecessors));
        }
        let [source, target] = &mut legs;
        let effect = match command {
            Operation::Donate { amounts } => {
                source.donate(node, &mut owner, amounts, &label)?;
                json!({"amounts":amounts})
            }
            Operation::Pair { orders, donations } => pair(node, installed, target, &mut trader, orders, donations, &label)?,
            Operation::Migrate { .. } => {
                let order = migrate_order(base, command, target)?;
                let quote = plan(node, [source, target], order).with_context(|| label.clone())?;
                let tx = build(node, owner.key, [source, target], order, &quote, &owner.funding()?)?;
                if let Some((prior, command_hash)) = rebuild_order.take() {
                    ensure!(
                        quote.predecessors[0] == prior
                            && prefixed(&ckb_blake2b256(&order.encode().context("invalid rebuilt order")?)) == command_hash,
                        "migration rebuild changed source or command"
                    );
                }
                confirm(node, installed, [source, target], &tx, quote, &label)?;
                let mut effect = node.records.last().context("missing campaign settlement")?["position_migration"].clone();
                let carry: [u64; 2] = serde_json::from_value(effect["fractional_carry_in_source"].clone())?;
                effect["fractional_carry_in_source"] = json!(carry.map(|v| v.to_string()));
                effect
            }
            Operation::Collect { pool } => {
                collect(node, installed, legs.get_mut(pool).context("invalid fee collection pool")?, &mut owner, &label)?
            }
        };
        ensure!(effect == expected["effect"], "{label}: migration campaign posting differs: {effect}");
        let state = observed(node, &legs, actors)?;
        ensure!(state == expected["state"], "{label}: migration campaign state differs: {state}");
        node.records.push(json!({"case":"migration-campaign-posting","status":"matched","signed_case":label,
            "command":expected["command"],"effect":effect,"state":state}));
        if index == 1 {
            let (old, origin, predecessors) = original.take().context("missing original migration quote")?;
            let QuoteFreshness::TipChanged(tip) = observe_freshness(&node.rpc, origin, &old.observed_inputs)? else {
                anyhow::bail!("competing pair did not invalidate staged migration")
            };
            let old_hash = prefixed(old.transaction.hash().as_slice());
            let status = node.node.rpc("get_transaction", vec![json!(old_hash)])?;
            ensure!(
                (status.is_null() || status["tx_status"]["status"] == "unknown") && !node.live.contains_key(&predecessors[1][0]),
                "competed migration predecessor remains live or original was submitted"
            );
            let digest = prefixed(&ckb_blake2b256(&first_order.encode().context("invalid original order")?));
            rebuild_order = Some((predecessors[0].clone(), digest.clone()));
            node.records.push(json!({"case":"migration-campaign-stale","status":"matched","original_hash":old_hash,
                "source":[prefixed(predecessors[0][0].as_slice()),prefixed(predecessors[0][1].as_slice())],
                "destination":[prefixed(predecessors[1][0].as_slice()),prefixed(predecessors[1][1].as_slice())],
                "command_hash":digest,"earlier_height":origin.height,"later_height":tip.height,"original_signed":false,"original_submitted":false}));
        }
    }
    ensure!(
        legs[0].position.position.liquidity == 0
            && legs[0].position.balances.root == [0; 32]
            && legs.each_ref().iter().all(|leg| leg.position.account.owed == [0; 2]),
        "migration leaves a funded source or unpaid fees"
    );
    let closing = observed(node, &legs, actors)?;
    node.records.push(json!({"case":"migration-campaign-closing","status":"matched","state":closing}));
    Ok(())
}
