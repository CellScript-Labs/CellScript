// SPDX-License-Identifier: MIT
//! Canonical RawTransaction with an empty CellDepVec. The guest reads
//! the 48-byte outer/inner headers once and streams the retained columns.
//! The syscall supplies a canonical transaction. This checks the complete
//! helper, including its independent header guards and error transfers.
use super::*;

pub(super) const PREFIXED: &str = "runtime:__cellscript_blake2b_prefixed_transaction_span";

fn word(c: &mut Decoder<'_>, rd: u32, offset: i32) -> Result<(), CheckerError> {
    c.immediate(3, 4, rd, 2, 40 + offset)?;
    for i in 1..4 {
        c.immediate(3, 4, 29, 2, 40 + offset + i)?;
        c.immediate(0x13, 1, 29, 29, 8 * i)?;
        c.register(6, 0, rd, rd, 29)?;
    }
    Ok(())
}

pub(super) fn wrapper(c: &mut Decoder<'_>, record: &VerifiedLoweringRecord) -> Result<(), CheckerError> {
    use Label::*;
    c.addi(2, 2, -128)?;
    c.hash_store(1, 2, 120, false)?;
    c.hash_store(13, 2, 112, false)?;
    c.li(5, 48)?;
    c.hash_store(5, 2, 104, false)?;
    c.addi(10, 2, 40)?;
    c.addi(11, 2, 104)?;
    c.li(12, 0)?;
    c.constant(17, 2051)?;
    c.exact(0x73)?;
    c.branch(1, 10, 0, HashFailed)?;
    c.immediate(3, 3, 6, 2, 104)?;
    c.li(5, 68)?;
    c.branch(6, 6, 5, HashFailed)?;
    word(c, 5, 0)?;
    c.branch(1, 5, 6, HashFailed)?;
    word(c, 5, 4)?;
    c.li(7, 12)?;
    c.branch(1, 5, 7, HashFailed)?;
    word(c, 7, 8)?;
    c.addi(5, 7, 4)?;
    c.branch(6, 6, 5, HashFailed)?;
    word(c, 28, 12)?;
    c.li(5, 52)?;
    c.branch(6, 28, 5, HashFailed)?;
    c.addi(5, 28, 12)?;
    c.branch(1, 5, 7, HashFailed)?;
    for (offset, size) in [(16, 28), (20, 32)] {
        word(c, 5, offset)?;
        c.li(6, size)?;
        c.branch(1, 5, 6, HashFailed)?;
    }
    // Start of HeaderDepVec == 36 + 37 * cell_dep_count. Four
    // retained vector headers must fit up to the witness boundary.
    word(c, 7, 24)?;
    word(c, 5, 44)?;
    c.li(6, 37)?;
    c.register(0, 1, 5, 5, 6)?;
    c.addi(5, 5, 36)?;
    c.branch(1, 5, 7, HashFailed)?;
    c.addi(6, 7, 0)?;
    for offset in [28, 32, 36, 12] {
        word(c, 5, offset)?;
        c.addi(6, 6, 4)?;
        c.branch(6, 5, 6, HashFailed)?;
        c.addi(6, 5, 0)?;
    }
    c.addi(5, 7, 12)?;
    c.hash_store(5, 2, 88, false)?;
    c.sub(5, 28, 7)?;
    c.hash_store(5, 2, 96, false)?;
    c.addi(30, 7, -36)?;
    // Relocate the raw total and the four offsets following CellDeps.
    // The prefix ends with the original version and a zero vector count.
    for i in 0..8 {
        word(c, 5, 12 + i * 4)?;
        if matches!(i, 0 | 3..=6) {
            c.sub(5, 5, 30)?;
        }
        for j in 0..4 {
            c.hash_store(5, 2, (4 * i + j) as u32, true)?;
            c.immediate(0x13, 5, 5, 5, 8)?;
        }
    }
    for i in 32..36 {
        c.hash_store(0, 2, i, true)?;
    }
    c.li(10, 0)?;
    c.li(11, 0)?;
    for (reg, offset) in [(12, 88), (13, 96), (14, 112)] {
        c.immediate(3, 3, reg, 2, offset)?;
    }
    c.constant(15, 2051)?;
    c.addi(16, 2, 0)?;
    c.li(17, 36)?;
    call(c, record, PREFIXED)?;
    c.hash_jump(Done)?;
    c.label(HashFailed);
    c.li(10, 1)?;
    c.label(Done);
    c.immediate(3, 3, 1, 2, 120)?;
    c.addi(2, 2, 128)?;
    c.exact(0x8067)
}

// Only the first 128-byte block has prefix bytes. The remaining
// LOAD_TRANSACTION offset advances by the bytes already read from the tail.
pub(super) fn fill(c: &mut Decoder<'_>) -> Result<(), CheckerError> {
    use Label::*;
    c.li(7, 0)?;
    c.immediate(3, 3, 5, 2, 344)?;
    c.immediate(3, 3, 6, 2, 400)?;
    c.branch(7, 5, 6, Cache(7))?;
    c.immediate(3, 3, 28, 2, 392)?;
    c.addi(30, 2, 192)?;
    c.label(Cache(6));
    c.branch(7, 7, 6, Cache(7))?;
    c.add(31, 28, 7)?;
    c.immediate(3, 4, 31, 31, 0)?;
    c.add(29, 30, 7)?;
    c.hash_store(31, 29, 0, true)?;
    c.addi(7, 7, 1)?;
    c.hash_jump(Cache(6))?;
    c.label(Cache(7));
    c.immediate(3, 3, 5, 2, 352)?;
    c.sub(5, 5, 7)?;
    c.branch(0, 5, 0, Ready)?;
    c.hash_store(5, 2, 408, false)?;
    c.hash_store(5, 2, 376, false)?;
    c.addi(10, 2, 192)?;
    c.add(10, 10, 7)?;
    c.addi(11, 2, 376)?;
    c.immediate(3, 3, 12, 2, 320)?;
    c.immediate(3, 3, 5, 2, 344)?;
    c.add(5, 5, 7)?;
    c.immediate(3, 3, 6, 2, 400)?;
    c.sub(5, 5, 6)?;
    c.add(12, 12, 5)
}
