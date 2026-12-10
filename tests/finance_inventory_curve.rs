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
use inventory_curve::{Curve, CurveError, CurveQuote, CurveSnapshot, FeeTerms};
use swap_fees::{ExtensionAdjustment, FeeError, FeeMode, Schedule};

#[cfg(not(feature = "wasm"))]
#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

const FEE: FeeTerms = FeeTerms {
    schedule: Schedule { mode: FeeMode::Fixed { bps: 30 }, protocol_share_bps: 2500 },
    proposed_bps: None,
    extension: ExtensionAdjustment::None,
};

#[derive(Debug, Clone, Copy)]
struct Vector {
    curve: [u64; 3],
    state: [u64; 3],
    order: [u64; 3],
    fees: [u64; 4],
    expected: Option<[u64; 10]>,
}

fn quote_fields(quote: CurveQuote) -> [u64; 10] {
    let rebate = match quote.fees.extension {
        ExtensionAdjustment::Rebate(value) => value,
        _ => 0,
    };
    [
        quote.next.units_sold.into(),
        quote.next.reserve_a,
        quote.next.inventory_b.into(),
        quote.fees.net_input,
        quote.output,
        quote.fees.gross_debit,
        rebate,
        quote.fees.lp,
        quote.fees.protocol,
        quote.fees.unused_input,
    ]
    .map(|amount| u64::try_from(amount).unwrap())
}

fn exhaustive_unit_vectors() -> Vec<Vector> {
    let mut vectors = Vec::new();
    for quantity in [1u64, 5, 31] {
        for first in [1u64, 2, 5] {
            for slope in [0u64, 1, 5] {
                let sequence = (0..quantity).map(|unit| first + slope * unit).collect::<Vec<_>>();
                let cost = |from: u64, to: u64| sequence[from as usize..to as usize].iter().sum::<u64>();
                for sold in 0..=quantity {
                    let mut record = |order, next: Option<(u64, u64, u64, u64)>| {
                        vectors.push(Vector {
                            curve: [quantity, first, slope],
                            state: [sold, cost(0, sold), quantity - sold],
                            order,
                            fees: [0; 4],
                            expected: next.map(|(sold, input, output, unused)| {
                                [sold, cost(0, sold), quantity - sold, input, output, input, 0, 0, 0, unused]
                            }),
                        });
                    };
                    for budget in [1u64, 17, 61, 200] {
                        let affordable = (0..=(quantity - sold)).filter(|&units| cost(sold, sold + units) <= budget).max().unwrap();
                        let price = cost(sold, sold + affordable);
                        record([1, budget, 0], (affordable != 0).then_some((sold + affordable, price, affordable, budget - price)));
                        let returned = budget.min(sold);
                        record(
                            [2, budget, 0],
                            (returned != 0).then_some((sold - returned, returned, cost(sold - returned, sold), budget - returned)),
                        );
                    }
                    for bought in 1..=quantity - sold {
                        let price = cost(sold, sold + bought);
                        record([10, bought, price], Some((sold + bought, price, bought, 0)));
                    }
                    for returned in 1..=sold {
                        let payout = cost(sold - returned, sold);
                        record([11, payout, quantity], Some((sold - returned, returned, payout, quantity - returned)));
                    }
                }
            }
        }
    }
    vectors
}

