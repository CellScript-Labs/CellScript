//! Independent decoder for exact CellDep child results and fixed-byte writes.

use crate::cell_selection::machine::cursor::Cursor;
use crate::runtime_contract::MAX_CHILD_RESULT_BYTES;
use crate::{
    hex_encode, CheckerError, CheckerRejectionCode, MachineRange, ParsedElf, TypedSemanticConstant, TypedSemanticOperation,
    VerifiedLoweringRecord,
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const OWNER: &str = "runtime:__ckb_spawn_read_cell_dep_u64";
const SYMBOL: &str = "__ckb_spawn_read_cell_dep_u64";
pub(crate) const BYTES_OWNER: &str = "runtime:__ckb_spawn_read_cell_dep_bytes";
pub(crate) const BYTES_SYMBOL: &str = "__ckb_spawn_read_cell_dep_bytes";
pub(crate) const WRITE_OWNER: &str = "runtime:__ckb_pipe_write_bytes";
const WRITE_SYMBOL: &str = "__ckb_pipe_write_bytes";
pub(crate) const CHILD_WORD_HELPERS: &[&str] =
    &["runtime:__ckb_inherited_fd", "runtime:__ckb_pipe_write", "runtime:__ckb_close", "runtime:__ckb_wait"];

fn invalid(message: impl Into<String>) -> CheckerError {
    CheckerError::new(CheckerRejectionCode::V2420TypedMachineBindingInvalid, format!("child result transport: {}", message.into()))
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
            let failed = c.label();
            c.stack_adjust(-32)?;
            c.stack_store(1, 24)?;
            c.stack_store(11, 8)?;
            c.constant(5, 8)?;
            c.stack_store(5, 16)?;
            c.addi(11, 2, 8)?;
            c.addi(12, 2, 16)?;
            syscall(&mut c, 2605)?;
            // WRITE reports the delivered count through the length slot. The
            // word is delivered only when all 8 bytes were written: a short
            // write leaves the reader waiting for the rest, so it fails.
            c.branch(1, 10, 0, failed)?;
            c.stack_load(5, 16)?;
            c.constant(6, 8)?;
            c.branch(1, 5, 6, failed)?;
            c.jump(done)?;
            c.bind(failed)?;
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
        "runtime:__ckb_wait" => {
            let failed = c.label();
            let exit_ok = c.label();
            c.stack_adjust(-16)?;
            c.stack_store(1, 8)?;
            c.stack_store(0, 0)?;
            c.addi(11, 2, 0)?;
            syscall(&mut c, 2602)?;
            c.branch(1, 10, 0, failed)?;
            c.load(5, 2, 0, true)?;
            c.branch(0, 5, 0, exit_ok)?;
            c.addi(10, 5, 0)?;
            c.jump(done)?;
            c.bind(failed)?;
            c.constant(10, 1)?;
            c.jump(done)?;
            c.bind(exit_ok)?;
            c.constant(10, 0)?;
            c.bind(done)?;
            c.stack_load(1, 8)?;
            c.stack_adjust(16)?;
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

fn body(c: &mut Cursor<'_>, spawn: u64, abort: u64, bytes: bool) -> Result<(), CheckerError> {
    let failure = c.label();
    let compare = c.label();
    let eof = c.label();
    c.stack_adjust(-112)?;
    c.stack_store(1, 104)?;
    c.stack_store(10, 0)?;
    c.stack_store(11, 8)?;
    if bytes {
        c.branch(0, 13, 0, failure)?;
        c.constant(5, MAX_CHILD_RESULT_BYTES)?;
        c.branch(6, 5, 13, failure)?;
        c.stack_store(12, 48)?;
        c.stack_store(13, 96)?;
    }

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

    if bytes {
        let fill = c.label();
        c.bind(fill)?;
        c.stack_load(5, 96)?;
        c.stack_store(5, 40)?;
        c.stack_load(10, 16)?;
        c.stack_load(11, 48)?;
        c.addi(12, 2, 40)?;
        syscall(c, 2606)?;
        c.branch(1, 10, 0, failure)?;
        c.stack_load(5, 40)?;
        c.stack_load(6, 96)?;
        c.branch(0, 5, 0, failure)?;
        c.branch(6, 6, 5, failure)?;
        c.stack_load(7, 48)?;
        c.add(7, 7, 5)?;
        c.stack_store(7, 48)?;
        c.sub(6, 6, 5)?;
        c.stack_store(6, 96)?;
        c.branch(1, 6, 0, fill)?;
    } else {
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
    }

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
    if bytes {
        c.constant(10, 0)?;
    } else {
        c.stack_load(10, 48)?;
    }
    c.stack_load(1, 104)?;
    c.stack_adjust(112)?;
    c.exact(0x8067)?;
    c.bind(failure)?;
    c.constant(10, 1)?;
    let abort = c.target(abort);
    c.jump(abort)?;
    c.finish()
}

fn write_body(c: &mut Cursor<'_>) -> Result<(), CheckerError> {
    let failure = c.label();
    let done = c.label();
    c.stack_adjust(-16)?;
    c.branch(0, 12, 0, failure)?;
    c.constant(5, MAX_CHILD_RESULT_BYTES)?;
    c.branch(6, 5, 12, failure)?;
    c.stack_store(12, 0)?;
    c.stack_store(12, 8)?;
    c.addi(12, 2, 8)?;
    syscall(c, 2605)?;
    c.branch(1, 10, 0, failure)?;
    c.stack_load(5, 0)?;
    c.stack_load(6, 8)?;
    c.branch(0, 5, 6, done)?;
    c.bind(failure)?;
    c.constant(10, 1)?;
    c.bind(done)?;
    c.stack_adjust(16)?;
    c.exact(0x8067)?;
    c.finish()
}

fn hash_at_call<'a>(
    address: u64,
    words: &BTreeMap<u64, u32>,
    incoming: &BTreeSet<u64>,
    elf: &ParsedElf,
    artifact: &'a [u8],
) -> Option<&'a [u8]> {
    let hi_pc = call_start(address, words)?.checked_sub(8)?;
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

fn call_start(address: u64, words: &BTreeMap<u64, u32>) -> Option<u64> {
    let call = *words.get(&address)?;
    if call & 0xfff == 0xef {
        Some(address)
    } else if call & 0xfffff == 0x080e7 && words.get(&address.checked_sub(4)?)? & 0xfff == 0x097 {
        address.checked_sub(4)
    } else {
        None
    }
}

pub(crate) fn byte_result_width(operation: &TypedSemanticOperation) -> Option<u64> {
    let [index, hash, width] = operation.operands.as_slice() else { return None };
    let TypedSemanticConstant::U64(value) = width.constant.as_ref()? else { return None };
    let bytes: u64 = value.parse().ok()?;
    let call = operation.call.as_ref()?;
    (index.ty == "u64"
        && hash.ty == "hash"
        && hash.local.is_none()
        && matches!(hash.constant, Some(TypedSemanticConstant::Hash(_)))
        && width.ty == "u64"
        && width.local.is_none()
        && operation.destinations.len() == 1
        && fixed_bytes_width(&call.return_type) == Some(bytes))
    .then_some(bytes)
}

fn fixed_bytes_width(ty: &str) -> Option<u64> {
    let width = ty.strip_prefix("[u8;")?.strip_suffix(']')?.trim().parse::<u64>().ok()?;
    (1..=MAX_CHILD_RESULT_BYTES).contains(&width).then_some(width)
}

#[derive(Clone, Debug)]
pub(crate) struct ByteCall {
    pub owner: String,
    pub width: i64,
    result: Option<ByteResult>,
    next_target: Option<u64>,
}

pub(crate) fn logical_calls(
    calls: &BTreeMap<u64, ByteCall>,
    actual_addresses: &BTreeMap<u64, u64>,
) -> Result<BTreeMap<u64, ByteCall>, CheckerError> {
    let logical_addresses = actual_addresses.iter().map(|(&logical, &actual)| (actual, logical)).collect::<BTreeMap<_, _>>();
    let relocate = |address: u64| {
        logical_addresses.get(&address).copied().ok_or_else(|| invalid("child transport address is outside the normalized machine"))
    };
    calls
        .iter()
        .map(|(&address, call)| {
            let mut call = call.clone();
            call.next_target = call.next_target.map(relocate).transpose()?;
            Ok((relocate(address)?, call))
        })
        .collect()
}

#[derive(Clone, Copy, Debug)]
struct ByteResult {
    slot: u32,
    scalar_end: u32,
}

impl ByteCall {
    pub(crate) fn validate_publication(
        &self,
        call: u64,
        output: i64,
        frame: i64,
        words: &BTreeMap<u64, u32>,
        targets: &BTreeMap<u64, u64>,
    ) -> Result<(), CheckerError> {
        let result = self.result.ok_or_else(|| invalid("missing typed result destination"))?;
        let output = u32::try_from(output)
            .ok()
            .filter(|output| *output >= result.scalar_end && output.is_multiple_of(8))
            .ok_or_else(|| invalid("child result overlaps the caller local slots or violates alignment"))?;
        if i64::from(result.slot) + 8 > frame - 16 {
            return Err(invalid("child result publication leaves the caller frame"));
        }
        let start = call + 4;
        let mut cursor = Cursor::new(start, self.next_target.unwrap_or(u64::MAX), words, targets);
        cursor
            .stack_address(5, output)
            .and_then(|_| cursor.stack_store(5, result.slot))
            .map_err(|error| invalid(format!("invalid child result publication: {}", error.message)))
    }
}

pub(crate) fn validate(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    artifact: &[u8],
    sink: Option<&str>,
) -> Result<BTreeMap<u64, ByteCall>, CheckerError> {
    let mut byte_calls = BTreeMap::new();
    for (symbol, owner) in [(SYMBOL, OWNER), (BYTES_SYMBOL, BYTES_OWNER), (WRITE_SYMBOL, WRITE_OWNER)] {
        validate_transport(record, elf, artifact, sink, symbol, owner, &mut byte_calls)?;
    }
    Ok(byte_calls)
}

fn validate_transport(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    artifact: &[u8],
    sink: Option<&str>,
    symbol: &str,
    owner_id: &str,
    byte_calls: &mut BTreeMap<u64, ByteCall>,
) -> Result<(), CheckerError> {
    #[derive(Default)]
    struct Expected<'a> {
        hash: Option<&'a str>,
        width: Option<u64>,
        result: Option<ByteResult>,
    }
    let mut expected = BTreeMap::<(&str, u32), Vec<Expected<'_>>>::new();
    let mut packed_abilities = None;
    for entry in &record.typed_semantics.entries {
        for block in &entry.blocks {
            for operation in &block.operations {
                let Some(call) =
                    operation.call.as_ref().filter(|call| call.contract == "versioned-runtime-helper" && call.target == symbol)
                else {
                    continue;
                };
                let transport = if symbol == WRITE_SYMBOL {
                    let [fd, value] = operation.operands.as_slice() else {
                        return Err(invalid("invalid byte write operands"));
                    };
                    let width = if let Some(width) = fixed_bytes_width(&value.ty) {
                        width
                    } else {
                        use crate::value_abilities::{FIXED, NON_LINEAR, SERIALIZABLE};
                        let facts = match &packed_abilities {
                            Some(facts) => facts,
                            None => packed_abilities.insert(crate::value_abilities::verify(&record.typed_semantics)?),
                        };
                        let required = FIXED | NON_LINEAR | SERIALIZABLE;
                        if facts.for_type(&value.ty)? & required != required {
                            return Err(invalid("pipe write needs an owned fixed serializable value"));
                        }
                        crate::checker::committed_state_type_width(&value.ty, &record.typed_semantics.types)
                            .filter(|width| (1..=MAX_CHILD_RESULT_BYTES).contains(width))
                            .ok_or_else(|| invalid("pipe write value exceeds the bounded packed extent"))?
                    };
                    if fd.ty != "u64" || call.return_type != "u64" || operation.destinations.len() != 1 {
                        return Err(invalid("invalid byte write descriptor or status"));
                    }
                    Expected { width: Some(width), ..Expected::default() }
                } else {
                    let Some(TypedSemanticConstant::Hash(hash)) =
                        operation.operands.get(1).and_then(|operand| operand.constant.as_ref())
                    else {
                        return Err(invalid("hash is not a literal"));
                    };
                    let mut transport = Expected { hash: Some(hash), ..Expected::default() };
                    if symbol == BYTES_SYMBOL {
                        let width = byte_result_width(operation).ok_or_else(|| invalid("invalid declared child result extent"))?;
                        let result = entry
                            .locals
                            .iter()
                            .find(|local| local.id == operation.destinations[0] && fixed_bytes_width(&local.ty) == Some(width))
                            .ok_or_else(|| invalid("missing typed result destination"))?;
                        let slot = result
                            .source_id
                            .checked_mul(8)
                            .and_then(|offset| u32::try_from(offset).ok())
                            .ok_or_else(|| invalid("child result destination overflows"))?;
                        let scalar_end = entry
                            .locals
                            .iter()
                            .map(|local| local.source_id)
                            .max()
                            .and_then(|id| id.checked_add(1))
                            .and_then(|slots| slots.checked_mul(8))
                            .and_then(|offset| u32::try_from(offset).ok())
                            .ok_or_else(|| invalid("child result local inventory overflows"))?;
                        transport.width = Some(width);
                        transport.result = Some(ByteResult { slot, scalar_end });
                    }
                    transport
                };
                if call.params.iter().map(String::as_str).ne(operation.operands.iter().map(|operand| operand.ty.as_str())) {
                    return Err(invalid("typed transport operands differ from its runtime signature"));
                }
                expected.entry((&entry.id, block.id)).or_default().push(transport);
            }
        }
    }
    let helper = record.entries.iter().find(|entry| entry.id == owner_id);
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
    if !record.target_profile.starts_with("ckb") {
        abort_transport(&mut cursor, Some(abort))?;
    } else if symbol == WRITE_SYMBOL {
        write_body(&mut cursor).map_err(|error| invalid(error.message))?;
    } else {
        let spawn = record
            .entries
            .iter()
            .find(|entry| entry.id == "runtime:__ckb_spawn_with_fd1")
            .and_then(|entry| record.blocks.iter().find(|block| block.id == entry.entry_block))
            .ok_or_else(|| invalid("missing exact single-FD spawn"))?;
        body(&mut cursor, spawn.range.start, abort, symbol == BYTES_SYMBOL).map_err(|error| invalid(error.message))?;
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
        for (transport, address) in hashes.into_iter().zip(addresses) {
            let start = call_start(address, &words).ok_or_else(|| invalid("transport entry is not a linked call"))?;
            if let Some(hash) = transport.hash
                && !hash_at_call(address, &words, &incoming, elf, artifact).is_some_and(|bytes| hex_encode(bytes) == hash)
            {
                return Err(invalid("machine call does not pass its pinned hash from read-only bytes"));
            }
            if let Some(width) = transport.width {
                let (register, prefix) = if symbol == WRITE_SYMBOL { (12, 4) } else { (13, 12) };
                let pc = start.checked_sub(prefix).ok_or_else(|| invalid("missing machine transport length"))?;
                let exact = ((width as u32) << 20) | (register << 7) | 0x13;
                if words.get(&pc) != Some(&exact) || incoming.range((pc + 4)..=address).next().is_some() {
                    return Err(invalid("machine transport length differs from its typed extent"));
                }
                let next_target = incoming.range((address + 4)..).next().copied();
                byte_calls
                    .insert(address, ByteCall { owner: block.0.into(), width: width as i64, result: transport.result, next_target });
            }
        }
    }
    if !calls.is_empty() {
        return Err(invalid("transport call has no typed contract"));
    }
    Ok(())
}
