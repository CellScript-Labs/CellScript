#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
mod concentrated_swaps;

use concentrated_swaps::{price_at_tick, quote_step, quote_swap, Amount, Direction, Request, Snapshot, Step, Stop, Tick};
use serde::Deserialize;
use serde_json::Value;
use std::{path::Path, process::Command};

const CENTER_PRICE: u128 = 1 << 32;

#[derive(Deserialize)]
struct Vector {
    entry: String,
    id: String,
    args: Vec<Value>,
    exit: i64,
}

fn number(value: &Value) -> u128 {
    value.as_u64().map(u128::from).unwrap_or_else(|| value.as_str().unwrap().parse().unwrap())
}

#[test]
fn sdk_steps_match_the_vectors_executed_by_the_compiler_vm_suite() {
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/finance_concentrated_math_model.mjs");
    let result = Command::new("node").arg(model).output().unwrap();
    assert!(result.status.success());
    let vectors: Vec<Vector> = serde_json::from_slice(&result.stdout).unwrap();
    let mut counts = [0, 0];
    for vector in vectors {
        let args = &vector.args;
        match (vector.entry.as_str(), vector.exit) {
            ("tick_price", 0) => {
                assert_eq!(price_at_tick(number(&args[0]) as u64), Some(number(&args[1])), "{}", vector.id);
                counts[0] += 1;
            }
            ("step", 0) => {
                let direction = if args[5].as_bool().unwrap() { Direction::AToB } else { Direction::BToA };
                let fee = u64::try_from(number(&args[10])).unwrap();
                let expected = Step {
                    price: number(&args[7]),
                    gross_input: u64::try_from(number(&args[8])).unwrap() + fee,
                    output: u64::try_from(number(&args[9])).unwrap(),
                    fee,
                };
                let actual = quote_step(
                    number(&args[0]),
                    number(&args[1]),
                    u64::try_from(number(&args[2])).unwrap(),
                    u64::try_from(number(&args[3])).unwrap(),
                    u64::try_from(number(&args[4])).unwrap(),
                    direction,
                    args[6].as_bool().unwrap(),
                );
                assert_eq!(actual, Some(expected), "{}", vector.id);
                counts[1] += 1;
            }
            _ => {}
        }
    }
    assert_eq!(counts, [8193, 104]);
}

fn snapshot() -> Snapshot {
    Snapshot { price: CENTER_PRICE, liquidity: 300_000, principal: [1_000_000; 2], fee_inventory: [0; 2], growth: [0; 2] }
}

fn boundaries() -> [Tick; 4] {
    [3916, 4036, 4156, 4276].map(|index| Tick { index, net: if index < 4096 { 100_000 } else { -100_000 }, growth_outside: [0; 2] })
}

#[test]
fn cross_page_quote_updates_reserves_fees_and_ticks_in_each_direction() {
    for (direction, crossed, price_limit) in
        [(Direction::AToB, [4036, 3916], 4_193_120_226), (Direction::BToA, [4156, 4276], 4_399_288_138)]
    {
        for amount in
            [Amount::ExactInput { gross: 5000, minimum_output: 4752 }, Amount::ExactOutput { output: 4752, maximum_input: 4864 }]
        {
            let request = Request { direction, amount, price_limit, fee_bps: 30, step_limit: 4 };
            let estimate = quote_swap(snapshot(), &boundaries(), request).unwrap();
            assert_eq!(estimate.crossings.iter().map(|tick| tick.index).collect::<Vec<_>>(), crossed);
            assert_ne!(crossed[0] / 64, crossed[1] / 64);
            assert_eq!((estimate.gross_input, estimate.output), (4864, 4752));
            assert!(estimate.meets_amount(amount));
            assert_eq!(estimate.state.liquidity, 100_000);
            assert_eq!(estimate.state.price, price_limit);
            assert_eq!(
                estimate.steps.iter().map(|step| (step.gross_input, step.output, step.fee)).collect::<Vec<_>>(),
                [(1812, 1794, 6), (2437, 2371, 8), (615, 587, 2)]
            );
            let input = usize::from(direction == Direction::BToA);
            assert_eq!(estimate.state.principal[input], 1_004_848);
            assert_eq!(estimate.state.principal[1 - input], 995_248);
            assert_eq!(estimate.state.fee_inventory[input], 16);
            assert_eq!(estimate.state.fee_inventory[1 - input], 0);
            assert!(estimate.crossings[1].growth_outside[input] > estimate.crossings[0].growth_outside[input]);
        }
    }
}

