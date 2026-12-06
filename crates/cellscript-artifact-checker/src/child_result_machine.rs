//! Independent decoder for the exact CellDep, single-word result transport.

use crate::cell_selection::machine::cursor::Cursor;
use crate::{hex_encode, CheckerError, CheckerRejectionCode, MachineRange, ParsedElf, TypedSemanticConstant, VerifiedLoweringRecord};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const OWNER: &str = "runtime:__ckb_spawn_read_cell_dep_u64";
const SYMBOL: &str = "__ckb_spawn_read_cell_dep_u64";
pub(crate) const CHILD_WORD_HELPERS: &[&str] = &["runtime:__ckb_inherited_fd", "runtime:__ckb_pipe_write", "runtime:__ckb_close"];

fn invalid(message: impl Into<String>) -> CheckerError {
    CheckerError::new(CheckerRejectionCode::V2420TypedMachineBindingInvalid, format!("child u64 result: {}", message.into()))
}

fn syscall(c: &mut Cursor<'_>, number: u64) -> Result<(), CheckerError> {
    c.constant(17, number)?;
    c.syscall()
}

// These source helpers may execute while the caller owns live Cell views.
// Prove the whole body, including caller isolation and the exact syscall
// widths. Arbitrary returning ecalls still fail lifetime verification.
pub(crate) fn validate_child_word_helper(
    record: &VerifiedLoweringRecord,
    helper: &crate::LoweringEntry,
    words: &BTreeMap<u64, u32>,
    targets: &BTreeMap<u64, u64>,
    abort: Option<u64>,
) -> Result<(), CheckerError> {
    let (start, end) = extent(record, helper)?;
    if targets.iter().any(|(&source, &target)| start < target && target < end && !(start..end).contains(&source)) {
        return Err(invalid("external control flow enters a partial child IPC helper"));
    }
    let mut c = Cursor::new(start, end, words, targets);
    if !record.target_profile.starts_with("ckb") {
        return abort_transport(&mut c, abort);
    }
    let done = c.label();
    match helper.id.as_str() {
        "runtime:__ckb_inherited_fd" => {
            let failed = c.label();
            c.stack_adjust(-544)?;
            c.stack_store(1, 536)?;
            c.stack_store(10, 0)?;
            c.constant(5, 64)?;
            c.stack_store(5, 8)?;
            c.addi(10, 2, 16)?;
            c.addi(11, 2, 8)?;
            syscall(&mut c, 2607)?;
            c.branch(1, 10, 0, failed)?;
            c.stack_load(5, 8)?;
            c.stack_load(6, 0)?;
            c.branch(7, 6, 5, failed)?;
            c.constant(7, 64)?;
            c.branch(7, 6, 7, failed)?;
            c.immediate(0x13, 1, 6, 6, 3)?;
            c.addi(7, 2, 16)?;
            c.add(7, 7, 6)?;
            c.load(10, 7, 0, false)?;
            c.jump(done)?;
            c.bind(failed)?;
            abort_transport_jump(&mut c, abort)?;
            c.bind(done)?;
            c.stack_load(1, 536)?;
            c.stack_adjust(544)?;
        }
        "runtime:__ckb_pipe_write" => {
            c.stack_adjust(-32)?;
            c.stack_store(1, 24)?;
            c.stack_store(11, 8)?;
            c.constant(5, 8)?;
            c.stack_store(5, 16)?;
            c.addi(11, 2, 8)?;
            c.addi(12, 2, 16)?;
            syscall(&mut c, 2605)?;
            c.branch(0, 10, 0, done)?;
            c.constant(10, 1)?;
            c.bind(done)?;
            c.stack_load(1, 24)?;
            c.stack_adjust(32)?;
        }
        "runtime:__ckb_close" => {
            syscall(&mut c, 2608)?;
            c.branch(0, 10, 0, done)?;
            c.constant(10, 1)?;
            c.bind(done)?;
        }
        _ => return Err(invalid("unknown child IPC helper")),
    }
    c.exact(0x8067)?;
    c.finish()
}

fn extent(record: &VerifiedLoweringRecord, helper: &crate::LoweringEntry) -> Result<(u64, u64), CheckerError> {
    let mut blocks = record.blocks.iter().filter(|block| block.owner_entry == helper.id).collect::<Vec<_>>();
    blocks.sort_by_key(|block| block.range.start);
    let first = blocks.first().ok_or_else(|| invalid("empty transport body"))?;
    if first.id != helper.entry_block || blocks.windows(2).any(|pair| pair[0].range.end != pair[1].range.start) {
        return Err(invalid("transport ownership differs"));
    }
    Ok((first.range.start, blocks.last().unwrap_or(first).range.end))
}

