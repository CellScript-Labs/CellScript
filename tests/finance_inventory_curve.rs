#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/inventory_curve.rs"]
mod inventory_curve;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/swap_fees.rs"]
#[allow(dead_code)]
mod swap_fees;

use concentrated_swaps::{Amount, Direction};
use inventory_curve::{Curve, CurveError, CurveSnapshot, FeeTerms};
use swap_fees::{ExtensionAdjustment, FeeError, FeeMode, Schedule};

const FEE: FeeTerms = FeeTerms {
    schedule: Schedule { mode: FeeMode::Fixed { bps: 30 }, protocol_share_bps: 2500 },
    proposed_bps: None,
    extension: ExtensionAdjustment::None,
};

#[test]
fn closed_form_quotes_match_exhaustive_unit_pricing() {
    let mut checked = 0;
    let free = FeeTerms { schedule: Schedule { mode: FeeMode::Fixed { bps: 0 }, protocol_share_bps: 0 }, ..FEE };
    for quantity in [1u64, 5, 31] {
        for first in [1u64, 2, 5] {
            for slope in [0u64, 1, 5] {
                let curve = Curve::new(quantity, first, slope).unwrap();
                let sequence = (0..quantity).map(|unit| u128::from(first + slope * unit)).collect::<Vec<_>>();
                let cost = |from: u64, to: u64| sequence[from as usize..to as usize].iter().sum::<u128>();
                for sold in 0..=quantity {
                    let state = curve.snapshot(sold).unwrap();
                    assert_eq!(state.reserve_a, cost(0, sold));
                    for budget in [1u64, 17, 61, 200] {
                        let affordable =
                            (0..=(quantity - sold)).filter(|&units| cost(sold, sold + units) <= u128::from(budget)).max().unwrap();
                        let buy = curve.quote(state, Direction::AToB, Amount::ExactInput { gross: budget, minimum_output: 0 }, free);
                        if affordable == 0 {
                            assert_eq!(buy, Err(CurveError::NoFill));
                        } else {
                            let buy = buy.unwrap();
                            assert_eq!(buy.output, u128::from(affordable));
                            assert_eq!(buy.fees.gross_debit, cost(sold, sold + affordable));
                            assert_eq!(buy.next.reserve_a, cost(0, sold + affordable));
                        }
                        let returned = budget.min(sold);
                        let sell = curve.quote(state, Direction::BToA, Amount::ExactInput { gross: budget, minimum_output: 0 }, free);
                        if returned == 0 {
                            assert_eq!(sell, Err(CurveError::NoFill));
                        } else {
                            let sell = sell.unwrap();
                            assert_eq!(sell.output, cost(sold - returned, sold));
                            assert_eq!(sell.fees.gross_debit, u128::from(returned));
                            assert_eq!(sell.next.reserve_a, cost(0, sold - returned));
                        }
                        checked += 2;
                    }
                    for bought in 1..=quantity - sold {
                        let price = cost(sold, sold + bought);
                        let wanted = Amount::ExactOutput { output: bought, maximum_input: price as u64 };
                        let buy = curve.quote(state, Direction::AToB, wanted, free).unwrap();
                        assert_eq!(buy.fees.net_input, price);
                        assert_eq!(buy.output, u128::from(bought));
                        checked += 1;
                    }
                    for returned in 1..=sold {
                        let payout = cost(sold - returned, sold) as u64;
                        let wanted = Amount::ExactOutput { output: payout, maximum_input: quantity };
                        let sell = curve.quote(state, Direction::BToA, wanted, free).unwrap();
                        assert_eq!(sell.fees.net_input, u128::from(returned));
                        assert_eq!(sell.output, u128::from(payout));
                        checked += 1;
                    }
                }
            }
        }
    }
    assert_eq!(checked, 12_096);
}

#[test]
fn exact_input_refunds_follow_integer_prices_and_extension_cost() {
    let curve = Curve::new(100, 2, 1).unwrap();
    let before = curve.snapshot(10).unwrap();
    let buy = curve.quote(before, Direction::AToB, Amount::ExactInput { gross: 28, minimum_output: 2 }, FEE).unwrap();
    assert_eq!(buy.next, CurveSnapshot { units_sold: 12, reserve_a: 90, inventory_b: 88 });
    assert_eq!(buy.output, 2);
    assert_eq!((buy.fees.net_input, buy.fees.gross_debit, buy.fees.unused_input), (25, 26, 2));
    let terms = FeeTerms { extension: ExtensionAdjustment::Charge(8), ..FEE };
    let buy = curve.quote(before, Direction::AToB, Amount::ExactOutput { output: 3, maximum_input: 49 }, terms).unwrap();
    assert_eq!(buy.next.reserve_a, 104);
    assert_eq!((buy.fees.net_input, buy.fees.gross_debit, buy.fees.unused_input), (39, 48, 1));

    let sale = curve.quote(buy.next, Direction::BToA, Amount::ExactOutput { output: 39, maximum_input: 4 }, FEE).unwrap();
    assert_eq!(sale.next, before);
    assert_eq!((sale.output, sale.fees.net_input), (39, 3));
    let subunit = Amount::ExactOutput { output: 38, maximum_input: 4 };
    assert_eq!(curve.quote(buy.next, Direction::BToA, subunit, FEE), Err(CurveError::UnreachableIncrement { next_output: 39 }));
    let capped = Amount::ExactOutput { output: 39, maximum_input: 3 };
    assert_eq!(
        curve.quote(buy.next, Direction::BToA, capped, FEE),
        Err(CurveError::Fees(FeeError::GrossCap { maximum: 3, required: 4 }))
    );
}

#[test]
fn supplied_reserve_and_inventory_must_match_the_curves_discrete_book() {
    let curve = Curve::new(100, 2, 1).unwrap();
    let before = curve.snapshot(95).unwrap();
    let wanted = Amount::ExactOutput { output: 6, maximum_input: 700 };
    assert_eq!(curve.quote(before, Direction::AToB, wanted, FEE), Err(CurveError::Inventory));
    let wrong = CurveSnapshot { reserve_a: before.reserve_a + 1, ..before };
    assert_eq!(curve.quote(wrong, Direction::AToB, wanted, FEE), Err(CurveError::SnapshotMismatch));
    assert_eq!(Curve::new(1_000_000_000_000, 2, 0), Err(CurveError::Domain));
}
