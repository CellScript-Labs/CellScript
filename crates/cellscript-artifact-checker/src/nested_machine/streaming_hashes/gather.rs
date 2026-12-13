//! Machine contracts for the transaction gather wrapper and segmented block
//! reader. Only the wrapper can supply descriptors in this proof. Its table
//! holds at most 258 records of 24 bytes at offset 128 in a 6320-byte frame.
//! The framed wrapper has at most 66 descriptors in 1712 bytes.
//! Only kinds 0 (bounded prefix, suffix or length word) and 1 (transaction or witness) are produced here.
//! The common reader is checked in full, including its other dispatch arms.
use super::*;
use Label::*;

fn descriptor(c: &mut Decoder<'_>, capacity: u32) -> Result<(), CheckerError> {
    c.immediate(3, 3, 28, 2, 104)?;
    c.li(29, capacity)?;
    c.branch(7, 28, 29, HashFailed)?;
    c.li(29, 24)?;
    c.register(0, 1, 29, 28, 29)?;
    c.add(29, 2, 29)?;
    c.addi(29, 29, 128)?;
    for (reg, offset) in [(5, 0), (6, 8), (7, 16)] {
        c.hash_store(reg, 29, offset, false)?;
    }
    c.addi(28, 28, 1)?;
    c.hash_store(28, 2, 104, false)?;
    c.immediate(3, 3, 30, 2, 112)?;
    c.add(31, 30, 6)?;
    c.branch(6, 31, 30, HashFailed)?;
    c.hash_store(31, 2, 112, false)
}

fn local_bytes(c: &mut Decoder<'_>, slot: i32, capacity: u32) -> Result<(), CheckerError> {
    c.immediate(3, 3, 5, 2, slot)?;
    c.immediate(3, 3, 6, 5, -8)?;
    c.li(7, 256)?;
    c.branch(6, 7, 6, HashFailed)?;
    c.li(7, 0)?;
    descriptor(c, capacity)
}

pub(super) fn wrapper(c: &mut Decoder<'_>, record: &VerifiedLoweringRecord, owner: &str) -> Result<(), CheckerError> {
    let select = owner == SELECT;
    let framed = owner == FRAMED;
    let personalized = matches!(owner, PERSONALIZED | FRAMED);
    let capacity = if framed { 66 } else { 258 };
    if framed {
        c.addi(2, 2, -1712)?;
    } else {
        c.constant(31, (-6320_i64) as u64)?;
        c.add(2, 2, 31)?;
    }
    for i in 0..7 {
        c.hash_store(10 + i, 2, i * 8, false)?;
    }
    c.hash_store(1, 2, 56, false)?;
    if select {
        decode_source(c, 2074)?;
        c.hash_store(6, 2, 64, false)?;
        c.hash_store(7, 2, 72, false)?;
        c.constant(5, 2074)?;
    } else {
        c.hash_store(0, 2, 64, false)?;
        c.hash_store(0, 2, 72, false)?;
        c.constant(5, 2051)?;
    }
    c.hash_store(5, 2, 80, false)?;
    c.hash_store(0, 2, 88, false)?;
    c.addi(10, 2, 96)?;
    c.addi(11, 2, 88)?;
    c.li(12, 0)?;
    for (reg, offset) in [(13, 64), (14, 72), (17, 80)] {
        c.immediate(3, 3, reg, 2, offset)?;
    }
    c.exact(0x73)?;
    c.branch(1, 10, 0, HashFailed)?;
    c.immediate(3, 3, 5, 2, 88)?;
    c.hash_store(5, 2, 96, false)?;
    for slot in [104, 112, 120] {
        c.hash_store(0, 2, slot, false)?;
    }
    if select {
        selection(c, capacity)?;
    } else {
        spans(c, capacity, framed)?;
    }
    if personalized {
        // The first two saved pointers are dead. Check every instruction
        // of the bounded copy into these two freshly cleared words.
        c.immediate(3, 3, 5, 2, 32)?;
        c.immediate(3, 3, 6, 5, -8)?;
        c.li(7, 16)?;
        c.branch(6, 7, 6, HashFailed)?;
        c.hash_store(0, 2, 0, false)?;
        c.hash_store(0, 2, 8, false)?;
        c.addi(7, 2, 0)?;
        c.label(Cache(20));
        c.branch(0, 6, 0, Cache(21))?;
        c.immediate(3, 4, 28, 5, 0)?;
        c.hash_store(28, 7, 0, true)?;
        c.addi(5, 5, 1)?;
        c.addi(7, 7, 1)?;
        c.addi(6, 6, -1)?;
        c.hash_jump(Cache(20))?;
        c.label(Cache(21));
        c.addi(17, 2, 0)?;
    }
    c.addi(10, 2, 128)?;
    for (reg, offset) in [
        (11, 104),
        (12, 64),
        (13, 72),
        (14, 80),
        (
            15,
            if framed || select {
                48
            } else if personalized {
                40
            } else {
                32
            },
        ),
        (16, 112),
    ] {
        c.immediate(3, 3, reg, 2, offset)?;
    }
    call(c, record, if personalized { PERSONALIZED_SEGMENTS } else { SEGMENTS })?;
    c.hash_jump(Done)?;
    c.label(Invalid);
    c.li(10, 44)?;
    c.hash_jump(Done)?;
    c.label(HashFailed);
    c.li(10, 1)?;
    c.label(Done);
    c.immediate(3, 3, 1, 2, 56)?;
    if framed {
        c.addi(2, 2, 1712)?;
    } else {
        c.constant(31, 6320)?;
        c.add(2, 2, 31)?;
    }
    c.exact(0x8067)
}