#[test]
fn cross_tick_quote_keeps_partial_output_and_limits_explicit() {
    let amount = Amount::ExactOutput { output: 4753, maximum_input: 5000 };
    let request = Request { direction: Direction::BToA, amount, price_limit: 4_399_288_138, fee_bps: 30, step_limit: 3 };
    let partial = quote_swap(snapshot(), &boundaries(), request).unwrap();
    assert_eq!(partial.stop, Stop::PriceLimit);
    assert_eq!(partial.output, 4752);
    assert!(!partial.meets_amount(amount));

    let capped = quote_swap(snapshot(), &boundaries(), Request { step_limit: 1, ..request }).unwrap();
    assert_eq!(capped.stop, Stop::StepLimit);
    assert_eq!(capped.steps.len(), 1);
    assert_eq!(capped.crossings.len(), 1);
    assert!(!capped.meets_amount(amount));

    let amount = Amount::ExactOutput { output: 4200, maximum_input: 5000 };
    let estimate = quote_swap(snapshot(), &boundaries(), Request { amount, ..request }).unwrap();
    assert_eq!(estimate.stop, Stop::AmountReached);
    assert_eq!(estimate.output, 4200);
    assert!(estimate.state.price < request.price_limit);
    assert!(estimate.meets_amount(amount));
    assert!(!estimate.meets_amount(Amount::ExactOutput { output: 4200, maximum_input: estimate.gross_input - 1 }));

    let amount = Amount::ExactInput { gross: 10_001, minimum_output: 0 };
    let dust = quote_swap(snapshot(), &boundaries(), Request { amount, fee_bps: 9999, step_limit: 1, ..request }).unwrap();
    assert_eq!(dust.stop, Stop::CannotMovePrice);
    assert_eq!(dust.gross_input, 10_000);

    let mut reversed = boundaries();
    reversed.swap(0, 1);
    assert!(quote_swap(snapshot(), &reversed, request).is_none());
}

#[test]
fn leftward_quote_at_exact_boundary_only_commits_a_crossing_if_price_moves() {
    let tick = Tick { index: 4156, net: -100_000, growth_outside: [0; 2] };
    let initial = Snapshot { price: price_at_tick(tick.index).unwrap(), liquidity: 200_000, ..snapshot() };
    let amount = Amount::ExactInput { gross: 1, minimum_output: 0 };
    let request = Request { direction: Direction::AToB, amount, price_limit: CENTER_PRICE, fee_bps: 30, step_limit: 1 };
    let tiny = quote_swap(initial, &[tick], request).unwrap();
    assert_eq!(tiny.stop, Stop::CannotMovePrice);
    assert_eq!(tiny.state, initial);
    assert!(tiny.crossings.is_empty());

    let amount = Amount::ExactInput { gross: 5000, minimum_output: 0 };
    let request = Request { amount, ..request };
    let estimate = quote_swap(initial, &[tick], request).unwrap();
    assert_eq!(estimate.stop, Stop::PriceLimit);
    assert_eq!(estimate.state.price, CENTER_PRICE);
    assert_eq!(estimate.state.liquidity, 300_000);
    assert_eq!(estimate.crossings, [tick]);

    let gap = Tick { net: 200_000, ..tick };
    let estimate = quote_swap(initial, &[gap], request).unwrap();
    assert_eq!(estimate.stop, Stop::NoActiveLiquidity);
    assert_eq!(estimate.state, initial);
    assert!(estimate.crossings.is_empty());
}
