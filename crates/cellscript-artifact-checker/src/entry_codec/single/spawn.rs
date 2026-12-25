//! Complete bounded process adapters and fail-closed SPAWN/WAIT caller recognition.
use super::*;

pub(crate) fn verify(record: &VerifiedLoweringRecord, elf: &ParsedElf, owner: &str, index: u64) -> Result<(), CheckerError> {
    check(record, elf, Some((owner, index)))
}

pub(crate) fn verify_status_adapter(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    const TARGET: &str = "__ckb_spawn_wait_cell_dep_no_args";
    let mut expected = std::collections::BTreeMap::new();
    for entry in &record.typed_semantics.entries {
        let count = entry
            .blocks
            .iter()
            .flat_map(|b| &b.operations)
            .filter(|op| op.call.as_ref().is_some_and(|c| c.contract == "versioned-runtime-helper" && c.target == TARGET))
            .count();
        if count != 0 {
            expected.insert(entry.id.as_str(), count);
        }
    }
    let mut helpers = record.entries.iter().filter(|e| e.name == TARGET);
    let Some(helper) = helpers.next() else {
        return if expected.is_empty() { Ok(()) } else { Err(invalid("missing status-only adapter")) };
    };
    if helpers.next().is_some() || expected.is_empty() {
        return Err(invalid("unexpected status-only adapter inventory"));
    }
    let normalized = crate::policy_machine::normalize_relaxed_branches(record, elf).map_err(invalid)?;
    let (record, elf) = normalized.as_ref().map_or((record, elf), |(r, e)| (r, e));
    let helper = record.entries.iter().find(|e| e.id == helper.id).ok_or_else(|| invalid("missing normalized status-only adapter"))?;
    ProcessAdapter::SpawnNoArgs.verify_body(record, elf, helper)?;
    let start = entry_start(record, &helper.id)?;
    let abort = entry_start(record, "runtime:__cellscript_abort")?;
    for call in elf.control_flow.iter().filter(|edge| edge.target == start) {
        let block = crate::checker::block_for_address(record, call.address).ok_or_else(|| invalid("missing status-only caller"))?;
        let count = expected.get_mut(block.owner_entry.as_str()).ok_or_else(|| invalid("unbound status-only call"))?;
        *count = count.checked_sub(1).ok_or_else(|| invalid("extra status-only call"))?;
        let mut c = Cursor { elf, address: call.address };
        c.expect(is_jalr_call)?;
        c.b(10, 0, 0, call.address + 12)?;
        c.jump(abort)?;
    }
    if expected.values().any(|n| *n != 0) {
        return Err(invalid("status-only call lacks machine coverage"));
    }
    Ok(())
}

pub(crate) fn verify_mapped(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    check(record, elf, None)
}

