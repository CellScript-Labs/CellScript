//! Machine identity of the compiler's register-only quotient/remainder leaf.

use crate::{
    ckb_blake2b256, hex_encode, CheckerError, CheckerRejectionCode, EntryKind, MachineRange, ParsedElf, VerifiedLoweringRecord,
};
use std::collections::BTreeMap;

use super::{commitment_machine::exact_runtime_calls, is_beq, jump_targets_runtime_error, policy_dispatch::bounded_word};

pub(super) fn validate_shared_divider(record: &VerifiedLoweringRecord, elf: &ParsedElf, artifact: &[u8]) -> Result<(), CheckerError> {
    const SYMBOL: &str = "__cellscript_u128_div_rem";
    const ID: &str = "runtime:__cellscript_u128_div_rem";
    const NUMERIC_INVALID: i32 = 20;
    // The leaf contains no external relocations. Pin its complete bytes,
    // including divide-by-zero status and both result selections.
    const DIGEST: &str = "b003d40f7a6fdf2cc7ae835a12de1abe6cfc0e4fbc057a94d66908e9a434a2ee";
    let Some(entry) = record.entries.iter().find(|entry| entry.id == ID) else {
        return Ok(());
    };
    let invalid = || CheckerError::new(CheckerRejectionCode::V2420TypedMachineBindingInvalid, "unrecognized shared u128 divider body");
    let mut blocks = record.blocks.iter().filter(|block| block.owner_entry == ID).collect::<Vec<_>>();
    blocks.sort_unstable_by_key(|block| block.range.start);
    let (Some(first), Some(last)) = (blocks.first(), blocks.last()) else { return Err(invalid()) };
    if entry.kind != EntryKind::Runtime
        || first.id != entry.entry_block
        || entry.frame_size_bytes != 0
        || blocks.iter().any(|block| block.frame_size_bytes != 0)
        || blocks.windows(2).any(|pair| pair[0].range.end != pair[1].range.start)
    {
        return Err(invalid());
    }
    let range = MachineRange { start: first.range.start, end: last.range.end };
    let bytes = elf.bytes_for_range(artifact, range).map_err(|_| invalid())?;
    if hex_encode(&ckb_blake2b256(bytes)) != DIGEST {
        return Err(invalid());
    }
    let invalid_status =
        || CheckerError::new(CheckerRejectionCode::V2420TypedMachineBindingInvalid, "unchecked shared u128 divider result");
    let calls =
        exact_runtime_calls(record, elf, SYMBOL, elf.text.range().start, elf.text.range().end).map_err(|_| invalid_status())?;
    let targets = elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect::<BTreeMap<_, _>>();
    let mut incoming = BTreeMap::<_, usize>::new();
    for edge in &elf.control_flow {
        *incoming.entry(edge.target).or_default() += 1;
    }
    if incoming.get(&range.start).copied().unwrap_or_default() != calls.len() {
        return Err(invalid_status());
    }
    for call in calls {
        let status = call + 4;
        let failure = call + 8;
        let success = call + 12;
        if !bounded_word(elf, status).is_ok_and(|word| is_beq(word, 10, 0))
            || targets.get(&status) != Some(&success)
            || !jump_targets_runtime_error(record, elf, failure, NUMERIC_INVALID)
            || incoming.contains_key(&status)
            || incoming.contains_key(&failure)
            || incoming.get(&success) != Some(&1)
        {
            return Err(invalid_status());
        }
    }
    Ok(())
}
