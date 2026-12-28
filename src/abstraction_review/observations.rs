//! Bounded native execution observations. Reading a sample never elevates
//! external data to independently observed execution or a static upper bound.

use super::*;
use serde::Deserialize;
use std::{fs::File, io::Read, path::Path};

pub const SAMPLE_SCHEMA: &str = "cellscript-abstraction-samples-v1";
const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_ROWS: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Sample {
    pub case: String,
    pub entry: String,
    pub policy: String,
    pub source_content_hash: String,
    pub typed_semantics_hash: String,
    pub elf_sha256: String,
    pub interface_hash: String,
    pub entry_contract_id: String,
    pub elf_bytes: u64,
    pub text_bytes: u64,
    pub frame_bytes: u32,
    pub static_stack_bytes: Option<u64>,
    pub peak_stack_bytes: u64,
    pub touched_guest_page_bytes: u64,
    pub vm_version: u32,
    pub isa: u8,
    pub exit: i8,
    pub group_cycles: u64,
    pub transaction_cycles: Option<u64>,
    pub instructions: u64,
    pub instruction_counts: BTreeMap<String, u64>,
    pub syscall_counts: BTreeMap<u64, u64>,
    /// Exclusive PC buckets, including the unmapped remainder. Dynamic
    /// counts include repeated calls. ReturnCopy is a view into these totals.
    pub execution: BTreeMap<String, Execution>,
    pub scheduler_and_loading_cycles: u64,
    pub group_data_indices: Vec<u64>,
    pub probe_cycle_offsets: Vec<u64>,
    pub group_script_hash: String,
    pub group_inputs: Vec<usize>,
    pub group_outputs: Vec<usize>,
    pub packed_transaction: String,
    pub serialized_transaction_hash: String,
    pub resolved_cells_sha256: String,
    pub transaction_bytes: u64,
    pub witness_bytes: u64,
    pub code_occupied_shannons: u64,
    pub input_occupied_shannons: u64,
    pub output_occupied_shannons: u64,
    pub return_copies: Vec<ReturnCopy>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Execution {
    pub instructions: u64,
    pub instruction_cycles: u64,
    pub syscall_cycles: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ReturnCopy {
    pub callee: String,
    pub offset: u32,
    pub width: u32,
    pub pointer_slot: u32,
    pub caller_frame: u32,
    pub outgoing_bytes: u32,
    pub setup_pc: u64,
    pub receive_pc: u64,
    pub first_live_bytes_at_receive: Option<String>,
    pub bytes: String,
    pub instructions: u64,
    pub instruction_cycles: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SampleSet {
    pub schema: String,
    pub inventory_sha256: String,
    pub source_commit: String,
    pub source_dirty: bool,
    pub tracked_diff_sha256: String,
    pub untracked_source_sha256: String,
    pub compiler_version: String,
    pub rust_toolchain: String,
    pub cargo_lock_sha256: String,
    pub vm_configuration: Value,
    pub rows: Vec<Sample>,
    pub observations_sha256: String,
}

impl Sample {
    /// Cycle offsets are relative to the first guest instruction. The
    /// scheduler's loading charge is outside the probe intervals.
    pub fn scan_detail(&self, limit: u64) -> Option<Value> {
        ProbePath {
            case: &self.case,
            actual_count: self.group_inputs.len(),
            indices: &self.group_data_indices,
            offsets: &self.probe_cycle_offsets,
            exit: self.exit,
            group_cycles: self.group_cycles,
            scheduler_and_loading_cycles: self.scheduler_and_loading_cycles,
        }
        .detail(limit)
    }
}

pub(super) struct ProbePath<'a> {
    pub case: &'a str,
    pub actual_count: usize,
    pub indices: &'a [u64],
    pub offsets: &'a [u64],
    pub exit: i8,
    pub group_cycles: u64,
    pub scheduler_and_loading_cycles: u64,
}

impl ProbePath<'_> {
    pub fn detail(&self, limit: u64) -> Option<Value> {
        let n = u64::try_from(self.actual_count).ok()?;
        let (&first, &last) = (self.offsets.first()?, self.offsets.last()?);
        let index = *self.indices.last()?;
        if !self.indices.iter().copied().eq(0..=index) || index > limit || index > n {
            return None;
        }
        let end = if index == n {
            "termination"
        } else if index == limit {
            "excess"
        } else {
            "element"
        };
        let remainder = self.group_cycles.checked_sub(self.scheduler_and_loading_cycles)?.checked_sub(last)?;
        Some(json!({"observation":self.case,"actual_count":n,"declared_limit":limit,
            "last_probe":index,"last_probe_kind":end,
            "failure_position":(self.exit!=0 && end!="termination").then_some(index),
            "guest_cycles_before_first_probe":first,"cycles_between_probe_starts":
                self.offsets.windows(2).map(|w|w[1]-w[0]).collect::<Vec<_>>(),
            "guest_cycles_from_last_probe":remainder,"scheduler_and_loading_cycles":self.scheduler_and_loading_cycles}))
    }
}

impl SampleSet {
    pub fn digest(&self) -> String {
        let bytes = serde_json::to_vec(&(
            &self.schema,
            &self.inventory_sha256,
            &self.source_commit,
            self.source_dirty,
            &self.tracked_diff_sha256,
            &self.untracked_source_sha256,
            &self.compiler_version,
            &self.rust_toolchain,
            &self.cargo_lock_sha256,
            crate::canonical_json::canonical_json_value(&self.vm_configuration),
            &self.rows,
        ))
        .expect("sample records serialize");
        hex::encode(Sha256::digest(bytes))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let error = |msg: &str| CompileError::without_span(format!("invalid abstraction samples in {}: {msg}", path.display()));
        if !path.metadata().map_err(|e| error(&e.to_string()))?.is_file() {
            return Err(error("expected a regular file"));
        }
        let file = File::open(path).map_err(|e| error(&e.to_string()))?;
        if !file.metadata().map_err(|e| error(&e.to_string()))?.is_file() {
            return Err(error("expected a regular file"));
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut bytes).map_err(|e| error(&e.to_string()))?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(error("file exceeds 4 MiB"));
        }
        let samples: Self = serde_json::from_slice(&bytes).map_err(|e| error(&e.to_string()))?;
        samples.validate().map_err(error)?;
        Ok(samples)
    }

    pub fn validate(&self) -> std::result::Result<(), &'static str> {
        if self.schema != SAMPLE_SCHEMA || self.rows.is_empty() || self.rows.len() > MAX_ROWS {
            return Err("unsupported version or invalid observation count");
        }
        if self.digest() != self.observations_sha256 {
            return Err("observation digest mismatch");
        }
        if self.compiler_version.is_empty()
            || self.rust_toolchain.is_empty()
            || self.source_commit.len() != 40
            || hex::decode(&self.source_commit).is_err()
            || !self.vm_configuration.is_object()
            || self.vm_configuration["ckb_vm"] != "0.24.14"
            || self.vm_configuration["ckb_script"] != "1.1.0"
            || self.vm_configuration["ckb_testtool"] != "1.1.1"
            || self.vm_configuration["group_cycle_limit"] != 10_000_000
            || self.vm_configuration["consensus"] != "ConsensusBuilder::default with CKB2021/CKB2023 new_dev_default"
            || self.vm_configuration["group_scope"] != "scheduler total including spawned VMs"
            || self.vm_configuration["stack_scope"] != "static single-VM call chain; external EXEC/SPAWN unknown"
            || self.vm_configuration["tip_number"] != 0
            || self.vm_configuration["verification_environment"] != "submit"
            || self.vm_configuration.as_object().is_none_or(|o| o.len() != 9)
        {
            return Err("unsupported sample provenance or VM configuration");
        }
        let mut seen = BTreeSet::new();
        for row in &self.rows {
            if row.case.is_empty() || !seen.insert(&row.case) {
                return Err("empty or duplicate case");
            }
            let cycles = row
                .execution
                .values()
                .try_fold(row.scheduler_and_loading_cycles, |n, c| n.checked_add(c.instruction_cycles)?.checked_add(c.syscall_cycles));
            if cycles != Some(row.group_cycles)
                || row.execution.values().try_fold(0u64, |n, c| n.checked_add(c.instructions)) != Some(row.instructions)
                || row.group_data_indices.len() != row.probe_cycle_offsets.len()
                || row.probe_cycle_offsets.windows(2).any(|w| w[0] >= w[1])
                || row.probe_cycle_offsets.last().is_some_and(|n| *n >= row.group_cycles)
                || row.vm_version != 2
                || row.isa != 3
                || row.group_cycles > 10_000_000
                || row.group_cycles == 0
                || row.instructions == 0
                || row.peak_stack_bytes == 0
                || row.touched_guest_page_bytes == 0
                || row.instruction_counts.values().try_fold(0u64, |sum, n| sum.checked_add(*n)) != Some(row.instructions)
                || (row.exit == 0) != row.transaction_cycles.is_some()
                || row.transaction_cycles.is_some_and(|n| n < row.group_cycles)
                || row.witness_bytes > row.transaction_bytes
                || row.text_bytes == 0
                || row.text_bytes > row.elf_bytes
                || row.packed_transaction.is_empty()
                || row.group_inputs.is_empty() && row.group_outputs.is_empty()
            {
                return Err("missing or inconsistent execution measurement");
            }
            let packed = hex::decode(&row.packed_transaction).map_err(|_| "invalid packed transaction")?;
            if row.serialized_transaction_hash != format!("0x{}", hex::encode(crate::ckb_blake2b256(&packed))) {
                return Err("stale transaction or witness");
            }
            for id in [
                &row.elf_sha256,
                &row.typed_semantics_hash,
                &row.group_script_hash,
                &row.resolved_cells_sha256,
                &row.interface_hash,
                &row.entry_contract_id,
                &row.source_content_hash,
                &self.tracked_diff_sha256,
                &self.untracked_source_sha256,
                &self.inventory_sha256,
                &self.cargo_lock_sha256,
            ] {
                if id.len() != 64 || hex::decode(id).is_err() {
                    return Err("invalid observation identity");
                }
            }
            if row.return_copies.len() > 128
                || row.return_copies.iter().any(|copy| {
                    copy.width == 0
                        || copy.bytes.len() != 2 * copy.width as usize
                        || hex::decode(&copy.bytes).is_err()
                        || copy.instructions == 0
                        || copy.instruction_cycles == 0
                        || copy.instruction_cycles > row.group_cycles
                        || copy.offset.checked_add(copy.width).is_none_or(|end| end > copy.caller_frame)
                })
            {
                return Err("invalid observed return copy");
            }
        }
        Ok(())
    }

    /// This selects only observed fixture identities. A new transaction,
    /// including any witness edit, requires new execution.
    pub fn matching<'a>(&'a self, result: &CompileResult, entry: Option<&str>) -> Result<Vec<&'a Sample>> {
        self.validate().map_err(CompileError::without_span)?;
        let sha = hex::encode(Sha256::digest(crate::strip_vm_abi_trailer(&result.artifact_bytes)));
        let meta = &result.metadata;
        if self.compiler_version != meta.compiler_version || result.verified_lowering_record.is_none() {
            return Err(CompileError::without_span(
                "matching VM samples requires an independent artifact and matching compiler version",
            ));
        }
        let ids = entries(result)
            .filter(|e| entry.is_none_or(|name| e.id == name || e.name == name))
            .map(|e| e.id.as_str())
            .collect::<BTreeSet<_>>();
        let found = self
            .rows
            .iter()
            .filter(|row| {
                row.elf_sha256 == sha
                    && row.policy == COMPILATION_POLICY
                    && row.typed_semantics_hash == meta.typed_semantics_hash
                    && row.interface_hash == meta.interface_hash
                    && meta.source_content_hash.as_ref() == Some(&row.source_content_hash)
                    && meta.verified_artifact.entry_contract_id.as_ref() == Some(&row.entry_contract_id)
                    && ids.contains(row.entry.as_str())
            })
            .collect::<Vec<_>>();
        if found.is_empty() {
            return Err(CompileError::without_span("no sample matches this verified source, interface, entry, policy and ELF"));
        }
        Ok(found)
    }
}
