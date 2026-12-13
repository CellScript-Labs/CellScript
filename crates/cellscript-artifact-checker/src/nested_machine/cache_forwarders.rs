//! Complete physical-slot proof for scalar forwarding entries with an owned
//! exact-read cache. The allocator can reuse a dead parameter slot for the
//! Boolean result. Check the full machine body and its failure boundary
//! before accepting a cache below the conservative source identity bound.
use super::*;
use crate::{EntryKind, TypedSemanticBlock, TypedSemanticEntry, TypedSemanticOperand, TypedSemanticOperation};

enum Exit<'a> {
    Lock(&'a TypedSemanticOperation),
    Action { condition: &'a TypedSemanticOperation, success: u32, failure: u32 },
}

impl<'a> Exit<'a> {
    fn result(&self) -> &'a TypedSemanticOperand {
        match self {
            Self::Lock(operation) | Self::Action { condition: operation, .. } => &operation.operands[0],
        }
    }
}

fn typed_forwarder(entry: &TypedSemanticEntry, kind: EntryKind) -> Result<(&TypedSemanticBlock, Exit<'_>), CheckerError> {
    let [body, tail @ ..] = entry.blocks.as_slice() else {
        return Err(invalid("cache forwarder has no typed body"));
    };
    let result = match body.operations.as_slice() {
        [_, result] => result,
        [_, _, result] if kind == EntryKind::Lock && entry.params.is_empty() => result,
        _ => return Err(invalid("cache forwarder has extra typed operations")),
    };
    if body.runtime_error.is_some() || !result.destinations.is_empty() || result.operands.len() != 1 {
        return Err(invalid("cache forwarder has an invalid result"));
    }
    if kind == EntryKind::Lock
        && entry.kind == "lock"
        && entry.return_type == "bool"
        && tail.is_empty()
        && result.opcode == "return"
        && body.terminator == "return"
        && body.successors.is_empty()
    {
        return Ok((body, Exit::Lock(result)));
    }
    if kind == EntryKind::Action
        && entry.kind == "action"
        && entry.return_type == "unit"
        && tail.len() == 2
        && entry.params.iter().all(|param| param.source == "witness")
        && result.opcode == "branch-condition"
        && body.terminator == "branch"
        && let [yes, no] = body.successors.as_slice()
        && yes != no
    {
        let success = tail.iter().find(|block| block.id == *yes);
        let failure = tail.iter().find(|block| block.id == *no);
        if let (Some(success), Some(failure)) = (success, failure)
            && success.terminator == "return"
            && success.runtime_error.is_none()
            && success.successors.is_empty()
            && matches!(success.operations.as_slice(), [ret] if ret.opcode == "return" && ret.operands.is_empty() && ret.destinations.is_empty())
            && failure.terminator == "verifier-failure"
            && failure.successors.is_empty()
            && failure.runtime_error.as_ref().is_some_and(|error| error.code == 5 && error.name == "assertion-failed")
            && matches!(failure.operations.as_slice(), [fail] if fail.opcode == "verifier-failure" && fail.destinations.is_empty()
                && matches!(fail.operands.as_slice(), [operand] if operand.local.is_none() && operand.ty == "u64"
                    && operand.constant.as_ref().and_then(|value| crate::scalar_machine::literal(value).ok()) == Some(5)))
        {
            return Ok((body, Exit::Action { condition: result, success: *yes, failure: *no }));
        }
    }
    Err(invalid("cache overlap lacks a complete scalar forwarding entry profile"))
}

