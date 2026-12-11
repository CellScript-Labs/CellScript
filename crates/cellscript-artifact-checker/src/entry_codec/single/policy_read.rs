//! Exact transport for a peer Type policy payload selected from a bounded witness.
use super::*;

const OWNER: &str = "runtime:__ckb_witness_bounded_type_policy_args_blake2b";

pub(crate) fn verify(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    let Some(entry) = record.entries.iter().find(|entry| entry.id == OWNER) else { return Ok(()) };
    if entry.kind != crate::EntryKind::Runtime {
        return Err(invalid("policy witness reader is outside the runtime entry contract"));
    }
    let mut owned = record.blocks.iter().filter(|block| block.owner_entry == OWNER).map(|block| &block.range);
    let start = entry_start(record, OWNER)?;
    let end = owned.by_ref().map(|range| range.end).max().ok_or_else(|| invalid("missing policy witness reader body"))?;
    let mut c = Cursor { elf, address: start };
    if end - start == 8 {
        c.li(10, 1)?;
        c.expect(|word| word == 0x8067)?;
        return Ok(());
    }
    // The raw-read verifier has already checked the resolver's complete
    // WitnessArgs field and coordinate contract.
    if elf.control_flow.iter().any(|flow| (start + 4..end).contains(&flow.target) && !(start..end).contains(&flow.address)) {
        return Err(invalid("external edge enters the middle of the policy witness reader"));
    }
    let label = |prefix| unique_policy_block(record, OWNER, prefix).map(|block| block.range.start);
    let fail_block = unique_policy_block(record, OWNER, ".Lpolicy_args_hash_fail_")?;
    let fail = fail_block.range.start;
    let done = label(".Lpolicy_args_hash_done_")?;
    let loaded = label(".Lpolicy_args_hash_witness_loaded_")?;
    const FRAME: i32 = 4224;
    const RA: i32 = 4216;
    const INDEX: i32 = 4192;
    const SOURCE: i32 = 4200;
    const OUTPUT: i32 = 4184;
    const TAG: i32 = 4176;

    c.adjust(-FRAME)?;
    slot(&mut c, 1, RA, false)?;
    slot(&mut c, 13, TAG, false)?;
    slot(&mut c, 14, OUTPUT, false)?;
    c.li(5, 2)?;
    c.b(11, 5, 1, fail)?;
    call(&mut c, record, "runtime:__cellscript_witness_bounded_resolve")?;
    c.b(14, 0, 1, fail)?;
    c.li(5, 4076)?;
    c.b(5, 11, 6, fail)?;
    slot(&mut c, 12, INDEX, false)?;
    slot(&mut c, 13, SOURCE, false)?;
    c.store(11, 2, 0, false)?;
    slot(&mut c, 11, 4104, false)?;
    c.i(14, 13, 0)?;
    c.i(13, 12, 0)?;
    c.i(12, 10, 0)?;
    c.i(10, 2, 8)?;
    c.i(11, 2, 0)?;
    c.li(17, 2074)?;
    c.expect(|word| word == 0x73)?;
    c.b(10, 0, 0, loaded)?;
    c.li(5, 3)?;
    c.b(10, 5, 1, fail)?;
    c.at(loaded)?;
    c.load(5, 2, 0, false)?;
    slot(&mut c, 6, 4104, true)?;
    c.b(5, 6, 6, fail)?;
    c.store(6, 2, 0, false)?;
    c.expect(|word| is_ld(word, 5, 2, 0) || is_addi(word, 5, 6, 0))?;
    c.li(6, 77)?;
    c.b(5, 6, 6, fail)?;
    c.li(6, 4076)?;
    c.b(6, 5, 6, fail)?;
    for (index, byte) in b"CSPOLv1\0".iter().copied().enumerate() {
        c.load(5, 2, 8 + index as i32, true)?;
        c.li(6, u64::from(byte))?;
        c.b(5, 6, 1, fail)?;
    }
    c.at(label(".Lpolicy_args_hash_cell_hash_")?)?;
    c.li(5, 32)?;
    slot(&mut c, 5, 4104, false)?;
    stack_address(&mut c, 10, 4112)?;
    stack_address(&mut c, 11, 4104)?;
    c.li(12, 0)?;
    slot(&mut c, 13, INDEX, true)?;
    slot(&mut c, 14, SOURCE, true)?;
    c.li(15, 5).map_err(|_| invalid("policy witness reader Type hash field differs"))?;
    c.li(17, 2081)?;
    c.expect(|word| word == 0x73)?;
    c.b(10, 0, 1, fail)?;
    slot(&mut c, 5, 4104, true)?;
    c.li(6, 32)?;
    c.b(5, 6, 1, fail)?;
    let (scan, selected) = crate::checker::validate_policy_scanner(record, elf, OWNER, fail_block)?;
    c.at(scan)?;
    c.at(label(".Lpolicy_args_hash_scan_")?)?;
    c.address = selected;
    c.at(label(".Lpolicy_args_hash_selected_")?)?;
    slot(&mut c, 5, 4160, true)?;
    slot(&mut c, 6, TAG, true)?;
    c.b(5, 6, 1, fail)?;
    slot(&mut c, 10, 4144, true)?;
    slot(&mut c, 11, 4152, true)?;
    slot(&mut c, 12, OUTPUT, true)?;
    call(&mut c, record, "runtime:__ckb_hash_blake2b_var")?;
    c.jump(done)?;
    c.at(fail)?;
    c.li(10, 25)?;
    c.at(done)?;
    slot(&mut c, 1, RA, true)?;
    c.adjust(FRAME)?;
    c.expect(|word| word == 0x8067)?;
    c.at(end)
}

fn stack_address(c: &mut Cursor<'_>, register: u32, offset: i32) -> Result<(), CheckerError> {
    c.li(register, offset as u64)?;
    c.r(register, 2, register, 0)
}

fn slot(c: &mut Cursor<'_>, register: u32, offset: i32, load: bool) -> Result<(), CheckerError> {
    stack_address(c, 31, offset)?;
    if load {
        c.load(register, 31, 0, false)
    } else {
        c.store(register, 31, 0, false)
    }
}

fn call(c: &mut Cursor<'_>, record: &VerifiedLoweringRecord, target: &str) -> Result<(), CheckerError> {
    c.expect(|word| is_auipc(word, 1))?;
    c.branch(is_jalr_call, entry_start(record, target)?)
}