fn spans(c: &mut Decoder<'_>, capacity: u32, framed: bool) -> Result<(), CheckerError> {
    local_bytes(c, 16, capacity)?;
    // The two word vectors use the same element count, at most 256 / 8.
    c.immediate(3, 3, 5, 2, 0)?;
    c.immediate(3, 3, 6, 5, -8)?;
    c.li(7, 32)?;
    c.branch(6, 7, 6, HashFailed)?;
    c.hash_store(6, 2, 88, false)?;
    c.immediate(3, 3, 7, 2, 8)?;
    c.immediate(3, 3, 7, 7, -8)?;
    c.branch(1, 6, 7, HashFailed)?;
    c.label(Item);
    c.immediate(3, 3, 5, 2, 120)?;
    c.immediate(3, 3, 6, 2, 88)?;
    c.branch(7, 5, 6, EndReady)?;
    c.immediate(0x13, 1, 5, 5, 3)?;
    c.immediate(3, 3, 6, 2, 8)?;
    c.add(6, 6, 5)?;
    if framed {
        // Consume one nonzero tag per read. The only local address
        // admitted here is the current element of the length vector.
        c.immediate(3, 3, 7, 2, 40)?;
        c.immediate(0x13, 7, 28, 7, 3)?;
        c.branch(0, 28, 0, HashFailed)?;
        c.immediate(0x13, 5, 7, 7, 2)?;
        c.hash_store(7, 2, 40, false)?;
        c.addi(28, 28, -1)?;
        c.branch(0, 28, 0, Cache(22))?;
        c.addi(5, 6, 0)?;
        c.immediate(0x13, 1, 6, 28, 2)?;
        c.li(7, 0)?;
        descriptor(c, capacity)?;
        c.addi(6, 5, 0)?;
        c.immediate(3, 3, 5, 2, 120)?;
        c.immediate(0x13, 1, 5, 5, 3)?;
        c.label(Cache(22));
    }
    c.immediate(3, 3, 6, 6, 0)?;
    if framed {
        c.immediate(0x13, 5, 7, 6, 32)?;
        c.branch(1, 7, 0, HashFailed)?;
    }
    c.immediate(3, 3, 7, 2, 0)?;
    c.add(5, 5, 7)?;
    c.immediate(3, 3, 5, 5, 0)?;
    // Offset <= total and length <= total - offset avoid an unchecked sum.
    c.immediate(3, 3, 7, 2, 96)?;
    c.branch(6, 7, 5, HashFailed)?;
    c.sub(7, 7, 5)?;
    c.branch(6, 7, 6, HashFailed)?;
    c.li(7, 1)?;
    descriptor(c, capacity)?;
    c.immediate(3, 3, 5, 2, 120)?;
    c.addi(5, 5, 1)?;
    c.hash_store(5, 2, 120, false)?;
    c.hash_jump(Item)?;
    c.label(EndReady);
    if framed {
        c.immediate(3, 3, 7, 2, 40)?;
        c.branch(1, 7, 0, HashFailed)?;
    }
    local_bytes(c, 24, capacity)?;
    Ok(())
}

