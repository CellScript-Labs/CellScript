//! Generated signed mixed range histories under both receipt architectures.

use super::*;
use concentrated_pool::PositionCell;
use concentrated_range_settlement::{prepare_range_swap, PositionFunding, RangeSwapPlan};
use concentrated_settlement::STEP_BYTES;
use concentrated_swaps::{Amount, Direction, Request};
use range_settlement::{range_candidate, range_witnesses, verify_replay, RangeCandidate};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command as Process, Stdio},
};

const CYCLES: u64 = 10_000_000;
const TX_BYTES: usize = 12_288;
const WITNESS_BYTES: usize = 8_192;

#[derive(Clone, Copy, Serialize)]
struct Opening {
    owner: usize,
    bounds: [u64; 2],
    liquidity: u64,
}

const OPENINGS: [Opening; 4] = [
    Opening { owner: 0, bounds: [3976, 4156], liquidity: 48_000 },
    Opening { owner: 1, bounds: [4036, 4216], liquidity: 45_000 },
    Opening { owner: 0, bounds: [4156, 4336], liquidity: 50_500 },
    Opening { owner: 1, bounds: [4216, 4396], liquidity: 52_000 },
];

#[derive(Clone, Copy, Serialize)]
struct Swap {
    position: usize,
    left: bool,
    exact_input: bool,
    amount: u64,
    cap: u64,
    limit: u64,
    withdraw: u64,
    deposit: u64,
}

