//! An input header presence query can report absence only on ITEM_MISSING.
use super::*;
use crate::cell_selection::machine::cursor::Cursor;

pub(crate) const OWNER: &str = "runtime:__ckb_input_has_header";
pub(crate) const RATE_OWNER: &str = "runtime:__dao_try_input_accumulated_rate";

pub(super) fn validate(record: &VerifiedLoweringRecord, elf: &ParsedElf, owner: &str) -> Result<(), CheckerError> {
    let rate = owner == RATE_OWNER;
    let (start, end) = streaming_hashes::extent(record, elf, owner)?;
    let abort = record
        .entries
        .iter()
        .find(|entry| entry.id == "runtime:__cellscript_abort")
        .and_then(|entry| record.blocks.iter().find(|block| block.id == entry.entry_block))
        .ok_or_else(|| invalid("input header query requires a terminal abort entry"))?
        .range
        .start;
    let words = elf.instructions.iter().map(|i| (i.address, i.word)).collect();
    let targets = elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect();
    let mut c = Cursor::new(start, end, &words, &targets);
    let terminal = c.target(abort);
    let bad_source = c.label();
    let direct = c.label();
    let decoded = c.label();
    let ready = c.label();
    let absent = c.label();
    let success = c.label();
    let malformed = c.label();
    let done = c.label();

    // Split the u32 pair and restrict the effective syscall source.
    c.stack_adjust(-16)?;
    c.immediate(0x13, 5, 5, 10, 32)?;
    c.immediate(0x13, 1, 6, 10, 32)?;
    c.immediate(0x13, 5, 6, 6, 32)?;
    c.branch(0, 5, 0, bad_source)?;
    c.constant(30, 4)?;
    c.branch(7, 30, 5, direct)?;
    c.constant(30, 6)?;
    c.branch(6, 30, 5, bad_source)?;
    c.addi(7, 5, -4)?;
    c.constant(30, 0x0100_0000_0000_0000)?;
    c.bit_or(7, 7, 30)?;
    c.jump(decoded)?;
    c.bind(direct)?;
    c.addi(7, 5, 0)?;
    c.bind(decoded)?;
    for source in [1, 0x0100_0000_0000_0001] {
        c.constant(5, source)?;
        c.branch(0, 7, 5, ready)?;
    }
    c.jump(bad_source)?;
    c.bind(ready)?;
    if rate {
        c.constant(5, 8)?;
        c.stack_store(5, 0)?;
    } else {
        c.stack_store(0, 0)?;
    }
    c.stack_address(10, 8)?;
    c.stack_address(11, 0)?;
    c.constant(12, if rate { 168 } else { 0 })?;
    c.addi(13, 6, 0)?;
    c.addi(14, 7, 0)?;
    c.constant(17, 2072)?;
    c.syscall()?;
    c.constant(5, 2)?;
    c.branch(0, 10, 5, absent)?;
    c.constant(5, 1)?;
    c.branch(0, 10, 5, bad_source)?;
    c.branch(0, 10, 0, success)?;
    c.constant(10, 1)?;
    c.jump(terminal)?;
    c.bind(success)?;
    c.stack_load(5, 0)?;
    c.constant(6, if rate { 40 } else { 208 })?;
    c.branch(1, 5, 6, malformed)?;
    if rate {
        // The low seven bytes of the rate follow Some's tag in a0.
        // The high byte occupies a1. No payload is loaded on absence.
        c.stack_load(5, 8)?;
        c.immediate(0x13, 5, 11, 5, 56)?;
        c.immediate(0x13, 1, 10, 5, 8)?;
        c.addi(10, 10, 1)?;
    } else {
        c.constant(10, 1)?;
    }
    c.jump(done)?;
    c.bind(absent)?;
    c.constant(10, 0)?;
    if rate {
        c.constant(11, 0)?;
    }
    c.bind(done)?;
    c.stack_adjust(16)?;
    c.exact(0x0000_8067)?;
    for (target, status) in [(bad_source, 44), (malformed, 4)] {
        c.bind(target)?;
        c.constant(10, status)?;
        c.jump(terminal)?;
    }
    c.finish()
}