fn checked_read(c: &mut Decoder<'_>) -> Result<(), CheckerError> {
    c.immediate(3, 3, 17, 2, 384)?;
    c.exact(0x73)?;
    c.branch(1, 10, 0, HashFailed)?;
    c.immediate(3, 3, 5, 2, 376)?;
    c.immediate(3, 3, 6, 2, 424)?;
    c.branch(6, 5, 6, HashFailed)?;
    c.hash_jump(HashCopied)
}

pub(super) fn fill_block(c: &mut Decoder<'_>) -> Result<(), CheckerError> {
    // Each iteration advances by min(chunk - filled, length - offset)
    // or skips an exhausted descriptor. The shared core bounds chunk by 128.
    c.hash_store(0, 2, 408, false)?;
    c.label(Item);
    c.immediate(3, 3, 5, 2, 408)?;
    c.immediate(3, 3, 6, 2, 352)?;
    c.branch(0, 5, 6, Ready)?;
    c.sub(6, 6, 5)?;
    c.immediate(3, 3, 7, 2, 392)?;
    c.immediate(3, 3, 28, 2, 416)?;
    c.branch(7, 7, 28, HashFailed)?;
    c.li(28, 24)?;
    c.register(0, 1, 7, 7, 28)?;
    c.immediate(3, 3, 28, 2, 320)?;
    c.add(7, 7, 28)?;
    c.immediate(3, 3, 28, 7, 8)?;
    c.immediate(3, 3, 29, 2, 400)?;
    c.branch(0, 28, 29, EndReady)?;
    c.branch(6, 28, 29, HashFailed)?;
    c.sub(28, 28, 29)?;
    c.branch(7, 28, 6, GatherAmount)?;
    c.addi(6, 28, 0)?;
    c.label(GatherAmount);
    c.hash_store(6, 2, 424, false)?;
    c.hash_store(6, 2, 376, false)?;
    c.immediate(3, 3, 28, 7, 0)?;
    c.add(28, 28, 29)?;
    c.immediate(3, 3, 29, 7, 16)?;
    c.branch(0, 29, 0, GatherMemory)?;
    c.li(30, 1)?;
    c.branch(0, 29, 30, GatherTransaction)?;
    c.li(30, 2)?;
    c.branch(0, 29, 30, GatherZero)?;
    c.li(30, 3)?;
    c.branch(7, 29, 30, GatherWitness)?;
    c.hash_jump(HashFailed)?;
    c.label(GatherTransaction);
    c.addi(10, 2, 192)?;
    c.add(10, 10, 5)?;
    c.addi(11, 2, 376)?;
    c.addi(12, 28, 0)?;
    c.immediate(3, 3, 13, 2, 360)?;
    c.immediate(3, 3, 14, 2, 368)?;
    checked_read(c)?;
    c.label(GatherZero);
    c.hash_jump(HashCopied)?;
    c.label(GatherWitness);
    c.addi(29, 29, -3)?;
    c.immediate(0x13, 7, 30, 29, 1)?;
    c.immediate(0x13, 5, 29, 29, 1)?;
    c.li(31, 1)?;
    c.branch(0, 30, 0, GatherSource)?;
    c.constant(31, 0x0100_0000_0000_0001)?;
    c.label(GatherSource);
    c.addi(10, 2, 192)?;
    c.immediate(3, 3, 5, 2, 408)?;
    c.add(10, 10, 5)?;
    c.addi(11, 2, 376)?;
    c.addi(12, 28, 0)?;
    c.addi(13, 29, 0)?;
    c.addi(14, 31, 0)?;
    checked_read(c)?;
    c.label(GatherMemory);
    c.addi(7, 2, 192)?;
    c.add(7, 7, 5)?;
    c.label(HashCopy);
    c.branch(0, 6, 0, HashCopied)?;
    c.immediate(3, 4, 29, 28, 0)?;
    c.hash_store(29, 7, 0, true)?;
    c.addi(7, 7, 1)?;
    c.addi(28, 28, 1)?;
    c.addi(6, 6, -1)?;
    c.hash_jump(HashCopy)?;
    c.label(HashCopied);
    c.immediate(3, 3, 5, 2, 424)?;
    for slot in [408, 400] {
        c.immediate(3, 3, 6, 2, slot)?;
        c.add(6, 6, 5)?;
        c.hash_store(6, 2, slot as u32, false)?;
    }
    c.hash_jump(Item)?;
    c.label(EndReady);
    c.immediate(3, 3, 5, 2, 392)?;
    c.addi(5, 5, 1)?;
    c.hash_store(5, 2, 392, false)?;
    c.hash_store(0, 2, 400, false)?;
    c.hash_jump(Item)?;
    c.label(HashFailed);
    c.immediate(3, 3, 1, 2, 440)?;
    c.addi(2, 2, 448)?;
    c.li(10, 1)?;
    c.exact(0x8067)?;
    c.label(Ready);
    Ok(())
}

