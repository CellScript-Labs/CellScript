#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/swap_fees.rs"]
mod swap_fees;

use serde_json::json;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
use swap_fees::{
    constant_product_extension_settlement, split_constant_product_fee, Bucket, ExtensionAdjustment, FeeError, FeeMode, Liabilities,
    Schedule,
};

fn fixed(bps: u16, protocol_share_bps: u16) -> Schedule {
    Schedule { mode: FeeMode::Fixed { bps }, protocol_share_bps }
}

#[test]
fn treasury_share_rounds_the_whole_fee_before_allocation() {
    let rounded = split_constant_product_fee(3000, 75, 2500).unwrap();
    assert_eq!(
        (rounded.priced_input_numerator, rounded.whole_fee, rounded.protocol_credit, rounded.reserve_credit),
        (29_775_000, 22, 5, 2995)
    );
    let dust = split_constant_product_fee(8, 75, 2500).unwrap();
    assert_eq!((dust.priced_input_numerator, dust.whole_fee, dust.protocol_credit, dust.reserve_credit), (79_400, 0, 0, 8));
    assert_eq!(split_constant_product_fee(100, 10_000, 2500), Err(FeeError::FeeConsumesInput));
    assert_eq!(split_constant_product_fee(100, 75, 10_001), Err(FeeError::Rate));
}

#[test]
fn constant_product_extension_witness_enforces_the_upfront_cap() {
    for (adjustment, tag, amount, debit, rebate) in [
        (ExtensionAdjustment::None, 0u64, 0u64, 100, 0),
        (ExtensionAdjustment::Charge(9), 1, 9, 109, 0),
        (ExtensionAdjustment::Rebate(9), 2, 9, 100, 9),
    ] {
        let settlement = constant_product_extension_settlement(100, 109, adjustment).unwrap();
        assert_eq!((settlement.upfront_debit, settlement.rebate), (debit, rebate));
        let encoded = [b"CSEXT1\0\0".as_slice(), &tag.to_le_bytes(), &amount.to_le_bytes(), &109u64.to_le_bytes()].concat();
        assert_eq!(settlement.witness.as_slice(), encoded);
    }
    assert_eq!(
        constant_product_extension_settlement(100, 108, ExtensionAdjustment::Charge(9)),
        Err(FeeError::GrossCap { maximum: 108, required: 109 })
    );
    assert_eq!(
        constant_product_extension_settlement(100, 99, ExtensionAdjustment::Rebate(9)),
        Err(FeeError::GrossCap { maximum: 99, required: 100 })
    );
    for noncanonical in [ExtensionAdjustment::Charge(0), ExtensionAdjustment::Rebate(0)] {
        assert_eq!(constant_product_extension_settlement(100, 109, noncanonical), Err(FeeError::Amount));
    }
}

#[test]
fn split_matches_independent_bigint_search_in_both_amount_modes() {
    let caps = [1, 2, 91, 10_001, 999_999_999_999, 1_000_000_000_000];
    let rates = [0, 1, 30, 1000, 9999, 10_000];
    let shares = [0, 1, 2500, 9999, 10_000];
    let mut vectors = Vec::new();
    for cap in caps {
        for rate in rates {
            for share in shares {
                for charge in [0, 1, 27] {
                    for net in [None, Some(1), Some(100), Some(12_000_000)] {
                        vectors.push((cap, net, rate, share, charge));
                    }
                }
            }
        }
    }
    let request = vectors
        .iter()
        .map(|&(cap, net, rate, share, charge)| {
            json!([cap.to_string(), net.map(|amount: u128| amount.to_string()), rate, share, charge.to_string()])
        })
        .collect::<Vec<_>>();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/finance_fee_split_model.mjs");
    let mut node = Command::new("node").arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(&serde_json::to_vec(&request).unwrap()).unwrap();
    let output = node.wait_with_output().unwrap();
    assert!(output.status.success());
    let estimates: Vec<Option<[String; 5]>> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(estimates.len(), vectors.len());
    for ((cap, net, rate, share, charge), expected) in vectors.into_iter().zip(estimates) {
        let mode = fixed(rate, share);
        let extension = ExtensionAdjustment::Charge(charge);
        let result = if let Some(net) = net {
            mode.for_required_net(net, cap, None, extension)
        } else {
            mode.for_gross_budget(cap, None, extension)
        };
        if let Some(expected) = expected {
            let actual = result.unwrap();
            assert_eq!(
                [actual.gross_debit, actual.net_input, actual.lp, actual.protocol, actual.unused_input],
                expected.map(|part| part.parse::<u128>().unwrap())
            );
            assert_eq!(actual.net_input + actual.lp + actual.protocol + charge, actual.gross_debit);
        } else {
            assert!(result.is_err(), "invalid fee vector {cap}/{net:?}/{rate}/{share}/{charge}");
        }
    }
}