fn abort_transport_jump(c: &mut Cursor<'_>, abort: Option<u64>) -> Result<(), CheckerError> {
    c.constant(10, 1)?;
    let target = c.target(abort.ok_or_else(|| invalid("missing verified abort sink"))?);
    c.jump(target)
}

fn abort_transport(c: &mut Cursor<'_>, abort: Option<u64>) -> Result<(), CheckerError> {
    abort_transport_jump(c, abort)?;
    c.finish()
}

fn body(c: &mut Cursor<'_>, spawn: u64, abort: u64) -> Result<(), CheckerError> {
    let failure = c.label();
    let compare = c.label();
    let eof = c.label();
    c.stack_adjust(-112)?;
    c.stack_store(1, 104)?;
    c.stack_store(10, 0)?;
    c.stack_store(11, 8)?;

    // Authenticate the same CellDep index later passed to SPAWN. Exact size
    // and all 32 bytes of DATA_HASH are checked before creating the pipe.
    c.constant(5, 32)?;
    c.stack_store(5, 40)?;
    c.addi(10, 2, 64)?;
    c.addi(11, 2, 40)?;
    c.constant(12, 0)?;
    c.stack_load(13, 0)?;
    c.constant(14, 3)?;
    c.constant(15, 1)?;
    syscall(c, 2081)?;
    c.branch(1, 10, 0, failure)?;
    c.stack_load(5, 40)?;
    c.constant(6, 32)?;
    c.branch(1, 5, 6, failure)?;
    c.addi(7, 2, 64)?;
    c.stack_load(28, 8)?;
    c.bind(compare)?;
    c.load(29, 7, 0, true)?;
    c.load(30, 28, 0, true)?;
    c.branch(1, 29, 30, failure)?;
    c.addi(7, 7, 1)?;
    c.addi(28, 28, 1)?;
    c.addi(6, 6, -1)?;
    c.branch(1, 6, 0, compare)?;

    c.addi(10, 2, 16)?;
    syscall(c, 2604)?;
    c.branch(1, 10, 0, failure)?;
    c.stack_load(10, 0)?;
    c.stack_load(11, 24)?;
    c.call(spawn)?;
    c.branch(1, 10, 0, failure)?;
    c.stack_store(11, 32)?;

    c.constant(5, 8)?;
    c.stack_store(5, 40)?;
    c.stack_load(10, 16)?;
    c.addi(11, 2, 48)?;
    c.addi(12, 2, 40)?;
    syscall(c, 2606)?;
    c.branch(1, 10, 0, failure)?;
    c.stack_load(5, 40)?;
    c.constant(6, 8)?;
    c.branch(1, 5, 6, failure)?;

    c.constant(5, 1)?;
    c.stack_store(5, 40)?;
    c.stack_load(10, 16)?;
    c.addi(11, 2, 56)?;
    c.addi(12, 2, 40)?;
    syscall(c, 2606)?;
    c.constant(5, 7)?;
    c.branch(0, 10, 5, eof)?;
    c.branch(1, 10, 0, failure)?;
    c.stack_load(5, 40)?;
    c.branch(1, 5, 0, failure)?;
    c.bind(eof)?;

    c.stack_load(10, 16)?;
    syscall(c, 2608)?;
    c.branch(1, 10, 0, failure)?;
    c.stack_store(0, 56)?;
    c.stack_load(10, 32)?;
    c.addi(11, 2, 56)?;
    syscall(c, 2602)?;
    c.branch(1, 10, 0, failure)?;
    c.load(5, 2, 56, true)?;
    c.branch(1, 5, 0, failure)?;
    c.stack_load(10, 48)?;
    c.stack_load(1, 104)?;
    c.stack_adjust(112)?;
    c.exact(0x8067)?;
    c.bind(failure)?;
    c.constant(10, 1)?;
    let abort = c.target(abort);
    c.jump(abort)?;
    c.finish()
}

fn hash_at_call<'a>(
    address: u64,
    words: &BTreeMap<u64, u32>,
    incoming: &BTreeSet<u64>,
    elf: &ParsedElf,
    artifact: &'a [u8],
) -> Option<&'a [u8]> {
    let call = *words.get(&address)?;
    let start = if call & 0xfff == 0xef {
        address
    } else if call & 0xfffff == 0x080e7 && words.get(&address.checked_sub(4)?)? & 0xfff == 0x097 {
        address.checked_sub(4)?
    } else {
        return None;
    };
    let hi_pc = start.checked_sub(8)?;
    let hi = *words.get(&hi_pc)?;
    let lo = *words.get(&(hi_pc + 4))?;
    if hi & 0xfff != 0x597 || lo & 0xfffff != 0x58593 || incoming.range((hi_pc + 4)..=address).next().is_some() {
        return None;
    }
    let upper = i64::from((hi & 0xfffff000) as i32);
    let lower = i64::from((lo as i32) >> 20);
    let start = hi_pc.checked_add_signed(upper + lower)?;
    let range = MachineRange { start, end: start.checked_add(32)? };
    if !elf.rodata.range().contains_range(range) {
        return None;
    }
    elf.bytes_for_range(artifact, range).ok()
}

