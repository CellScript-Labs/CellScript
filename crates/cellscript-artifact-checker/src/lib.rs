pub mod allocated_values;
mod array_index_machine;
mod bindings;
pub mod bounded_nested;
mod cell_data_view;
pub mod cell_selection;
mod checker;
mod child_result_machine;
pub mod code_origin;
pub mod constant_values;
#[doc(hidden)]
pub mod counted_loops;
pub mod effect_facts;
mod elf;
pub mod entry_codec;
pub mod external_codec;
mod failure;
pub mod fixed_cell_fields;
pub mod fixed_cell_reads;
pub mod fixed_cell_storage;
pub mod fixed_policy_receipt;
mod fixed_results;
mod generic_projection;
mod instance_machine;
pub mod instance_policy;
pub mod interface;
pub mod machine;
mod nested_machine;
pub mod open_handle_policy;
mod pipe_machine;
mod policy;
mod policy_machine;
pub mod runtime_contract;
mod scalar_machine;
mod schema;
mod spawn_machine;
pub mod transcript;
mod value_abilities;
pub mod view_types;
pub mod zk;
pub mod zk_profile;
#[cfg(test)]
mod zk_tests;

pub use checker::{
    canonical_bytes, canonical_hash, check_bundle, check_bundle_values, domain_hash_bytes, parse_compile_metadata,
    parse_lowering_record, parse_source_map, CheckerError, CheckerRejectionCode, CheckerReport, EvidenceState,
    CHECKED_METADATA_DOMAIN,
};
pub use elf::{parse_elf, ElfSummary, ParsedElf};
pub use policy::{
    validate_policy_metadata, PolicyWitnessContract, PolicyWitnessVariant, POLICY_DISPATCH_SCHEMA, POLICY_DISPATCH_VERSION,
    POLICY_PAYLOAD_ABI, POLICY_PLACEMENT_ABI, POLICY_SELECTOR_FIELD, POLICY_WITNESS_SOURCE,
};
pub use schema::*;

/// Read a regular on-disk checker input within its configured byte budget.
pub fn read_bounded_input(path: &std::path::Path, label: &str, limit: u64) -> Result<Vec<u8>, CheckerError> {
    use std::io::Read;

    let io_error = |error| CheckerError {
        code: CheckerRejectionCode::V2401MalformedJson,
        message: format!("failed to read {label} '{}': {error}", path.display()),
    };
    let budget_error =
        || CheckerError { code: CheckerRejectionCode::V2400BudgetExceeded, message: format!("{label} exceeds byte budget {limit}") };
    let metadata = std::fs::metadata(path).map_err(io_error)?;
    if !metadata.is_file() {
        return Err(CheckerError {
            code: CheckerRejectionCode::V2401MalformedJson,
            message: format!("{label} '{}' must be a regular file", path.display()),
        });
    }
    if metadata.len() > limit {
        return Err(budget_error());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).map_err(io_error)?.take(limit.saturating_add(1)).read_to_end(&mut bytes).map_err(io_error)?;
    if bytes.len() as u64 > limit {
        return Err(budget_error());
    }
    Ok(bytes)
}

pub const CKB_HASH_PERSONALIZATION: &[u8; 16] = b"ckb-default-hash";

pub fn ckb_blake2b256(data: &[u8]) -> [u8; 32] {
    let digest = blake2b_simd::Params::new().hash_length(32).personal(CKB_HASH_PERSONALIZATION).hash(data);
    let mut output = [0u8; 32];
    output.copy_from_slice(digest.as_bytes());
    output
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

/// Canonical byte vectors shared with independent producers and verifiers.
pub const CANONICAL_JSON_CONFORMANCE_VECTORS: &str = include_str!("canonical_json_vectors.json");
