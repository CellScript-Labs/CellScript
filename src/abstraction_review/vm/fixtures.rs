//! Local fixtures carry inputs only. Cardinalities and byte sizes always
//! come from the transaction we construct, even for user-provided suites.
use super::*;
use crate::{EntryWitnessArg as Arg, ParamMetadata};
use serde::Deserialize;
use std::{fs::File, io::Read, path::Path};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_CELLS: usize = 256;
const MAX_CASES: usize = 32;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub(super) enum Axis {
    // Only the typed encoder can supply a numeric coordinate.
    #[serde(skip_deserializing)]
    WitnessValue(u64),
    GroupInputs,
    GroupOutputs,
    InputBytes,
    OutputBytes,
    WitnessBytes,
    ScriptArgsBytes,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Cell {
    pub data: String,
    #[serde(default = "capacity")]
    pub capacity: u64,
    #[serde(default = "selected")]
    pub group: bool,
}
fn capacity() -> u64 {
    100_000_000_000
}
fn selected() -> bool {
    true
}

impl Cell {
    fn new(bytes: &[u8], group: bool) -> Self {
        Self { data: hex::encode(bytes), group, capacity: capacity() }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Case {
    pub case: String,
    pub series: String,
    pub axis: Axis,
    pub inputs: Vec<Cell>,
    #[serde(default)]
    pub outputs: Vec<Cell>,
    #[serde(default)]
    pub script_args: String,
    #[serde(default)]
    pub witnesses: Vec<String>,
    #[serde(default)]
    pub expected_exit: Option<i8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suite {
    schema: String,
    entry: String,
    cases: Vec<Case>,
}

pub(super) fn decode(s: &str) -> Result<Bytes> {
    hex::decode(s.strip_prefix("0x").unwrap_or(s)).map(Bytes::from).map_err(|_| invalid("expected an even-length hex byte string"))
}

pub(super) fn inventory(result: &CompileResult, path: Option<&Path>, role: ScriptGroupType, sweep: Option<&str>) -> Result<Vec<Case>> {
    let meta = &result.metadata;
    let entry = &meta.typed_semantics.foundation.entry_contract.exact_entry;
    let cases = if let Some(path) = path {
        let mut buf = Vec::new();
        File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_BYTES {
            return Err(invalid("fixture file exceeds 1 MiB"));
        }
        let suite: Suite = serde_json::from_slice(&buf).map_err(|e| invalid(format!("invalid fixture file {e}")))?;
        if suite.schema != "cellscript-profile-fixtures-v1" || &suite.entry != entry {
            return Err(invalid(format!("expected cellscript-profile-fixtures-v1 for {entry}")));
        }
        suite.cases
    } else {
        let (params, accesses) = match role {
            ScriptGroupType::Lock => {
                meta.locks.iter().find(|a| entry.strip_prefix("lock:") == Some(&a.name)).map(|a| (&a.params, &a.ckb_runtime_accesses))
            }
            ScriptGroupType::Type => meta
                .actions
                .iter()
                .find(|a| entry.strip_prefix("action:") == Some(&a.name))
                .map(|a| (&a.params, &a.ckb_runtime_accesses)),
        }
        .ok_or_else(|| invalid("missing selected entry metadata"))?;
        if let Some(sweep) = sweep {
            let (name, list) = sweep.split_once('=').ok_or_else(|| invalid("expected --sweep PARAM=N,..."))?;
            let values = list.split(',').take(MAX_CASES + 1).map(|s| s.parse::<u64>().map_err(invalid)).collect::<Result<Vec<_>>>()?;
            if values.len() > MAX_CASES || values.len() < 2 || values.iter().collect::<BTreeSet<_>>().len() != values.len() {
                return Err(invalid("expected 2 to 32 distinct unsigned values"));
            }
            if !params.iter().any(|p| {
                p.name == name
                    && crate::param_consumes_entry_witness_payload(p, &BTreeSet::new())
                    && matches!(p.ty.as_str(), "u8" | "u16" | "u32" | "u64" | "usize")
                    && !p.schema_pointer_abi
                    && !p.schema_length_abi
                    && p.fixed_byte_len.is_none()
            }) {
                return Err(invalid("sweep requires an unsigned witness parameter"));
            }
            values
                .into_iter()
                .map(|n| {
                    Ok(Case {
                        case: format!("witness/{n}"),
                        series: format!("witness/{name}"),
                        axis: Axis::WitnessValue(n),
                        inputs: vec![Cell::new(&[], true)],
                        outputs: Vec::new(),
                        script_args: String::new(),
                        witnesses: witness(params, 1, Some((name, n)))?,
                        expected_exit: None,
                    })
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            generate(meta, params, &input_scans(accesses), role)?
        }
    };
    if !(1..=MAX_CASES).contains(&cases.len()) {
        return Err(invalid("expected 1 to 32 fixture cases"));
    }
    let mut names = BTreeSet::new();
    for case in &cases {
        let name_ok = |s: &str| !s.is_empty() && s.len() <= 96 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b));
        if !name_ok(&case.case) || !name_ok(&case.series) || !names.insert(&case.case) {
            return Err(invalid("expected unique case names and short ASCII case and series identifiers"));
        }
        if case.inputs.is_empty() || case.inputs.len() + case.outputs.len() > MAX_CELLS || case.witnesses.len() > MAX_CELLS {
            return Err(invalid("each case requires an input and at most 256 cells and 256 witnesses"));
        }
        if role == ScriptGroupType::Lock && case.outputs.iter().any(|c| c.group) {
            return Err(invalid("lock groups select inputs only"));
        }
        if !case.inputs.iter().chain(&case.outputs).any(|c| c.group) {
            return Err(invalid("no executing group in fixture"));
        }
    }
    Ok(cases)
}

// Construct using the production ABI encoder. Nothing about the entry name
// or the names of application fields participates in fixture selection.
fn witness(params: &[ParamMetadata], n: usize, sweep: Option<(&str, u64)>) -> Result<Vec<String>> {
    let mut args = Vec::new();
    let mut remaining = crate::MAX_ENTRY_WITNESS_ARGS_BYTES;
    for p in params.iter().filter(|p| crate::param_consumes_entry_witness_payload(p, &BTreeSet::new())) {
        let width = if p.schema_pointer_abi || p.schema_length_abi {
            n
        } else {
            p.fixed_byte_len
                .or_else(|| crate::entry_witness_scalar_param_width(&p.ty))
                .ok_or_else(|| invalid("entry needs explicit --fixtures witness bytes"))?
        };
        remaining = remaining.checked_sub(width).ok_or_else(|| invalid("automatic witness exceeds ABI budget"))?;
        let v = sweep.filter(|(name, _)| *name == p.name).map_or(1, |(_, v)| v);
        let arg = if p.schema_pointer_abi || p.schema_length_abi || p.fixed_byte_len.is_some() {
            Arg::Bytes(vec![1; width])
        } else {
            match p.ty.as_str() {
                "()" => continue,
                "bool" => Arg::Bool(true),
                "u8" => Arg::U8(v.try_into().map_err(invalid)?),
                "u16" => Arg::U16(v.try_into().map_err(invalid)?),
                "u32" => Arg::U32(v.try_into().map_err(invalid)?),
                "i32" => Arg::I32(1),
                "u64" | "usize" => Arg::U64(v),
                ty if crate::ir::is_ckb_temporal_scalar_name(ty) => Arg::U64(1),
                _ => Arg::Bytes(vec![1; width]),
            }
        };
        args.push(arg);
    }
    let bytes = crate::encode_entry_witness_args_for_params(params, &args)?;
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let packed = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(bytes)).pack()).build();
    Ok(vec![hex::encode(packed.as_slice())])
}

fn generate(
    meta: &crate::CompileMetadata,
    params: &[ParamMetadata],
    scans: &[InputScan<'_>],
    role: ScriptGroupType,
) -> Result<Vec<Case>> {
    let mut cases = Vec::new();
    if scans.is_empty() {
        let dynamic = params.iter().any(|p| {
            (p.schema_pointer_abi || p.schema_length_abi) && crate::param_consumes_entry_witness_payload(p, &BTreeSet::new())
        });
        for &n in if dynamic { &[1, 4, 16, 64][..] } else { &[1][..] } {
            let witnesses = witness(params, n, None)?;
            cases.push(Case {
                case: format!("entry/{n}"),
                series: "entry".into(),
                axis: Axis::WitnessBytes,
                inputs: vec![Cell::new(&[], true)],
                outputs: Vec::new(),
                script_args: String::new(),
                witnesses,
                expected_exit: None,
            });
        }
        return Ok(cases);
    }
    let [scan] = scans else {
        return Err(invalid("multiple scan axes require --fixtures"));
    };
    let width = scan.element_bytes.unwrap_or(0) as usize;
    let limit = scan.maximum_elements.unwrap_or(0) as usize;
    if role != ScriptGroupType::Type || width == 0 || limit == 0 || limit >= MAX_CELLS || width > 65536 / (limit + 1) {
        return Err(invalid("scan outside automatic fixture budgets, supply --fixtures"));
    }
    let mut template = vec![0u8; width];
    let schema = meta.types.iter().find(|ty| ty.name == scan.element && ty.encoded_size == Some(width));
    if let Some(schema) = schema {
        for field in &schema.fields {
            if let Some(b) = template.get_mut(field.offset) {
                *b = 1;
            }
        }
    } else {
        template.iter_mut().step_by(8).for_each(|b| *b = 1);
    }
    let witnesses = witness(params, 1, None)?;
    let mut counts = BTreeSet::from([0, 1, limit, limit + 1]);
    let mut n = 2;
    while n < limit {
        counts.insert(n);
        n *= 2;
    }
    for count in counts {
        let mut add = |series: &str, mutation: Option<(usize, bool)>| {
            let mut inputs = Vec::new();
            for i in 0..count {
                let mut bytes = template.clone();
                if let Some((index, truncate)) = mutation
                    && i == index
                {
                    if truncate {
                        bytes.pop();
                    } else {
                        bytes.fill(0);
                    }
                }
                inputs.push(Cell::new(&bytes, true));
            }
            let mut outputs = Vec::new();
            if count == 0 {
                inputs.push(Cell::new(&[], false));
                outputs.push(Cell::new(&[], true));
            }
            cases.push(Case {
                case: format!("{series}/{count}"),
                series: series.into(),
                axis: Axis::GroupInputs,
                inputs,
                outputs,
                script_args: String::new(),
                witnesses: witnesses.clone(),
                expected_exit: None,
            });
        };
        add(if count > limit { "excess" } else { "scan" }, None);
        if count == limit {
            add("zero-first", Some((0, false)));
            add("zero-last", Some((count - 1, false)));
            add("short-last", Some((count - 1, true)));
        }
    }
    Ok(cases)
}