#[test]
fn fee_splits_keep_protocol_lp_and_extension_balances_distinct() {
    let mode = fixed(30, 2500);
    let charge = mode.for_gross_budget(10_000, None, ExtensionAdjustment::Charge(100)).unwrap();
    assert_eq!((charge.net_input, charge.lp, charge.protocol), (9870, 23, 7));
    assert_eq!(charge.wallet_delta(), Ok(-10_000));
    let balances = Liabilities::default().after_swap(charge).unwrap();
    assert_eq!(balances, Liabilities { lp: 23, protocol: 7, extension: 100 });

    let rebate = mode.for_required_net(9870, 9900, None, ExtensionAdjustment::Rebate(40)).unwrap();
    assert_eq!(rebate.wallet_delta(), Ok(-9860));
    let balances = balances.after_swap(rebate).unwrap();
    assert_eq!(balances, Liabilities { lp: 46, protocol: 14, extension: 60 });
    let collected = balances.after_collection(Bucket::Protocol, 14).unwrap();
    assert_eq!(collected, Liabilities { lp: 46, protocol: 0, extension: 60 });
    assert_eq!(collected.after_collection(Bucket::Protocol, 14), Err(FeeError::InsufficientLiability));
    assert_eq!(Liabilities::default().after_swap(rebate), Err(FeeError::InsufficientLiability));
    assert_eq!(balances.after_collection(Bucket::Lp, 46).unwrap().lp, 0);
    assert_eq!(balances.after_collection(Bucket::Extension, 60).unwrap().extension, 0);
}

#[test]
fn constant_product_swap_prices_the_fractional_effective_input_and_deposits_the_full_gross() {
    let state = quote::initialise(10_000, 50_000, 30, 1).unwrap().next;
    let trade = quote::swap_exact_in(state, quote::Direction::AForB, 334, 1).unwrap();
    assert_eq!(trade.fee_denominator, 10_000);
    assert_eq!((trade.effective_input_numerator, trade.fee_numerator), (3_329_980, 10_020));
    assert_eq!(trade.next.reserve_a - state.reserve_a, 334);
    assert_eq!(trade.input_refund, 0);
    let whole_unit = fixed(30, 0).for_gross_budget(334, None, ExtensionAdjustment::None).unwrap();
    assert_eq!((whole_unit.gross_debit, whole_unit.net_input, whole_unit.unused_input), (333, 332, 1));
}

#[test]
fn fee_change_respects_amount_caps_and_reports_input_exhaustion() {
    assert_eq!(fixed(30, 3000).for_gross_budget(10_000, Some(50), ExtensionAdjustment::None), Err(FeeError::OverrideOnFixed));
    let schedule = Schedule { mode: FeeMode::Bounded { current_bps: 30, maximum_bps: 1000 }, protocol_share_bps: 2500 };
    assert_eq!(schedule.for_required_net(1000, 1004, None, ExtensionAdjustment::None).unwrap().gross_debit, 1004);
    assert_eq!(
        schedule.for_required_net(1000, 1004, Some(100), ExtensionAdjustment::None),
        Err(FeeError::GrossCap { maximum: 1004, required: 1011 })
    );
    assert_eq!(schedule.for_required_net(1000, 1100, Some(1001), ExtensionAdjustment::None), Err(FeeError::Rate));
    assert_eq!(fixed(10_000, 2500).for_required_net(1, 1000, None, ExtensionAdjustment::None), Err(FeeError::FeeConsumesInput));
    assert_eq!(fixed(30, 2500).for_gross_budget(100, None, ExtensionAdjustment::Charge(100)), Err(FeeError::FeeConsumesInput));
    let dust = fixed(9999, 0).for_gross_budget(10_001, None, ExtensionAdjustment::None).unwrap();
    assert_eq!((dust.net_input, dust.gross_debit, dust.unused_input), (1, 10_000, 1));
}

#[test]
fn split_can_feed_only_the_lp_part_into_concentrated_fee_growth() {
    let step =
        concentrated_swaps::quote_step(1 << 32, 4_320_813_267, 300_000, 5000, 30, concentrated_swaps::Direction::BToA, true).unwrap();
    let quote = fixed(30, 2500)
        .for_required_net(u128::from(step.gross_input - step.fee), u128::from(step.gross_input), None, ExtensionAdjustment::None)
        .unwrap();
    assert_eq!((quote.lp, quote.protocol), (5, 1));
    assert_eq!(quote.lp + quote.protocol, u128::from(step.fee));
    let lp_growth = concentrated_positions::quote_donation([0; 2], 300_000, [0, quote.lp as u64]).unwrap();
    assert_eq!(lp_growth.position_inventory, [0, 5]);
    assert_eq!(lp_growth.growth[1], (5u128 << 64) / 300_000);
}
