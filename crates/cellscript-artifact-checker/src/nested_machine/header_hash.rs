//! Exact packed header reads and CKB Blake2b-256 output contracts.
use super::*;
use crate::cell_selection::machine::cursor::Cursor;

pub(crate) const OWNER: &str = "runtime:__ckb_header_dep_hash";
pub(crate) const CREATION_OWNER: &str = "runtime:__ckb_cell_creation_header_hash";

pub(super) fn validate(record: &VerifiedLoweringRecord, elf: &ParsedElf, owner: &str) -> Result<(), CheckerError> {
    let (start, end) = streaming_hashes::extent(record, elf, owner)?;
    let (digest, _) = streaming_hashes::extent(record, elf, memory_hashes::MEMORY)?;
    let abort = record
        .entries
        .iter()
        .find(|entry| entry.id == "runtime:__cellscript_abort")
        .and_then(|entry| record.blocks.iter().find(|block| block.id == entry.entry_block))
        .ok_or_else(|| invalid("header hash requires a terminal abort entry"))?
        .range
        .start;
    memory_hashes::validate(record, elf, memory_hashes::MEMORY)?;

    let words = elf.instructions.iter().map(|instruction| (instruction.address, instruction.word)).collect();
    let targets = elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect();
    let mut cursor = Cursor::new(start, end, &words, &targets);
    let invalid_source = cursor.label();
    let success = cursor.label();
    let malformed = cursor.label();
    let terminal = cursor.target(abort);

    // The input is a pair of u32 words. Check the tag before extracting the
    // transaction header index and only allow writes to the private frame.
    cursor.stack_adjust(-240)?;
    cursor.stack_store(1, 16)?;
    cursor.stack_store(11, 8)?;
    cursor.immediate(0x13, 5, 5, 10, 32)?;
    if owner == CREATION_OWNER {
        let source_ready = cursor.label();
        cursor.constant(7, 1)?;
        cursor.branch(0, 5, 7, source_ready)?;
        cursor.constant(7, 3)?;
        cursor.branch(0, 5, 7, source_ready)?;
        cursor.constant(7, 5)?;
        cursor.branch(1, 5, 7, invalid_source)?;
        cursor.constant(7, 0x0100_0000_0000_0001)?;
        cursor.bind(source_ready)?;
    } else {
        cursor.constant(7, 4)?;
        cursor.branch(1, 5, 7, invalid_source)?;
    }
    cursor.immediate(0x13, 1, 13, 10, 32)?;
    cursor.immediate(0x13, 5, 13, 13, 32)?;
    cursor.constant(5, 208)?;
    cursor.stack_store(5, 0)?;
    cursor.stack_address(10, 32)?;
    cursor.stack_address(11, 0)?;
    cursor.constant(12, 0)?;
    cursor.addi(14, 7, 0)?;
    cursor.constant(17, 2072)?;
    cursor.syscall()?;
    cursor.branch(0, 10, 0, success)?;
    cursor.constant(10, 45)?;
    cursor.jump(terminal)?;

    // Hash exactly the complete syscall buffer into the supplied 32 bytes.
    cursor.bind(success)?;
    cursor.stack_load(5, 0)?;
    cursor.constant(11, 208)?;
    cursor.branch(1, 5, 11, malformed)?;
    cursor.stack_address(10, 32)?;
    cursor.stack_load(12, 8)?;
    cursor.call(digest)?;
    cursor.stack_load(1, 16)?;
    cursor.stack_adjust(240)?;
    cursor.exact(0x0000_8067)?;

    cursor.bind(malformed)?;
    cursor.constant(10, 4)?;
    cursor.jump(terminal)?;
    cursor.bind(invalid_source)?;
    cursor.constant(10, 44)?;
    cursor.jump(terminal)?;
    cursor.finish()
}