pub(crate) fn validate(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    artifact: &[u8],
    sink: Option<&str>,
) -> Result<(), CheckerError> {
    let mut expected = BTreeMap::<(&str, u32), Vec<&str>>::new();
    for entry in &record.typed_semantics.entries {
        for block in &entry.blocks {
            for operation in &block.operations {
                if !operation.call.as_ref().is_some_and(|call| call.contract == "versioned-runtime-helper" && call.target == SYMBOL) {
                    continue;
                }
                let [_, hash] = operation.operands.as_slice() else { return Err(invalid("missing pinned hash")) };
                let Some(TypedSemanticConstant::Hash(hash)) = &hash.constant else { return Err(invalid("hash is not a literal")) };
                expected.entry((&entry.id, block.id)).or_default().push(hash);
            }
        }
    }
    let helper = record.entries.iter().find(|entry| entry.id == OWNER);
    if helper.is_none() && expected.is_empty() {
        return Ok(());
    }
    let helper = helper.ok_or_else(|| invalid("missing transport body"))?;
    let abort = sink
        .and_then(|id| record.blocks.iter().find(|block| block.id == id))
        .map(|block| block.range.start)
        .ok_or_else(|| invalid("missing verified abort sink"))?;
    let (start, end) = extent(record, helper)?;
    let words = elf.instructions.iter().map(|word| (word.address, word.word)).collect::<BTreeMap<_, _>>();
    let targets = elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect::<BTreeMap<_, _>>();
    let mut cursor = Cursor::new(start, end, &words, &targets);
    if record.target_profile.starts_with("ckb") {
        let spawn = record
            .entries
            .iter()
            .find(|entry| entry.id == "runtime:__ckb_spawn_with_fd1")
            .and_then(|entry| record.blocks.iter().find(|block| block.id == entry.entry_block))
            .ok_or_else(|| invalid("missing exact single-FD spawn"))?;
        body(&mut cursor, spawn.range.start, abort).map_err(|error| invalid(error.message))?;
    } else {
        abort_transport(&mut cursor, Some(abort))?;
    }

    let owners = record.blocks.iter().map(|block| (block.range.start, block)).collect::<BTreeMap<_, _>>();
    let mut anchors = BTreeMap::<&str, BTreeMap<u64, u32>>::new();
    for block in &record.blocks {
        if let Some(id) = block.lowering_block_id {
            anchors.entry(&block.owner_entry).or_default().insert(block.range.start, id);
        }
    }
    let mut calls = BTreeMap::<(&str, u32), Vec<u64>>::new();
    for edge in &elf.control_flow {
        if start < edge.target && edge.target < end && !(start..end).contains(&edge.address) {
            return Err(invalid("control flow enters the transport after an identity or status check"));
        }
        if edge.target != start {
            continue;
        }
        let owner = owners
            .range(..=edge.address)
            .next_back()
            .map(|(_, block)| *block)
            .filter(|block| block.range.contains(edge.address))
            .ok_or_else(|| invalid("transport call has no owner"))?;
        let block = anchors
            .get(owner.owner_entry.as_str())
            .and_then(|blocks| blocks.range(..=edge.address).next_back())
            .map(|(_, id)| *id)
            .ok_or_else(|| invalid("transport call has no typed block"))?;
        calls.entry((&owner.owner_entry, block)).or_default().push(edge.address);
    }
    let incoming = targets.values().copied().collect::<BTreeSet<_>>();
    for (block, hashes) in expected {
        let mut addresses = calls.remove(&block).unwrap_or_default();
        addresses.sort_unstable();
        if hashes.len() != addresses.len() {
            return Err(invalid("typed transport calls differ from the machine calls"));
        }
        for (hash, address) in hashes.into_iter().zip(addresses) {
            if !hash_at_call(address, &words, &incoming, elf, artifact).is_some_and(|bytes| hex_encode(bytes) == hash) {
                return Err(invalid("machine call does not pass its pinned hash from read-only bytes"));
            }
        }
    }
    if !calls.is_empty() {
        return Err(invalid("transport call has no typed contract"));
    }
    Ok(())
}
