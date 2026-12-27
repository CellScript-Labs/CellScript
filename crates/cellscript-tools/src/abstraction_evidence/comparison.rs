//! Admission precedes cost. A family verdict visits every path and never
//! trades a rejection against a cheaper success.
use super::*;
use serde::Serialize;
use serde_json::json;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Evidence {
    Measurement,
    Static,
    #[cfg(test)]
    Estimate,
    Bound,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Verdict {
    Parity,
    Improvement,
    TradeOff,
    Regression,
    Incomplete,
    OverBudget,
    ChangedSemantics,
    NewGuarantee,
}

#[derive(Clone, Copy)]
struct Metric {
    evidence: Evidence,
    value: Option<u64>,
}

#[derive(Clone, Copy)]
struct Requirement {
    kind: Evidence,
    ceiling: Option<u64>,
}

impl Requirement {
    fn check(self, metric: Metric) -> Result<u64, Verdict> {
        let n = metric.value.filter(|_| self.kind == metric.evidence).ok_or(Verdict::Incomplete)?;
        if self.ceiling.is_some_and(|limit| n > limit) {
            return Err(Verdict::OverBudget);
        }
        Ok(n)
    }
}

fn verdict(checked: bool, extra: Option<&str>, values: impl IntoIterator<Item = Result<i128, Verdict>>) -> Verdict {
    if !checked {
        return Verdict::ChangedSemantics;
    }
    let (mut more, mut less, mut any) = (false, false, false);
    for delta in values {
        let delta = match delta {
            Ok(n) => n,
            Err(block) => return block,
        };
        any = true;
        more |= delta > 0;
        less |= delta < 0;
    }
    if !any {
        return Verdict::Incomplete;
    }
    if let Some(reason) = extra {
        return if reason.is_empty() { Verdict::Incomplete } else { Verdict::NewGuarantee };
    }
    match (more, less) {
        (false, false) => Verdict::Parity,
        (false, true) => Verdict::Improvement,
        (true, true) => Verdict::TradeOff,
        (true, false) => Verdict::Regression,
    }
}

// One input, one output and two code deps in the linked fixtures. Rebind
// only the deployment OutPoint and output Type code hash to the control.
// Amounts, coordinates, data, args, input OutPoint and every witness stay fixed.
fn same_caller(a: &Sample, b: &Sample) -> Result<bool> {
    let decode = |s: &Sample| packed::Transaction::from_slice(&hex::decode(&s.packed_transaction)?).context("packed caller");
    let left = decode(a)?;
    let right = decode(b)?;
    let x = left.raw();
    let y = right.raw();
    let [first, code] = y.cell_deps().into_iter().collect::<Vec<_>>().try_into().map_err(|_| anyhow::anyhow!("requires two deps"))?;
    let [out] = y.outputs().into_iter().collect::<Vec<_>>().try_into().map_err(|_| anyhow::anyhow!("requires one output"))?;
    let hash = x.outputs().get(0).and_then(|o| o.type_().to_opt()).context("control Type")?.code_hash();
    let script = out.type_().to_opt().context("candidate Type")?.as_builder().code_hash(hash).build();
    let out = out.as_builder().type_(Some(script).pack()).build();
    let dep = code.as_builder().out_point(x.cell_deps().get(1).context("control dep")?.out_point()).build();
    let raw = y.as_builder().cell_deps(vec![first, dep].pack()).outputs(vec![out].pack()).build();
    Ok(right.as_builder().raw(raw).build().as_slice() == left.as_slice()
        && a.group_inputs == b.group_inputs
        && a.group_outputs == b.group_outputs
        && a.entry == b.entry
        && a.policy == b.policy
        && a.exit == b.exit)
}

type Values = BTreeMap<&'static str, Metric>;

fn coordinates(row: &Sample) -> Values {
    let mut metrics = Values::new();
    for (name, n) in [
        ("group_cycles", row.group_cycles),
        ("instructions", row.instructions),
        ("peak_stack_bytes", row.peak_stack_bytes),
        ("touched_guest_page_bytes", row.touched_guest_page_bytes),
        ("transaction_bytes", row.transaction_bytes),
        ("witness_bytes", row.witness_bytes),
        ("input_occupied_shannons", row.input_occupied_shannons),
        ("output_occupied_shannons", row.output_occupied_shannons),
        ("code_occupied_shannons", row.code_occupied_shannons),
    ] {
        metrics.insert(name, Metric { evidence: Evidence::Measurement, value: Some(n) });
    }
    if row.exit == 0 {
        metrics.insert("transaction_cycles", Metric { evidence: Evidence::Measurement, value: row.transaction_cycles });
    }
    for (name, n) in [("text_bytes", row.text_bytes), ("elf_bytes", row.elf_bytes), ("max_frame_bytes", row.frame_bytes.into())] {
        metrics.insert(name, Metric { evidence: Evidence::Static, value: Some(n) });
    }
    metrics.insert("static_single_vm_stack_bytes", Metric { evidence: Evidence::Bound, value: row.static_stack_bytes });
    metrics
}

fn pair(a: &Sample, b: &Sample) -> Result<BTreeMap<&'static str, i128>> {
    ensure!(same_caller(a, b)?, "changed caller contract for {} and {}", a.case, b.case);
    let candidate = coordinates(b);
    coordinates(a)
        .into_iter()
        .map(|(name, base)| {
            let requirement = Requirement { kind: base.evidence, ceiling: (name == "group_cycles").then_some(10_000_000) };
            let difference = |m| requirement.check(m).map(i128::from).map_err(|e| anyhow::anyhow!("{name}: {e:?}"));
            let n = difference(*candidate.get(name).context("missing coordinate")?)? - difference(base)?;
            Ok((name, n))
        })
        .collect()
}