#[test]
fn closed_form_quotes_match_exhaustive_unit_pricing() {
    let vectors = exhaustive_unit_vectors();
    assert_eq!(vectors.len(), 12_096);
    let free = FeeTerms { schedule: Schedule { mode: FeeMode::Fixed { bps: 0 }, protocol_share_bps: 0 }, ..FEE };
    for case in vectors {
        let [quantity, first, slope] = case.curve;
        let [sold, reserve, inventory] = case.state;
        let curve = Curve::new(quantity, first, slope).unwrap();
        let state = curve.snapshot(sold).unwrap();
        assert_eq!(state, CurveSnapshot { units_sold: sold, reserve_a: reserve.into(), inventory_b: inventory });
        let [mode, specified, limit] = case.order;
        let direction = if mode == 1 || mode == 10 { Direction::AToB } else { Direction::BToA };
        let amount = if mode <= 2 {
            Amount::ExactInput { gross: specified, minimum_output: limit }
        } else {
            Amount::ExactOutput { output: specified, maximum_input: limit }
        };
        let observed = curve.quote(state, direction, amount, free).map(quote_fields);
        assert_eq!(observed, case.expected.ok_or(CurveError::NoFill), "{case:?}");
    }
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
fn bought_asset_delta_preserves_signed_input_and_output_bounds() {
    use ExtensionAdjustment::{Charge, Rebate};
    let curve = Curve::new(100, 2, 1).unwrap();
    let start = curve.snapshot(10).unwrap();
    let terms = FeeTerms { extension: Charge(8), ..FEE };
    let execute = |amount, after| curve.quote_with_after_delta(start, Direction::AToB, amount, terms, after);
    let buy = execute(Amount::ExactOutput { output: 4, maximum_input: 48 }, Rebate(1)).unwrap();
    assert_eq!(buy.next.units_sold, 13);
    assert_eq!((buy.output, buy.fees.net_input, buy.fees.gross_debit), (4, 39, 48));
    let cap = execute(Amount::ExactOutput { output: 4, maximum_input: 47 }, Rebate(1));
    assert_eq!(cap, Err(CurveError::Fees(FeeError::GrossCap { maximum: 47, required: 48 })));
    let impossible = execute(Amount::ExactOutput { output: 1, maximum_input: 30 }, Rebate(1));
    assert_eq!(impossible, Err(CurveError::Domain));
    let charge = execute(Amount::ExactInput { gross: 48, minimum_output: 3 }, Charge(1));
    assert_eq!(charge, Err(CurveError::MinimumOutput));
    let charge = execute(Amount::ExactInput { gross: 48, minimum_output: 2 }, Charge(1)).unwrap();
    assert_eq!((charge.next.units_sold, charge.output), (13, 2));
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

#[test]
fn resizing_inventory_stock_preserves_sold_curve_backing_and_changes_fill_capacity() {
    let original = Curve::new(100, 2, 1).unwrap();
    let sold = 95;
    let prior = original.snapshot(sold).unwrap();
    let larger = original.resize(106).unwrap();
    let after = larger.snapshot(sold).unwrap();
    assert_eq!(larger.inventory(), 106);
    assert_eq!(after, CurveSnapshot { inventory_b: 11, ..prior });
    let desired = Amount::ExactOutput { output: 6, maximum_input: 700 };
    assert_eq!(original.quote(prior, Direction::AToB, desired, FEE), Err(CurveError::Inventory));
    let quote = larger.quote(after, Direction::AToB, desired, FEE).unwrap();
    assert_eq!(quote.fees.net_input, (95..101).map(|unit| unit + 2).sum::<u128>());
    assert_eq!(larger.resize(sold).unwrap().snapshot(sold).unwrap().inventory_b, 0);
    assert_eq!(larger.resize(sold - 1).unwrap().snapshot(sold), Err(CurveError::Inventory));
}

#[cfg(not(feature = "wasm"))]
fn boundary_vectors() -> Vec<Vector> {
    let maximum = 1_000_000_000_000;
    let buy = Vector {
        curve: [100, 2, 1],
        state: [10, 65, 90],
        order: [1, 28, 2],
        fees: [30, 2500, 0, 0],
        expected: Some([12, 90, 88, 25, 2, 26, 0, 1, 0, 2]),
    };
    let sale = Vector {
        state: [13, 104, 87],
        order: [11, 39, 4],
        fees: [30, 2500, 0, 2],
        expected: Some([10, 65, 90, 3, 39, 4, 2, 1, 0, 0]),
        ..buy
    };
    let rejected = Vector { expected: None, ..buy };
    vec![
        buy,
        sale,
        Vector { order: [10, 3, 49], fees: [30, 2500, 8, 0], expected: Some([13, 104, 87, 39, 3, 48, 0, 1, 0, 1]), ..buy },
        Vector {
            curve: [500, 4, 0],
            state: [10, 40, 490],
            order: [10, 20, 100],
            fees: [2000, 2500, 0, 0],
            expected: Some([30, 120, 470, 80, 20, 100, 0, 15, 5, 0]),
        },
        Vector {
            curve: [maximum, 1, 0],
            state: [0, 0, maximum],
            order: [1, maximum, maximum],
            fees: [0; 4],
            expected: Some([maximum, maximum, 0, maximum, maximum, maximum, 0, 0, 0, 0]),
        },
        Vector {
            curve: [maximum, 1, 0],
            state: [maximum, maximum, 0],
            order: [11, maximum - 1, maximum - 1],
            fees: [0; 4],
            expected: Some([1, 1, maximum - 1, maximum - 1, maximum - 1, maximum - 1, 0, 0, 0, 0]),
        },
        Vector { order: [11, 38, 4], expected: None, ..sale },
        Vector { order: [11, 39, 3], expected: None, ..sale },
        Vector { order: [11, 105, 100], expected: None, ..sale },
        Vector { state: [10, 66, 90], ..rejected },
        Vector { state: [10, 65, 89], ..rejected },
        Vector { state: [101, 0, 0], ..rejected },
        Vector { order: [1, 28, 3], ..rejected },
        Vector { order: [10, 91, 999], ..rejected },
        Vector { order: [10, 1, 0], ..rejected },
        Vector { order: [3, 28, 2], ..rejected },
        Vector { order: [1, maximum + 1, 2], ..rejected },
        Vector { curve: [maximum, maximum, maximum], ..rejected },
        Vector { curve: [100, 0, 1], ..rejected },
        Vector { fees: [10_000, 2500, 0, 0], ..rejected },
        Vector { fees: [30, 10_001, 0, 0], ..rejected },
        Vector { fees: [30, 2500, 1, 1], ..rejected },
        Vector { fees: [30, 2500, 28, 0], ..rejected },
        Vector { fees: [30, 2500, 0, maximum + 1], ..rejected },
    ]
}

#[cfg(not(feature = "wasm"))]
#[test]
fn linked_inventory_quotes_match_the_integer_oracle_in_ckb_vm() {
    use cellscript::{
        strip_vm_abi_trailer, CompileEntryScope, CompileOptions, CompilerDiagnostics, EntryWitnessArg, ExecutableSurfacePolicy,
    };
    use ckb_testtool::{
        ckb_script::{ScriptError, TransactionScriptError},
        ckb_types::{bytes::Bytes, packed, prelude::*},
    };
    use std::{fs, path::Path, process::Command};

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory = tempfile::tempdir().unwrap();
    let package = directory.path();
    fs::create_dir(package.join("src")).unwrap();
    fs::write(package.join("src/main.cell"), include_str!("support/finance_inventory_curve.cell")).unwrap();
    let library = root.join("examples/finance/inventory-curve");
    fs::write(
        package.join("Cell.toml"),
        format!(
            "[package]\ncellscript_version = \">=0.33.0-alpha.2\"\nedition = \"2027\"\nname = \"finance_inventory_curve_vectors\"\nversion = \"0.1.0\"\n[dependencies]\nfinance_inventory_curve = {{ path = \"{}\" }}\n",
            library.display(),
        ),
    )
    .unwrap();
    let locked =
        Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(package).env("CELLSCRIPT_OFFLINE", "1").arg("lock").output().unwrap();
    assert!(locked.status.success(), "lock inventory package: {}", String::from_utf8_lossy(&locked.stderr));
    let lock = fs::read(package.join("Cell.lock")).unwrap();
    let exhaustive = exhaustive_unit_vectors();
    let boundary = boundary_vectors();
    let compile = |diagnostics| {
        let compiled = cellscript::compile_path_with_executable_surface_policy(
            camino::Utf8Path::from_path(package).unwrap(),
            CompileOptions {
                target: Some("riscv64-elf".into()),
                target_profile: Some("ckb".into()),
                diagnostics,
                ..Default::default()
            },
            Some(CompileEntryScope::Action("check_quote".into())),
            ExecutableSurfacePolicy::DenyFailClosed,
        )
        .unwrap_or_else(|error| panic!("{diagnostics}: {error}"));
        cellscript_artifact_checker::check_bundle_values(
            &compiled.artifact_bytes,
            &serde_json::to_value(&compiled.metadata).unwrap(),
            compiled.verified_lowering_record.as_ref().unwrap(),
            compiled.source_artifact_map.as_ref().unwrap(),
            &Default::default(),
        )
        .unwrap();
        compiled
    };
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compiled = compile(diagnostics);
        let action = &compiled.metadata.actions[0];
        let elf = strip_vm_abi_trailer(&compiled.artifact_bytes);
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        let witness = |case: &Vector| {
            let mut args = case
                .curve
                .into_iter()
                .chain(case.state)
                .chain(case.order)
                .chain(case.fees)
                .map(EntryWitnessArg::U64)
                .collect::<Vec<_>>();
            args.push(EntryWitnessArg::Bool(case.expected.is_some()));
            args.extend(case.expected.unwrap_or_default().into_iter().map(EntryWitnessArg::U64));
            let payload = action.entry_witness_args(&args).unwrap();
            packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build()
        };
        fixture.witnesses = vec![witness(&boundary[0]).as_bytes()];
        let (baseline, peak) = ckb_script_runner::execute_cellscript_script_with_observer(
            elf,
            &fixture,
            |transaction, _| transaction,
            |context, template, _| {
                let check = |case: &Vector| {
                    let transaction = template.as_advanced_builder().set_witnesses(vec![witness(case).as_bytes().pack()]).build();
                    context.verify_tx(&transaction, 10_000_000)
                };
                let success = |case: &Vector| check(case).unwrap_or_else(|error| panic!("{diagnostics}: {case:?}: {error}"));
                let reject = |case: &Vector| {
                    let error = check(case).expect_err("changed quote must fail");
                    let cause = error.root_cause().downcast_ref::<TransactionScriptError>().unwrap();
                    assert!(matches!(cause.script_error(), ScriptError::ValidationFailure(_, 5)), "{diagnostics}: {case:?}: {error}");
                };
                let peak = exhaustive.iter().chain(&boundary).map(success).max().unwrap();
                for field in 0..10 {
                    let mut wrong = boundary[0];
                    wrong.expected.as_mut().unwrap()[field] += 1;
                    reject(&wrong);
                }
                reject(&Vector { expected: None, ..boundary[0] });
                peak
            },
        );
        assert_eq!(baseline.exit_code, 0, "{diagnostics}: {:?}", baseline.captured_debug);
        assert!(peak > 0);
        println!(
            "{diagnostics}: {} vectors and 11 mismatched results, {} ELF bytes, {peak} peak cycles",
            exhaustive.len() + boundary.len(),
            elf.len()
        );
    }
    assert_eq!(fs::read(package.join("Cell.lock")).unwrap(), lock);
}
