#[path = "../examples/finance_client/price_history.rs"]
mod price_history;

use price_history::{Coverage, HistoryError, Observation, PriceHistory, MAX_OBSERVATIONS};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const POOL: [u8; 32] = [2; 32];
const SNAPSHOT: [u8; 32] = [4; 32];

fn sample(sequence: u64, time: u64, price_q32: u64, tick: i32, active_liquidity: u64) -> Observation {
    let mut source = [0; 32];
    source[..8].copy_from_slice(&sequence.to_le_bytes());
    Observation { sequence, time, source, price_q32, tick, active_liquidity }
}

fn coverage(through: u64) -> Coverage {
    Coverage { snapshot: SNAPSHOT, through, now: through, max_age: 0, max_sample_gap: None }
}

#[derive(Deserialize)]
struct Estimate {
    price_q32: String,
    tick: i32,
    liquidity: String,
    provenance: Vec<u64>,
}

#[test]
fn irregular_and_same_time_observations_match_per_unit_bigint_reference() {
    let mut history = PriceHistory::new(POOL, 8).unwrap();
    let samples = [
        sample(10, 0, 4_294_967_299, -4, 7),
        sample(11, 8, 4_295_000_006, -9, 19),
        sample(12, 8, 4_295_000_002, -5, 8),
        sample(13, 15, 4_294_967_244, 8, 12),
        sample(14, 25, 4_294_967_288, -5, 0),
        sample(15, 29, 4_296_767_344, -1, 2),
        sample(16, 34, 4_294_967_359, 6, 100),
    ];
    for entry in samples {
        history.append(entry).unwrap();
    }
    let windows = (0..40).flat_map(|start| ((start + 1)..=40).map(move |end| [start, end])).collect::<Vec<_>>();
    let input = json!({
        "windows": windows,
        "samples": samples.iter().map(|entry| json!({
            "sequence": entry.sequence,
            "time": entry.time,
            "price_q32": entry.price_q32.to_string(),
            "tick": entry.tick,
            "active_liquidity": entry.active_liquidity,
        })).collect::<Vec<_>>()
    });
    let model = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/finance_price_history_model.mjs");
    let mut node = Command::new("node").arg(model).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(&serde_json::to_vec(&input).unwrap()).unwrap();
    let output = node.wait_with_output().unwrap();
    assert!(output.status.success());
    let estimates: Vec<Option<Estimate>> = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(windows.len(), estimates.len());
    for (&[start, end], estimate) in windows.iter().zip(estimates) {
        let actual = history.quote(start, end, coverage(40));
        if let Some(expected) = estimate {
            let actual = actual.unwrap_or_else(|error| panic!("window [{start}, {end}): {error:?}"));
            assert_eq!(actual.price_q32.to_string(), expected.price_q32);
            assert_eq!(actual.tick, expected.tick);
            assert_eq!(actual.active_liquidity.to_string(), expected.liquidity);
            let first = samples.iter().find(|entry| entry.sequence == expected.provenance[0]).unwrap();
            let last = samples.iter().find(|entry| entry.sequence == *expected.provenance.last().unwrap()).unwrap();
            assert_eq!((actual.first, actual.last), (*first, *last));
            assert_eq!(actual.segments, expected.provenance.len());
            assert_eq!((actual.pool, actual.snapshot, actual.start, actual.end), (POOL, SNAPSHOT, start, end));
        } else {
            assert_eq!(actual, Err(HistoryError::NoLiquidity { sequence: 14 }));
        }
    }
}

#[test]
fn cadence_coverage_and_lookback_are_distinct_outcomes() {
    let mut history = PriceHistory::new(POOL, 2).unwrap();
    history.append(sample(0, 10, 100, 0, 1)).unwrap();
    history.append(sample(1, 14, 110, 0, 2)).unwrap();
    assert_eq!(history.append(sample(3, 15, 121, 0, 3)), Err(HistoryError::Sequence));
    assert_eq!(history.append(sample(2, 13, 121, 0, 3)), Err(HistoryError::ClockOrder));
    history.append(sample(2, 19, 120, 0, 3)).unwrap();
    assert_eq!(history.quote(13, 17, coverage(23)), Err(HistoryError::InsufficientHistory));
    assert_eq!(history.quote(14, 24, coverage(23)), Err(HistoryError::BeyondCoverage));
    assert_eq!(history.quote(14, 20, Coverage { now: 25, max_age: 1, ..coverage(23) }), Err(HistoryError::Stale));
    assert_eq!(
        history.quote(14, 20, Coverage { max_sample_gap: Some(4), ..coverage(23) }),
        Err(HistoryError::CadenceExceeded { sequence: 1 })
    );
    assert_eq!(history.quote(16, 17, Coverage { max_sample_gap: Some(4), ..coverage(23) }).unwrap().price_q32, 110);
    assert_eq!(history.quote(14, 14, coverage(23)), Err(HistoryError::Window));
    assert_eq!(history.quote(14, 17, coverage(18)), Err(HistoryError::ClockOrder));
}

#[test]
fn weighted_counters_cover_the_maximum_value_and_time_domain() {
    assert!(matches!(PriceHistory::new(POOL, MAX_OBSERVATIONS + 1), Err(HistoryError::Capacity)));
    let mut history = PriceHistory::new(POOL, MAX_OBSERVATIONS).unwrap();
    history.append(sample(0, 0, u64::MAX, -4096, u64::MAX)).unwrap();
    for sequence in 1..MAX_OBSERVATIONS as u64 {
        history.append(sample(sequence, sequence, u64::MAX, -4096, u64::MAX)).unwrap();
    }
    let estimate = history.quote(0, u64::MAX, coverage(u64::MAX)).unwrap();
    assert_eq!(estimate.price_q32, u64::MAX);
    assert_eq!(estimate.active_liquidity, u64::MAX);
    assert_eq!(estimate.tick, -4096);
    assert_eq!(estimate.segments, MAX_OBSERVATIONS);
}