impl Swap {
    fn request(self) -> Request {
        let amount = if self.exact_input {
            Amount::ExactInput { gross: self.amount, minimum_output: self.cap }
        } else {
            Amount::ExactOutput { output: self.amount, maximum_input: self.cap }
        };
        Request {
            direction: if self.left { Direction::AToB } else { Direction::BToA },
            amount,
            price_limit: price_at_tick(self.limit).unwrap(),
            fee_bps: 30,
            step_limit: concentrated_settlement::STEPS,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
enum Command {
    Swap(Swap),
    Donate { amounts: [u64; 2] },
    Collect { position: usize },
}

#[derive(Serialize)]
struct Plan {
    seed: u64,
    openings: [Opening; 4],
    commands: Vec<Command>,
}

fn plan(seed: u64) -> Plan {
    let mut word = seed;
    let mut draw = |bound| {
        word = word.wrapping_add(0x9e3779b97f4a7c15);
        let bits = (word ^ (word >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        let bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
        (bits ^ (bits >> 31)) % bound
    };
    let mut commands = Vec::new();
    for round in 0..6 {
        let first = draw(4) as usize;
        let lower = 3998 + draw(24);
        let upper = 4270 + draw(32);
        for (index, (left, exact_input)) in [(false, true), (true, false), (true, true), (false, false)].into_iter().enumerate() {
            let position = (first + round + index) % OPENINGS.len();
            let (amount, cap) = if exact_input { (12_000 + draw(2_000), 1) } else { (1_380 + draw(210), 4_000) };
            let withdraw = if (round + index) % 2 == 0 { 75 + draw(200) } else { 0 };
            let deposit = 150 + draw(200);
            let limit = if left { lower } else { upper };
            commands.push(Command::Swap(Swap { position, left, exact_input, amount, cap, limit, withdraw, deposit }));
            if index == 0 {
                commands.push(Command::Donate { amounts: [100 + draw(500), 150 + draw(500)] });
            }
        }
    }
    for position in 0..OPENINGS.len() {
        commands.push(Command::Collect { position });
    }
    Plan { seed, openings: OPENINGS, commands }
}

fn independent(plan: &Plan) -> anyhow::Result<Value> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/finance_concentrated_campaign.mjs");
    let mut model = Process::new("node").arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    model.stdin.take().unwrap().write_all(&serde_json::to_vec(plan)?)?;
    let result = model.wait_with_output()?;
    anyhow::ensure!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    Ok(serde_json::from_slice(&result.stdout)?)
}

fn strings(values: [u128; 2]) -> [String; 2] {
    values.map(|value| value.to_string())
}

fn pair(values: &Value) -> [u128; 2] {
    [0, 1].map(|index| values[index].as_str().unwrap().parse().unwrap())
}

fn observe(fixture: &PoolFixture<'_>, positions: &[Position; 4]) -> Value {
    let pool_hash = hash(&fixture.script);
    let (output, data) = &fixture.ledger.live[&fixture.cells[0]];
    assert_eq!(output.type_().to_opt(), Some(fixture.script.clone()));
    assert_eq!(output.lock(), fixture.programs.lock.script(&pool_hash));
    let layout = cellscript::fixed_cell_builder::fixed_cell_contracts(&fixture.programs.pool.metadata).unwrap();
    let fields = layout["PoolState"].decode_fields(data).unwrap();
    let wide = |name: &str| u128::from_le_bytes(fields[name].try_into().unwrap());
    let word = |name: &str| u64::from_le_bytes(fields[name].try_into().unwrap());
    let principal = ["principal_a", "principal_b"].map(wide);
    let inventory = ["position_fees_a", "position_fees_b"].map(wide);
    let growth = ["fee_growth_a", "fee_growth_b"].map(wide);
    for name in [
        "protocol_fees_a",
        "protocol_fees_b",
        "extension_fees_a",
        "extension_fees_b",
        "claim_backing_a",
        "claim_backing_b",
        "idle_surplus_a",
        "idle_surplus_b",
    ] {
        assert_eq!(wide(name), 0, "unexpected value attributed to {name}");
    }
    assert_eq!(fields["tick_root"], fixture.balances.root);
    let reserves = [0, 1].map(|asset| {
        let point = &fixture.cells[asset + 1];
        let measured = amount(&fixture.ledger, point);
        assert_eq!(measured, principal[asset] + inventory[asset]);
        let expected = reserve_cell(&fixture.programs.reserve, &fixture.key.assets[asset], pool_hash, hash(&output.lock()), measured);
        assert_eq!(fixture.ledger.live[point], expected);
        measured
    });
    let wallets = [ALICE, BOB].map(|owner| {
        let lock = owner_lock(owner);
        fixture.key.assets.each_ref().map(|asset| {
            fixture
                .ledger
                .live
                .values()
                .filter(|(output, data)| output.lock() == lock && output.type_().to_opt().as_ref() == Some(asset) && data.len() == 16)
                .map(|(_, data)| u128::from_le_bytes(data.as_ref().try_into().unwrap()))
                .sum::<u128>()
        })
    });
    assert_eq!([0, 1].map(|side| reserves[side] + wallets[0][side] + wallets[1][side]), [100_000; 2]);
    let tick = word("tick_index");
    let positions = positions.each_ref().map(|position| {
        let (output, data) = &fixture.ledger.live[&position.point];
        let cell = PositionCell::read(&fixture.programs.position.metadata, output, data, &position.script, pool_hash).unwrap();
        let (opening, account) = cell.fee_state().unwrap();
        assert_eq!(position.opening.boundaries, opening.boundaries);
        assert_eq!(position.opening.liquidity, opening.liquidity);
        assert_eq!(position.account, account);
        assert_eq!(output.lock(), owner_lock(fixture.wallets[position.wallet].owner));
        let [lower, upper] = opening.boundaries;
        let range = TickRange::new(lower, upper, fixture.key.spacing).unwrap();
        let inside =
            range.inside_growth(tick, growth, fixture.ticks[&lower].growth_outside, fixture.ticks[&upper].growth_outside).unwrap();
        let claimable = account.accrue(opening.liquidity, inside, growth).unwrap().owed;
        json!({
            "liquidity":opening.liquidity.to_string(),"checkpoint":strings(account.checkpoint),"owed":strings(account.owed),
            "fraction":account.fraction.map(|number| number.to_string()),"claimable":strings(claimable),
        })
    });
    let ticks = fixture
        .ticks
        .iter()
        .map(|(index, leaf)| {
            json!({
                "tick":index,"gross":leaf.gross.to_string(),"net":leaf.net.to_string(),"outside":strings(leaf.growth_outside),
            })
        })
        .collect::<Vec<_>>();
    json!({"price":wide("sqrt_price").to_string(),"liquidity":wide("active_liquidity").to_string(),
        "tick":tick,"revision":word("revision"),"principal":strings(principal),"inventory":strings(inventory),"growth":strings(growth),
        "wallets":wallets.map(strings),"positions":positions,"ticks":ticks})
}

fn execute_swap(
    fixture: &mut PoolFixture<'_>,
    position: &mut Position,
    command: Swap,
    effect: &Value,
    label: &str,
) -> anyhow::Result<()> {
    let funding = fixture.wallets[position.wallet].assets.clone();
    let opening_wallet = funding.each_ref().map(|point| amount(&fixture.ledger, point));
    let plan = RangeSwapPlan {
        position: PositionFunding { opening: position.opening, account: position.account },
        owner: position.opening.owner,
        opening_wallet,
        withdraw: command.withdraw,
        swap: command.request(),
        deposit: command.deposit,
    };
    let execution = prepare_range_swap(hash(&fixture.script), fixture.key.spacing, fixture.balances, fixture.index(), plan)
        .ok_or_else(|| anyhow::anyhow!("{label}: SDK cannot quote generated mixed swap"))?;
    let fill = [u128::from(execution.swap_amounts[0]), u128::from(execution.swap_amounts[1])];
    assert_eq!(json!(strings(fill)), json!([effect["gross"], effect["receive"]]), "{label}: swap amounts");
    assert_eq!(execution.withdrawal.as_ref().map_or([0; 2], |step| step.principal), pair(&effect["withdrawal"]), "{label}");
    assert_eq!(execution.deposit.principal, pair(&effect["deposit"]), "{label}");
    let mut root = execution.withdrawal.as_ref().map_or(fixture.balances.root, |step| step.balances.root);
    let crossings = execution
        .swap_tape
        .chunks_exact(STEP_BYTES)
        .filter_map(|step| {
            let next = step[STEP_BYTES - 32..].try_into().unwrap();
            (std::mem::replace(&mut root, next) != next).then(|| u64::from_le_bytes(step[..8].try_into().unwrap()))
        })
        .collect::<Vec<_>>();
    assert_eq!(json!(crossings), effect["crossings"], "{label}: order of authenticated tick crossings");
    let RangeCandidate { inputs, outputs, wallet_output } = range_candidate(fixture, position, funding, plan, &execution);
    let proof = execution.tape(plan);
    let witnesses = range_witnesses(fixture.programs, &proof, inputs.len(), outputs.len());
    let change = outputs.len() - 1;
    let tx = fixture.ledger.build(&inputs, outputs, change, witnesses);
    let bytes = tx.data().as_slice().len();
    let witness_bytes = tx.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
    anyhow::ensure!(
        bytes <= TX_BYTES && witness_bytes <= WITNESS_BYTES,
        "{label}: {bytes} transaction bytes, {witness_bytes} witness bytes"
    );
    let points = fixture.ledger.try_commit(&tx, label, CYCLES).map_err(|error| anyhow::anyhow!("{label}: {error:?}"))?;
    fixture.wallets[position.wallet].assets = positions_at(&points, wallet_output);
    position.point = points[3].clone();
    position.opening = execution.deposit.position.opening;
    position.account = execution.deposit.position.account;
    fixture.cells = positions_at(&points, 0);
    fixture.balances = execution.deposit.balances;
    fixture.ticks = execution.index.initialized().collect();
    Ok(())
}

fn run(programs: &Programs, plan: &Plan, oracle: &Value, directory: &Path) -> anyhow::Result<Vec<Value>> {
    let mut fixture = PoolFixture::create(programs);
    let mut positions =
        plan.openings.map(|opening| fixture.mint(opening.owner, opening.bounds, opening.liquidity, "campaign-mint-range"));
    let opening = observe(&fixture, &positions);
    assert_eq!(opening, oracle["opening"]);
    let mut trace = Vec::new();
    let postings = oracle["postings"].as_array().expect("model postings");
    assert_eq!(postings.len(), plan.commands.len());
    for (index, (command, expected)) in plan.commands.iter().zip(postings).enumerate() {
        let label = format!("range-campaign-{index:02}");
        match *command {
            Command::Swap(swap) => execute_swap(&mut fixture, &mut positions[swap.position], swap, &expected["effect"], &label)?,
            Command::Donate { amounts } => fixture.donate(amounts, &label),
            Command::Collect { position } => {
                let paid = pair(&expected["effect"]["paid"]);
                assert_ne!(paid, [0; 2]);
                fixture.settle(&mut positions[position], paid, &label, None);
            }
        }
        let accounts = observe(&fixture, &positions);
        assert_eq!(accounts, expected["accounts"], "{label}: signed balances diverged from the BigInt model");
        let record = fixture.ledger.records.last().unwrap();
        trace.push(json!({
            "command":command,"effect":expected["effect"],"accounts":accounts,
            "transaction_hash":record["transaction_hash"],"signed_bytes_hash":record["serialized_transaction_hash"],
            "cycles":record["transaction_cycles"],
            "transaction_bytes":record["transaction_bytes"],"witness_bytes":record["witness_bytes"],
        }));
    }
    verify_replay(&fixture, &fixture.cells[0], fixture.balances, &fixture.index());
    fixture.ledger.archive(directory, &programs.all());
    fs::write(
        directory.join("campaign.json"),
        serde_json::to_vec_pretty(&json!({
            "schema":"cellscript-concentrated-campaign-v1","plan":plan,"opening":opening,"postings":trace,
            "cycle_ceiling":CYCLES,"transaction_byte_ceiling":TX_BYTES,"witness_byte_ceiling":WITNESS_BYTES,
        }))?,
    )?;
    Ok(trace)
}

#[test]
fn generated_mixed_range_campaign_agrees_under_split_and_unified_receipts() -> anyhow::Result<()> {
    let plans = [plan(0x2027), plan(0x434b42)];
    let models = plans.each_ref().map(independent);
    let models = [
        models[0].as_ref().map_err(|error| anyhow::anyhow!("{error:#}"))?,
        models[1].as_ref().map_err(|error| anyhow::anyhow!("{error:#}"))?,
    ];
    let split = Programs::compile();
    let unified = Programs::compile_with_receipts(true, |_| {});
    for (plan, model) in plans.iter().zip(models) {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("target/finance-concentrated-campaign/{:016x}", plan.seed));
        let a = run(&split, plan, model, &root.join("split"))?;
        let b = run(&unified, plan, model, &root.join("unified"))?;
        for (split, unified) in a.iter().zip(&b) {
            assert_eq!(split["accounts"], unified["accounts"]);
            assert_eq!(split["effect"], unified["effect"]);
        }
    }
    Ok(())
}