pub(super) fn validate(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    owner: &str,
    base: i64,
    frame: i64,
    cache: &exact_cache::Checked,
    abort: Option<u64>,
) -> Result<(), CheckerError> {
    let typed = record
        .typed_semantics
        .entries
        .iter()
        .find(|entry| entry.id == owner)
        .ok_or_else(|| invalid("cache forwarder has no typed entry"))?;
    let entry =
        record.entries.iter().find(|entry| entry.id == owner).ok_or_else(|| invalid("cache forwarder has no machine entry"))?;
    let scalar = |ty: &str| matches!(ty, "bool" | "u8" | "u16" | "u32" | "i32" | "u64");
    if typed.params.len() > 8
        || typed.params.iter().any(|param| !scalar(&param.ty) || param.reference || param.mutable)
        || entry.outgoing_argument_bytes != 0
        || entry.fixed_result_abi.is_some()
        || !entry.fixed_result_calls.is_empty()
    {
        return Err(invalid("cache overlap lacks a bounded scalar forwarding ABI"));
    }
    let (body, exit) = typed_forwarder(typed, entry.kind)?;
    let call = &body.operations[0];
    let returned = exit.result();
    let target = call.call.as_ref().ok_or_else(|| invalid("cache forwarder has no typed call"))?;
    let destination = call.destinations.first().copied().ok_or_else(|| invalid("cache forwarder has no result"))?;
    // A zero-argument Lock may reuse the helper status spill for
    // the result of exactly one comparison against the literal zero.
    let status = typed.params.is_empty();
    let result_id = if status {
        let [_, comparison, _] = body.operations.as_slice() else {
            return Err(invalid("cache forwarder needs a status comparison"));
        };
        let [result] = comparison.destinations.as_slice() else {
            return Err(invalid("status comparison has no unique result"));
        };
        if !matches!(exit, Exit::Lock(_))
            || !call.operands.is_empty()
            || target.return_type != "u64"
            || comparison.opcode != "binary"
            || !matches!(&comparison.detail, crate::TypedSemanticOperationDetail::BinaryOperator { operator } if operator == "eq")
            || !matches!(comparison.operands.as_slice(), [left, right] if left.ty == "u64" && left.local == Some(destination)
                && left.constant.is_none() && right.ty == "u64" && right.local.is_none()
                && matches!(&right.constant, Some(crate::TypedSemanticConstant::U64(n)) if n == "0"))
            || typed.locals.len() != 2
            || destination == *result
            || !typed.locals.iter().any(|local| local.id == destination && local.ty == "u64")
        {
            return Err(invalid("cache forwarder must return the exact zero-status predicate"));
        }
        *result
    } else {
        destination
    };
    if call.opcode != "call"
        || call.destinations.len() != 1
        || target.contract != "typed-local"
        || (!status && target.return_type != "bool")
        || call.operands.len() > 8
        || call.operands.len() < typed.params.len()
        || (matches!(exit, Exit::Lock(_)) && call.operands.len() != typed.params.len())
        || !target.params.iter().map(String::as_str).eq(call.operands.iter().map(|operand| operand.ty.as_str()))
        || call
            .operands
            .iter()
            .zip(&typed.params)
            .any(|(operand, param)| operand.local != Some(param.binding_id) || operand.ty != param.ty || operand.constant.is_some())
        || returned.local != Some(result_id)
        || returned.ty != "bool"
        || returned.constant.is_some()
        || !typed.locals.iter().any(|local| local.id == result_id && local.ty == "bool")
    {
        return Err(invalid("cache forwarder does not bind its sole scalar call and result"));
    }
    let callee = record
        .entries
        .iter()
        .find(|entry| entry.name == target.target && entry.kind == crate::EntryKind::Helper)
        .ok_or_else(|| invalid("cache forwarder target is not an ordinary helper"))?;
    let callee_start = record
        .blocks
        .iter()
        .find(|block| block.id == callee.entry_block)
        .ok_or_else(|| invalid("cache forwarder target has no prologue"))?
        .range
        .start;
    let (start, end) = streaming_hashes::extent(record, elf, owner)?;
    let words = elf.instructions.iter().map(|word| (word.address, word.word)).collect();
    let targets = elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect();
    let mut c = Decoder { pc: start, words: &words, targets: &targets, labels: BTreeMap::new(), branches: Vec::new() };
    adjust(&mut c, -frame)?;
    slot(&mut c, 1, frame - 8, false)?;
    slot(&mut c, 8, frame - 16, false)?;
    address(&mut c, 8, frame)?;
    for (register, offset) in [(0, base), (0, base + 8), (27, base + 16)] {
        slot(&mut c, register, offset, false)?;
    }
    if cache.hot {
        for (index, register) in [26, 25, 24, 23, 22, 21].into_iter().enumerate() {
            slot(&mut c, register, base + 24 + index as i64 * 8, false)?;
        }
    }
    for way in 0..exact_cache::WAYS {
        slot(&mut c, 0, base + cache.header() + way * exact_cache::ENTRY_BYTES + 24, false)?;
    }
    address(&mut c, 27, base)?;
    if cache.hot {
        c.constant(26, 0)?;
    }
    let mut slots = Vec::new();
    for index in 0..typed.params.len() {
        let offset = scalar_store(&mut c, 10 + index as u32, base)?;
        if slots.contains(&offset) {
            return Err(invalid("cache forwarder parameter spills alias"));
        }
        slots.push(offset);
    }
    let starts_here = |block_id, pc| {
        record
            .blocks
            .iter()
            .any(|block| block.owner_entry == owner && block.lowering_block_id == Some(block_id) && block.range.start == pc)
    };
    if !starts_here(body.id, c.pc) {
        return Err(invalid("cache forwarder body bypasses its parameter spills"));
    }
    for (index, &offset) in slots.iter().enumerate() {
        slot(&mut c, 10 + index as u32, offset, true)?;
    }
    for (index, operand) in call.operands.iter().enumerate().skip(slots.len()) {
        if operand.local.is_some() || !scalar(&operand.ty) {
            return Err(invalid("cache forwarder has a nonliteral trailing argument"));
        }
        let value = operand.constant.as_ref().ok_or_else(|| invalid("cache forwarder argument has no value"))?;
        c.constant(10 + index as u32, crate::scalar_machine::literal(value)?)?;
    }
    if !crate::checker::is_auipc(c.word()?, 1)
        || !crate::checker::is_jalr_call(c.word()?)
        || c.targets.get(&(c.pc - 4)) != Some(&callee_start)
    {
        return Err(invalid("cache forwarder call target or register ABI changed"));
    }
    let result_slot = scalar_store(&mut c, 10, base)?;
    match exit {
        Exit::Lock(_) => {
            // A comparison overwrites the dead status but must keep
            // its spill below the independently sized cache.
            if status {
                c.addi(5, 10, 0)?;
                c.li(6, 0)?;
                c.sub(5, 5, 6)?;
                c.immediate(0x13, 3, 5, 5, 1)?;
                if scalar_store(&mut c, 5, base)? != result_slot {
                    return Err(invalid("Lock status result uses a different scalar slot"));
                }
                c.addi(10, 5, 0)?;
            } else if c.words.get(&c.pc).is_some_and(|word| crate::checker::is_ld(*word, 10, 2, result_slot as i32)) {
                slot(&mut c, 10, result_slot, true)?;
            }
            c.branch(1, 10, 0, Label::Ready)?;
            c.constant(10, 5)?;
            if Some(c.jump()?) != abort {
                return Err(invalid("cache forwarder false predicate does not abort"));
            }
            c.label(Label::Ready);
            c.constant(10, 0)?;
            if c.jump()? != c.pc {
                return Err(invalid("cache forwarder success bypasses its epilogue"));
            }
        }
        Exit::Action { success, failure, .. } => {
            if c.words.get(&c.pc).is_some_and(|word| crate::checker::is_ld(*word, 5, 2, result_slot as i32)) {
                slot(&mut c, 5, result_slot, true)?;
            } else {
                c.addi(5, 10, 0)?;
            }
            c.branch(0, 5, 0, Label::Invalid)?;
            if !starts_here(success, c.pc) {
                return Err(invalid("cache forwarder does not fall through to its typed success"));
            }
            c.constant(10, 0)?;
            let epilogue = c.jump()?;
            c.label(Label::Invalid);
            if !starts_here(failure, c.pc) {
                return Err(invalid("cache forwarder lacks its typed assertion failure"));
            }
            c.constant(10, 5)?;
            if Some(c.jump()?) != abort || c.pc != epilogue {
                return Err(invalid("cache forwarder misroutes failure or success"));
            }
        }
    }
    if cache.hot {
        for (index, register) in [26, 25, 24, 23, 22, 21].into_iter().enumerate().rev() {
            slot(&mut c, register, base + 24 + index as i64 * 8, true)?;
        }
    }
    slot(&mut c, 27, base + 16, true)?;
    slot(&mut c, 1, frame - 8, true)?;
    slot(&mut c, 8, frame - 16, true)?;
    adjust(&mut c, frame)?;
    c.exact(0x8067)?;
    if c.pc != end || c.branches.iter().any(|(label, target)| c.labels.get(label) != Some(target)) {
        return Err(invalid("cache forwarder has unchecked instructions or branch destinations"));
    }
    Ok(())
}

