//! Exact finite differences on a single fixture series, measured input
//! coordinate and outcome. No interpolation, extrapolation or complexity claim.
use super::*;

const METRICS: &[&str] = &[
    "group_cycles",
    "transaction_cycles",
    "instructions",
    "peak_stack_bytes",
    "touched_guest_page_bytes",
    "transaction_bytes",
    "witness_bytes",
    "input_occupied_shannons",
    "output_occupied_shannons",
];

type Key<'a> = (&'a str, &'a str, &'a str, i64, &'a str, Option<u64>, u64, u64, Option<&'a str>);

pub(crate) fn analyze(observed: &Value) -> Value {
    let mut groups = BTreeMap::<Key<'_>, Vec<(u64, &Value)>>::new();
    let paths = observed["scan_paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p["observation"].as_str()?, p)))
        .collect::<BTreeMap<_, _>>();
    for row in observed["rows"].as_array().into_iter().flatten() {
        let path = paths.get(row["case"].as_str().unwrap_or_default()).copied().unwrap_or(&Value::Null);
        let (series, axis, size) =
            if let (Some(series), Some(axis), Some(size)) = (row["series"].as_str(), row["axis"].as_str(), row["size"].as_u64()) {
                (series, axis, size)
            } else if let Some(n) = path["actual_count"].as_u64() {
                ("supplied-scan", "group_inputs", n)
            } else {
                // External v1 rows have no declared sweep for non-scan inputs.
                continue;
            };
        let key = (
            row["entry"].as_str().unwrap_or_default(),
            series,
            axis,
            row["exit"].as_i64().unwrap_or_default(),
            path["last_probe_kind"].as_str().unwrap_or("unclassified"),
            path["failure_position"].as_u64(),
            row["vm_version"].as_u64().unwrap_or_default(),
            row["isa"].as_u64().unwrap_or_default(),
            if row["exit"] == 0 { None } else { row["executed_pc_set_sha256"].as_str() },
        );
        groups.entry(key).or_default().push((size, row));
    }
    let mut series = Vec::new();
    for ((entry, name, axis, exit, end, position, vm, isa, coverage), mut samples) in groups {
        samples.sort_by_key(|(size, _)| *size);
        let mut metrics = BTreeMap::new();
        for &metric in METRICS {
            let points = samples.iter().map(|(n, row)| Some((*n, row[metric].as_u64()?))).collect::<Option<Vec<_>>>();
            metrics.insert(metric, points.map_or_else(|| json!({"shape":"unavailable"}), |v| differences(&v)));
        }
        series.push(json!({"entry":entry,"series":name,"axis":axis,"exit":exit,"last_probe_kind":end,
            "rejection_pc_set_sha256":coverage,
            "failure_position":position,"vm_version":vm,"isa":isa,
            "cases":samples.iter().map(|(_,r)|&r["case"]).collect::<Vec<_>>(),
            "sizes":samples.iter().map(|(n,_)|n).collect::<Vec<_>>(),"metrics":metrics}));
    }
    json!({"scope":"observed-points-only","source":observed["status"],"method":"exact-adjacent-differences",
        "status":if series.is_empty() {"no-comparable-axis"} else {"observed"},"series":series})
}

// The difference of two u64s is signed and can be smaller than i64::MIN.
// Preserve those values as decimal strings instead of truncating the result.
pub(super) fn signed(delta: i128) -> Value {
    serde_json::Number::from_i128(delta).map(Value::Number).unwrap_or_else(|| Value::String(delta.to_string()))
}

fn differences(points: &[(u64, u64)]) -> Value {
    if points.len() < 2 {
        return json!({"shape":"insufficient-samples"});
    }
    if points.windows(2).any(|w| w[1].0 <= w[0].0) {
        return json!({"shape":"ambiguous-size"});
    }
    let mut rates = Vec::new();
    let mut intervals = Vec::new();
    for pair in points.windows(2) {
        let ((start, a), (end, b)) = (pair[0], pair[1]);
        let delta = i128::from(b) - i128::from(a);
        let width = end - start;
        let mut x = delta.unsigned_abs() as u64;
        let mut y = width;
        while y != 0 {
            (x, y) = (y, x % y);
        }
        rates.push((delta / i128::from(x), width / x));
        intervals.push(json!({"from":start,"to":end,"delta":signed(delta),"units":width}));
    }
    let first = rates[0];
    let shape = if rates.len() == 1 {
        "two-points"
    } else if rates.iter().all(|r| *r == first) {
        if first.0 == 0 {
            "constant"
        } else {
            "linear"
        }
    } else if rates.iter().all(|(n, _)| *n >= 0) {
        "nonlinear-nondecreasing"
    } else if rates.iter().all(|(n, _)| *n <= 0) {
        "nonlinear-nonincreasing"
    } else {
        "non-monotonic"
    };
    let rate = matches!(shape, "constant" | "linear").then(|| json!({"delta":signed(first.0),"units":first.1}));
    json!({"shape":shape,"rate":rate,"intervals":intervals})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observed_shapes_require_distinct_points_and_exact_signed_slopes() {
        for (ys, shape) in [
            ([1, 1, 1], "constant"),
            ([5, 4, 1], "linear"),
            ([1, 3, 9], "linear"),
            ([1, 3, 10], "nonlinear-nondecreasing"),
            ([9, 7, 3], "nonlinear-nonincreasing"),
            ([5, 9, 3], "non-monotonic"),
        ] {
            assert_eq!(differences(&[(0, ys[0]), (2, ys[1]), (8, ys[2])])["shape"], shape);
        }
        assert_eq!(differences(&[(0, 5), (2, 4), (8, 1)])["rate"], json!({"delta":-1,"units":2}));
        assert_eq!(differences(&[(0, 0), (0, 9)])["shape"], "ambiguous-size");
        assert_eq!(differences(&[(0, 0), (1, 9)])["shape"], "two-points");
        assert_eq!(differences(&[(1, 0)])["shape"], "insufficient-samples");
        assert_eq!(signed(-i128::from(u64::MAX)), "-18446744073709551615");
        assert_eq!(differences(&[(0, u64::MAX), (1, 0), (2, u64::MAX)])["shape"], "non-monotonic");
    }
}