fn check(record: &VerifiedLoweringRecord, elf: &ParsedElf, selected: Option<(&str, u64)>) -> Result<(), CheckerError> {
    if let Some((logical, decoded)) = crate::policy_machine::normalize_relaxed_branches(record, elf).map_err(invalid)? {
        return verify_logical(&logical, &decoded, selected);
    }
    verify_logical(record, elf, selected)
}
fn verify_logical(record: &VerifiedLoweringRecord, elf: &ParsedElf, selected: Option<(&str, u64)>) -> Result<(), CheckerError> {
    let flow = crate::checker::FrameFlow::analyze(record, elf);
    let mut seen = std::collections::BTreeSet::new();
    for helper in &record.entries {
        let Some(adapter @ (ProcessAdapter::SpawnHex | ProcessAdapter::SpawnNoArgs)) = ProcessAdapter::for_entry(helper) else {
            continue;
        };
        if selected.is_some() && adapter != ProcessAdapter::SpawnHex {
            continue;
        }
        let start = entry_start(record, &helper.id)?;
        adapter.verify_body(record, elf, helper)?;
        let abort = record.entries.iter().find(|e| e.name == "__cellscript_abort").ok_or_else(|| invalid("missing caller abort"))?;
        for call in elf.control_flow.iter().filter(|edge| edge.target == start) {
            let block =
                crate::checker::block_for_address(record, call.address).ok_or_else(|| invalid("missing spawn caller block"))?;
            if let Some((owner, index)) = selected {
                if block.owner_entry != owner {
                    continue;
                }
                if crate::checker::register_constant_before(&flow, block, call.address, 10) != Some(index) {
                    return Err(invalid("actual spawn dependency differs from the selected direct index"));
                }
            }
            if !seen.insert(block.owner_entry.as_str()) {
                return Err(invalid("expected one actual child invocation per mapped scope"));
            }
            let mut c = Cursor { elf, address: call.address };
            c.expect(is_jalr_call)?;
            c.b(10, 0, 0, call.address + 12)?;
            c.jump(entry_start(record, &abort.id)?)?;
        }
    }
    if selected.is_some() && seen.len() != 1 {
        return Err(invalid("missing actual selected child invocation"));
    }
    if selected.is_none() {
        let expected = record
            .typed_semantics
            .trusted_external_verifiers
            .iter()
            .filter(|v| v.child_rejection.is_some())
            .map(|v| v.scope.as_str())
            .collect();
        if seen != expected || seen.is_empty() {
            return Err(invalid("child rejection differs from actual caller inventory"));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcessAdapter {
    ExecByte,
    ExecHex,
    SpawnHex,
    SpawnNoArgs,
}

impl ProcessAdapter {
    pub(crate) fn replaces_process(self) -> bool {
        matches!(self, Self::ExecByte | Self::ExecHex)
    }
    pub(crate) fn for_entry(helper: &crate::LoweringEntry) -> Option<Self> {
        if helper.kind != crate::EntryKind::Runtime {
            return None;
        }
        match helper.id.as_str() {
            "runtime:__ckb_exec_cell_dep_u8_args" => Some(Self::ExecByte),
            "runtime:__ckb_exec_cell_dep_hex4" => Some(Self::ExecHex),
            "runtime:__ckb_spawn_wait_cell_dep_no_args" => Some(Self::SpawnNoArgs),
            "runtime:__ckb_spawn_wait_cell_dep_hex4" => Some(Self::SpawnHex),
            _ => None,
        }
    }

    /// Check normalized machine instructions before publishing the private
    /// frame effect. The caller and verifier identity are checked separately.
    pub(crate) fn verify_body(
        self,
        record: &VerifiedLoweringRecord,
        elf: &ParsedElf,
        helper: &crate::LoweringEntry,
    ) -> Result<(), CheckerError> {
        if Self::for_entry(helper) != Some(self) || helper.id.strip_prefix("runtime:") != Some(helper.name.as_str()) {
            return Err(invalid("process adapter identity differs"));
        }
        let start = entry_start(record, &helper.id)?;
        let mut owned = record.blocks.iter().filter(|b| b.owner_entry == helper.id).collect::<Vec<_>>();
        owned.sort_by_key(|block| block.range.start);
        let end = owned.last().ok_or_else(|| invalid("empty process helper"))?.range.end;
        if owned[0].range.start != start
            || owned.windows(2).any(|w| w[0].range.end != w[1].range.start)
            || elf.control_flow.iter().any(|flow| start < flow.target && flow.target < end && !(start..end).contains(&flow.address))
        {
            return Err(invalid("partial entry or noncontiguous process helper"));
        }
        let mut c = Cursor { elf, address: start };
        let labels = |prefix: &str, count: usize| -> Result<Vec<u64>, CheckerError> {
            let mut addresses = owned
                .iter()
                .filter(|b| {
                    b.machine_label
                        .as_deref()
                        .and_then(|l| l.strip_prefix(prefix))
                        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
                })
                .map(|b| b.range.start)
                .collect::<Vec<_>>();
            addresses.sort();
            if addresses.len() != count {
                return Err(invalid("process helper block cardinality differs"));
            }
            Ok(addresses)
        };

        if self == Self::SpawnNoArgs {
            no_args(&mut c, record, labels)?;
        } else if self == Self::ExecByte {
            byte_args(&mut c, labels(".Lexec_cell_dep_failed_", 1)?[0])?;
        } else {
            hex_args(&mut c, record, self == Self::SpawnHex, labels)?;
        }
        c.at(end)
    }
}

// Four two-byte C strings occupy [0, 8). The unsigned argc bound makes
// argv[argc] an aligned store inside [8, 48), disjoint from saved ra at 56.
fn byte_args(c: &mut Cursor<'_>, fail: u64) -> Result<(), CheckerError> {
    c.i(2, 2, -64)?;
    c.store(1, 2, 56, false)?;
    c.li(5, 4)?;
    c.b(5, 11, 6, fail)?;
    c.li(5, 255)?;
    for register in 12..=15 {
        c.b(5, register, 6, fail)?;
    }
    c.store(0, 2, 0, false)?;
    for i in 0..4 {
        c.store(12 + i as u32, 2, 2 * i, true)?;
        c.i(5, 2, 2 * i)?;
        c.store(5, 2, 8 + 8 * i, false)?;
    }
    c.store(0, 2, 40, false)?;
    c.shift(5, 11, 3, false)?;
    c.i(6, 2, 8)?;
    c.r(5, 5, 6, 0)?;
    c.store(0, 5, 0, false)?;
    c.i(14, 11, 0)?;
    c.i(15, 2, 8)?;
    c.li(11, 3)?;
    c.li(12, 0)?;
    c.li(13, 0)?;
    exec(c, fail)?;
    c.load(1, 2, 56, false)?;
    c.i(2, 2, 64)?;
    c.expect(|w| w == 0x00008067)?;
    Ok(())
}

fn exec(c: &mut Cursor<'_>, fail: u64) -> Result<(), CheckerError> {
    c.li(17, 2043)?;
    c.expect(|w| w == 0x73)?;
    // Replacement has no successful fallthrough. Every returning EXEC
    // and every rejected shape must report SyscallFailed.
    c.at(fail)?;
    c.li(10, 1)
}

// The four segment lengths sum to the checked input length (at most 256).
// Each loop writes two digits per byte plus one terminator per segment.
// At most 516 bytes are written before the argv region at 520.
fn hex_args(
    c: &mut Cursor<'_>,
    record: &VerifiedLoweringRecord,
    spawn: bool,
    labels: impl Fn(&str, usize) -> Result<Vec<u64>, CheckerError>,
) -> Result<(), CheckerError> {
    let fail = labels(".Lexec_hex4_failed_", 1)?[0];
    let scans = labels(".Lexec_hex4_encode_", 4)?;
    let ends = labels(".Lexec_hex4_encoded_", 4)?;
    let digits = labels(".Lexec_hex4_digit_", 8)?;
    let chars = labels(".Lexec_hex4_char_", 8)?;
    let frame = if spawn { 624 } else { 576 };
    c.i(2, 2, -frame)?;
    c.store(1, 2, 560, false)?;
    c.store(10, 2, 568, false)?;
    c.li(5, 256)?;
    for register in 12..=16 {
        c.b(5, register, 6, fail)?;
    }
    c.r(5, 13, 14, 0)?;
    c.r(5, 5, 15, 0)?;
    c.r(5, 5, 16, 0)?;
    c.b(5, 12, 1, fail)?;
    c.i(6, 11, 0)?;
    c.i(7, 2, 0)?;
    for item in 0..4 {
        c.store(7, 2, 520 + item as i32 * 8, false)?;
        c.i(28, 13 + item as u32, 0)?;
        c.at(scans[item])?;
        c.b(28, 0, 0, ends[item])?;
        c.load(29, 6, 0, true)?;
        for half in 0..2 {
            if half == 0 {
                c.shift(30, 29, 4, true)?;
            } else {
                c.expect(|w| w == (29 << 15 | 5 << 12 | 30 << 7 | 0x13) || is_addi(w, 30, 29, 0))?;
            }
            c.li(31, 15)?;
            c.r(30, 30, 31, 0x7000)?;
            c.li(31, 10)?;
            c.b(30, 31, 6, digits[item * 2 + half])?;
            c.i(30, 30, 87)?;
            c.jump(chars[item * 2 + half])?;
            c.at(digits[item * 2 + half])?;
            c.i(30, 30, 48)?;
            c.at(chars[item * 2 + half])?;
            c.store(30, 7, half as i32, true)?;
        }
        c.i(6, 6, 1)?;
        c.i(7, 7, 2)?;
        c.i(28, 28, -1)?;
        c.jump(scans[item])?;
        c.at(ends[item])?;
        c.store(0, 7, 0, true)?;
        c.i(7, 7, 1)?;
    }
    c.store(0, 2, 552, false)?;
    c.load(10, 2, 568, false)?;
    c.li(11, 3)?;
    c.li(12, 0)?;
    c.li(13, 0)?;
    if spawn {
        let done = labels(".Lspawn_hex4_done_", 1)?[0];
        c.li(5, 4)?;
        c.store(5, 2, 576, false)?;
        c.i(5, 2, 520)?;
        c.store(5, 2, 584, false)?;
        wait_status(c, record, labels, 576, fail, done)?;
    } else {
        c.li(14, 4)?;
        c.i(15, 2, 520)?;
        exec(c, fail)?;
    }
    c.load(1, 2, 560, false)?;
    c.i(2, 2, frame)?;
    c.expect(|w| w == 0x00008067)?;
    Ok(())
}

fn no_args(
    c: &mut Cursor<'_>,
    record: &VerifiedLoweringRecord,
    labels: impl Fn(&str, usize) -> Result<Vec<u64>, CheckerError>,
) -> Result<(), CheckerError> {
    let fail = labels(".Lspawn_no_args_failed_", 1)?[0];
    let done = labels(".Lspawn_no_args_done_", 1)?[0];
    c.i(2, 2, -64)?;
    c.store(1, 2, 56, false)?;
    c.li(11, 3)?;
    c.li(12, 0)?;
    c.li(13, 0)?;
    c.store(0, 2, 0, false)?;
    c.store(0, 2, 8, false)?;
    wait_status(c, record, labels, 0, fail, done)?;
    c.load(1, 2, 56, false)?;
    c.i(2, 2, 64)?;
    c.expect(|w| w == 0x00008067)?;
    Ok(())
}

fn wait_status(
    c: &mut Cursor<'_>,
    record: &VerifiedLoweringRecord,
    labels: impl Fn(&str, usize) -> Result<Vec<u64>, CheckerError>,
    base: i32,
    fail: u64,
    done: u64,
) -> Result<(), CheckerError> {
    c.i(5, 2, base + 32)?;
    c.store(5, 2, base + 16, false)?;
    for offset in [base + 24, base + 32, base + 40] {
        c.store(0, 2, offset, false)?;
    }
    c.i(14, 2, base)?;
    c.li(15, 0)?;
    c.li(17, 2601)?;
    c.expect(|w| w == 0x73)?;
    c.b(10, 0, 1, fail)?;
    c.load(10, 2, base + 32, false)?;
    c.i(11, 2, base + 40)?;
    c.li(17, 2602)?;
    c.expect(|w| w == 0x73)?;
    c.b(10, 0, 1, fail)?;
    c.load(5, 2, base + 40, true)?;
    let rejection = record.typed_semantics.trusted_external_verifiers.iter().find_map(|v| v.child_rejection.as_ref());
    let child = if rejection.is_some() { labels(".Lspawn_child_rejected_", 1)?[0] } else { fail };
    c.b(5, 0, 1, child)?;
    c.li(10, 0)?;
    c.jump(done)?;
    if let Some(mapping) = rejection {
        c.at(child)?;
        c.li(10, u64::from(mapping.exit as u8))?;
        c.jump(done)?;
    }
    c.at(fail)?;
    c.li(10, 1)?;
    c.at(done)?;
    Ok(())
}