fn scalar_store(c: &mut Decoder<'_>, source: u32, base: i64) -> Result<i64, CheckerError> {
    let word = c.word()?;
    let offset = i64::from(((((word >> 7 & 31) | (word >> 25 << 5)) as i32) << 20) >> 20);
    if word & 0x01fff07f != (source << 20 | 2 << 15 | 3 << 12 | 0x23)
        || offset < 0
        || offset % 8 != 0
        || offset.checked_add(8).is_none_or(|end| end > base)
    {
        return Err(invalid("cache forwarder scalar store aliases the cache or lacks a private slot"));
    }
    Ok(offset)
}

fn address(c: &mut Decoder<'_>, register: u32, offset: i64) -> Result<(), CheckerError> {
    if (-2048..=2047).contains(&offset) {
        c.addi(register, 2, offset as i32)
    } else {
        c.constant(register, offset as u64)?;
        c.add(register, 2, register)
    }
}

fn adjust(c: &mut Decoder<'_>, delta: i64) -> Result<(), CheckerError> {
    if (-2048..=2047).contains(&delta) {
        c.addi(2, 2, delta as i32)
    } else {
        c.constant(31, delta as u64)?;
        c.add(2, 2, 31)
    }
}

fn slot(c: &mut Decoder<'_>, register: u32, offset: i64, load: bool) -> Result<(), CheckerError> {
    let (base, offset) = if (-2048..=2047).contains(&offset) {
        (2, offset as i32)
    } else {
        address(c, 31, offset)?;
        (31, 0)
    };
    if load {
        c.immediate(3, 3, register, base, offset)
    } else {
        c.exact(((offset as u32 & 0xfe0) << 20) | register << 20 | base << 15 | 3 << 12 | (offset as u32 & 31) << 7 | 0x23)
    }
}