pub(super) fn decisions(rows: &BTreeMap<&str, &Sample>) -> Result<Vec<Value>> {
    let mut comparisons = Vec::new();
    for (mode, _) in MODES {
        let mut subjects = Vec::new();
        for width in [17, 33, 66] {
            for form in ["direct", "wrapped"] {
                subjects.push((format!("result/{width}/flat/{mode}"), format!("result/{width}/{form}/{mode}"), 4));
            }
        }
        subjects.push((format!("quotes/false/{mode}"), format!("quotes/true/{mode}"), 9));
        for (control, candidate, count) in subjects {
            let mut deltas = Vec::new();
            let mut paths = Vec::new();
            for index in 0..count {
                let left = rows.get(format!("{control}/{index}").as_str()).context("missing control")?;
                let right = rows.get(format!("{candidate}/{index}").as_str()).context("missing candidate")?;
                let differences = pair(left, right)?;
                let result = verdict(true, None, differences.values().copied().map(Ok));
                deltas.extend(differences.values().copied());
                paths.push(json!({"control":left.case,"candidate":right.case,"exit":right.exit,"delta":differences,
                    "verdict":result,"transaction_total":if right.exit==0{"measured"}else{"unavailable-after-rejection"}}));
            }
            comparisons.push(json!({"control":control,"candidate":candidate,"owner":"#117 / #121",
                "claim":"matched caller outcomes only","mapping":"code-dep-and-type-code-hash",
                "verdict":verdict(true,None,deltas.into_iter().map(Ok)),"paths":paths,
                "disposition":"retain-declared-types","abi_substitution":false}));
        }
    }
    Ok(comparisons)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_needs_all_cases_and_authority_is_not_for_sale() {
        let compare = |values: &[i128]| verdict(true, None, values.iter().copied().map(Ok));
        assert_eq!(compare(&[0, 0]), Verdict::Parity);
        assert_eq!(compare(&[0, -1]), Verdict::Improvement);
        assert_eq!(compare(&[-5000, 1]), Verdict::TradeOff);
        assert_eq!(compare(&[1, 0]), Verdict::Regression);
        assert_eq!(compare(&[]), Verdict::Incomplete);
        assert_eq!(verdict(false, None, [Ok(-10000)]), Verdict::ChangedSemantics);
        assert_eq!(verdict(true, Some("successor absence"), [Ok(1234)]), Verdict::NewGuarantee);
    }

    #[test]
    fn evidence_kind_and_ceiling_are_required_on_each_path() {
        let measured = Requirement { kind: Evidence::Measurement, ceiling: Some(41100) };
        let proven = Requirement { kind: Evidence::Bound, ..measured };
        let sample = Metric { evidence: Evidence::Measurement, value: Some(41100) };
        assert_eq!(measured.check(sample), Ok(41100));
        assert_eq!(measured.check(Metric { evidence: Evidence::Estimate, ..sample }), Err(Verdict::Incomplete));
        assert_eq!(proven.check(sample), Err(Verdict::Incomplete));
        assert_eq!(measured.check(Metric { value: None, ..sample }), Err(Verdict::Incomplete));
        let rejection = measured.check(Metric { value: Some(41101), ..sample }).map(i128::from);
        assert_eq!(verdict(true, None, [Ok(-100), rejection]), Verdict::OverBudget);
    }
}
