#[path = "../examples/finance_client/concentrated_positions.rs"]
mod positions;

use positions::{growth_after_crossing, quote_donation, quote_principal, FeeAccount, FundingChange, TickRange, MAX_AMOUNT, Q64};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

#[derive(Deserialize)]
struct Estimate {
    owed: [String; 2],
    fraction: [String; 2],
}

struct Accrual {
    liquidity: u64,
    account: FeeAccount,
    inside: [u128; 2],
    global: [u128; 2],
}

impl Accrual {
    fn json(&self) -> Value {
        json!({
            "liquidity": self.liquidity.to_string(),
            "checkpoint": self.account.checkpoint.map(|x| x.to_string()),
            "inside": self.inside.map(|x| x.to_string()),
            "global": self.global.map(|x| x.to_string()),
            "owed": self.account.owed.map(|x| x.to_string()),
            "fraction": self.account.fraction.map(|x| x.to_string()),
        })
    }
}

#[test]
fn position_accrual_agrees_with_full_bigint_products() {
    let mut inputs = vec![
        Accrual { liquidity: MAX_AMOUNT, account: FeeAccount::default(), inside: [u128::MAX; 2], global: [u128::MAX; 2] },
        Accrual {
            liquidity: MAX_AMOUNT,
            account: FeeAccount { owed: [u128::MAX; 2], ..FeeAccount::default() },
            inside: [Q64; 2],
            global: [Q64; 2],
        },
        Accrual { liquidity: 1, account: FeeAccount { checkpoint: [1, 0], ..FeeAccount::default() }, inside: [0; 2], global: [1, 0] },
        Accrual {
            liquidity: 0,
            account: FeeAccount { checkpoint: [2 * Q64; 2], owed: [2, 3], fraction: [1, u64::MAX] },
            inside: [0, 1],
            global: [2 * Q64; 2],
        },
        Accrual {
            liquidity: 21,
            account: FeeAccount { checkpoint: [Q64.wrapping_neg(); 2], ..FeeAccount::default() },
            inside: [Q64; 2],
            global: [3 * Q64; 2],
        },
    ];
    let mut state = 167_u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        state
    };
    for _ in 0..1024 {
        let liquidity = next() % (MAX_AMOUNT + 1);
        let checkpoint = [u128::from(next()), u128::from(next())];
        let inside = checkpoint.map(|start| start + ((u128::from(next()) << 60) | u128::from(next())));
        let account = FeeAccount { checkpoint, owed: [u128::from(next()), u128::from(next())], fraction: [next(), next()] };
        inputs.push(Accrual { liquidity, account, inside, global: inside });
    }
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/finance_position_fee_model.mjs");
    let mut node = Command::new("node").arg(model).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let request = serde_json::to_vec(&inputs.iter().map(Accrual::json).collect::<Vec<_>>()).unwrap();
    node.stdin.take().unwrap().write_all(&request).unwrap();
    let output = node.wait_with_output().unwrap();
    assert!(output.status.success());
    let estimates: Vec<Option<Estimate>> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(estimates.len(), inputs.len());
    for (index, (input, estimate)) in inputs.into_iter().zip(estimates).enumerate() {
        let expected = estimate.map(|estimate| FeeAccount {
            checkpoint: if input.liquidity == 0 { input.account.checkpoint } else { input.inside },
            owed: estimate.owed.map(|value| value.parse().unwrap()),
            fraction: estimate.fraction.map(|value| value.parse().unwrap()),
        });
        assert_eq!(input.account.accrue(input.liquidity, input.inside, input.global), expected, "vector {index}");
    }
}

#[test]
fn donation_quotes_distinguish_overlapping_and_disjoint_ranges() {
    let overlap_a = TickRange::new(3976, 4216, 60).unwrap();
    let overlap_b = TickRange::new(4036, 4276, 60).unwrap();
    let disjoint = TickRange::new(4276, 4396, 60).unwrap();
    assert!(TickRange::new(3975, 4216, 60).is_none());
    assert!(TickRange::new(4036, 4036, 60).is_none());
    assert!(TickRange::new(0, 8193, 1).is_none());
    assert!(TickRange::new(3976, 4216, 0).is_none());
    assert!(overlap_a.contains(3976));
    assert!(!overlap_a.contains(4216));
    let idle = quote_donation([0; 2], 0, [14, 10]).unwrap();
    assert_eq!((idle.growth, idle.position_inventory, idle.idle_surplus), ([0; 2], [0; 2], [14, 10]));
    let first = quote_donation(idle.growth, 7000, [61, 31]).unwrap();
    assert_eq!(first.position_inventory, [61, 31]);
    let fixtures = [(overlap_a, 3000, [26, 13]), (overlap_b, 3000, [26, 13]), (disjoint, 2000, [0, 0]), (overlap_a, 1000, [8, 4])];
    for (range, liquidity, payout) in fixtures {
        let inside = range.inside_growth(4096, first.growth, [0; 2], [0; 2]).unwrap();
        let account = FeeAccount::default().accrue(liquidity, inside, first.growth).unwrap();
        let (quoted, after_collection) = account.quote_collection();
        assert_eq!(quoted, payout);
        assert_eq!(after_collection.accrue(liquidity, inside, first.growth).unwrap().quote_collection(), ([0; 2], after_collection));
    }

    let boundary = growth_after_crossing(first.growth, [0; 2]).unwrap();
    let second = quote_donation(first.growth, 2000, [10, 20]).unwrap();
    let left_before = overlap_b.inside_growth(4096, first.growth, [0; 2], [0; 2]).unwrap();
    let left_after = overlap_b.inside_growth(4276, second.growth, [0; 2], boundary).unwrap();
    assert_eq!(left_before, left_after);
    let right_inside = disjoint.inside_growth(4276, second.growth, boundary, [0; 2]).unwrap();
    assert_eq!(FeeAccount::default().accrue(2000, right_inside, second.growth).unwrap().owed, [9, 19]);
    assert!(overlap_b.inside_growth(9000, [0; 2], [0; 2], [0; 2]).is_none());
    assert!(growth_after_crossing([7, 4], [0, 5]).is_none());
    assert!(quote_donation([u128::MAX, 0], 1, [1, 0]).is_none());
}

#[test]
fn position_funding_rounds_deposits_up_and_returns_down() {
    let prices = [4_243_738_238, 4_346_814_773];
    let current = 1 << 32;
    assert_eq!(quote_principal(prices, current, 3000, FundingChange::Add), Some([36, 36]));
    assert_eq!(quote_principal(prices, current, 3000, FundingChange::Remove), Some([35, 35]));
    assert_eq!(quote_principal(prices, prices[0] - 1, 3000, FundingChange::Add), Some([72, 0]));
    assert_eq!(quote_principal(prices, prices[1] + 1, 3000, FundingChange::Add), Some([0, 72]));
    assert_eq!(quote_principal(prices, current, 0, FundingChange::Add), Some([0; 2]));
    assert_eq!(quote_principal([prices[1], prices[0]], current, 3000, FundingChange::Add), None);
}