// The mask contains up to 256 zero/one bytes. Check the complete extent
// before multiplication, including chunks excluded by the mask.
fn selection(c: &mut Decoder<'_>, capacity: u32) -> Result<(), CheckerError> {
    local_bytes(c, 32, capacity)?;
    c.immediate(3, 3, 5, 2, 24)?;
    c.immediate(3, 3, 6, 5, -8)?;
    c.li(7, 256)?;
    c.branch(6, 7, 6, HashFailed)?;
    c.hash_store(6, 2, 88, false)?;
    c.immediate(3, 3, 7, 2, 96)?;
    c.immediate(3, 3, 28, 2, 8)?;
    c.branch(6, 7, 28, HashFailed)?;
    c.sub(7, 7, 28)?;
    c.branch(0, 6, 0, Item)?;
    c.register(5, 1, 7, 7, 6)?;
    c.immediate(3, 3, 28, 2, 16)?;
    c.branch(6, 7, 28, HashFailed)?;
    c.label(Item);
    c.immediate(3, 3, 5, 2, 120)?;
    c.immediate(3, 3, 6, 2, 88)?;
    c.branch(7, 5, 6, EndReady)?;
    c.immediate(3, 3, 7, 2, 24)?;
    c.add(7, 7, 5)?;
    c.immediate(3, 4, 7, 7, 0)?;
    c.li(28, 1)?;
    c.branch(6, 28, 7, HashFailed)?;
    c.branch(0, 7, 0, Cache(23))?;
    c.immediate(3, 3, 6, 2, 16)?;
    c.register(0, 1, 5, 5, 6)?;
    c.immediate(3, 3, 7, 2, 8)?;
    c.add(5, 5, 7)?;
    c.li(7, 1)?;
    descriptor(c, capacity)?;
    c.label(Cache(23));
    c.immediate(3, 3, 5, 2, 120)?;
    c.addi(5, 5, 1)?;
    c.hash_store(5, 2, 120, false)?;
    c.hash_jump(Item)?;
    c.label(EndReady);
    local_bytes(c, 40, capacity)
}
