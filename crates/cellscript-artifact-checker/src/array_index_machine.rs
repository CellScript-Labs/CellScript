//! Bind dynamic projections of fixed wide witness arrays. A projection
//! without its own bounds check needs an unsigned proof on every machine edge.
use crate::machine::{constant_step, ConstantInstructions};
use crate::{CheckerError, CheckerRejectionCode, ParsedElf, TypedSemanticBlock, TypedSemanticEntry, VerifiedLoweringRecord};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Bound::Excluded;

pub(crate) const MARKER: &str = ".Lchecked_array_range_";

fn invalid(message: &str) -> CheckerError {
    CheckerError::new(CheckerRejectionCode::V2420TypedMachineBindingInvalid, format!("fixed array index: {message}"))
}

struct Projection {
    array: u32,
    binding: u32,
    cursor: u32,
    dest: u32,
    len: u32,
}

impl Projection {
    fn first(entry: &TypedSemanticEntry, block: &TypedSemanticBlock) -> Option<Self> {
        let op = block.operations.first()?;
        let [array, cursor] = op.operands.as_slice() else { return None };
        let [dest] = op.destinations.as_slice() else { return None };
        if op.opcode != "index" || cursor.ty != "u64" {
            return None;
        }
        let array_id = array.local?;
        let param = entry.params.iter().find(|p| p.binding_id == array_id && p.source == "witness" && !p.reference && !p.mutable)?;
        let len = param.ty.strip_prefix("[u128; ")?.strip_suffix(']')?.parse::<u32>().ok()?;
        let local = |id| entry.locals.iter().find(|local| local.id == id);
        let slot = |id| u32::try_from(local(id)?.source_id.checked_mul(8)?).ok().filter(|offset| *offset <= 2040);
        if !(1..=2047).contains(&len) || local(*dest)?.ty != "u128" {
            return None;
        }
        Some(Self { array: slot(array_id)?, binding: array_id, cursor: slot(cursor.local?)?, dest: slot(*dest)?, len })
    }
}

struct Machine {
    words: BTreeMap<u64, u32>,
    incoming: BTreeMap<u64, Vec<u64>>,
    targets: BTreeMap<u64, u64>,
    runtime_errors: BTreeMap<u64, i32>,
}

impl Machine {
    fn word(&self, pc: u64) -> Option<u32> {
        self.words.get(&pc).copied()
    }

    fn constant(&self, pc: u64, register: u32) -> Option<u32> {
        let word = self.word(pc)?;
        (word & 0x000f_ffff == immediate(0x13, 0, register, 0, 0) && word >> 20 <= 2047).then_some(word >> 20)
    }

    fn no_side_entries(&self, start: u64, end: u64) -> Result<(), CheckerError> {
        for (&target, sources) in self.incoming.range((Excluded(start), Excluded(end))) {
            if sources.iter().any(|source| !(start..target).contains(source)) {
                return Err(invalid("control flow bypasses part of an index proof"));
            }
        }
        Ok(())
    }

    fn checked_error(&self, pc: u64, code: i32) -> bool {
        self.word(pc).is_some_and(|word| word & 0xfff == 0x06f)
            && self.targets.get(&pc).and_then(|target| self.runtime_errors.get(target)) == Some(&code)
    }

    fn extent_load(&self, head: u64, frame: u32) -> Option<(u64, u32)> {
        let fits = |offset| offset % 8 == 0 && offset <= u64::from(frame.saturating_sub(24));
        let word = self.word(head)?;
        let offset = word >> 20;
        if offset <= 2040 && word == load(10, offset) && fits(u64::from(offset)) {
            return Some((head + 4, offset));
        }
        let mut value = None;
        for n in 0..16 {
            let pc = head + 4 * n;
            let word = self.word(pc)?;
            if word == 0x01f1_0fb3 && self.word(pc + 4)? == immediate(3, 3, 10, 31, 0) {
                // add t6, sp, t6 followed by ld a0, 0(t6).
                return Some((pc + 8, u32::try_from(value.filter(|&offset| fits(offset))?).ok()?));
            }
            if word >> 7 & 31 != 31 {
                break;
            }
            value = Some(constant_step(word, 31, value, ConstantInstructions::LogicalShifts)?);
        }
        None
    }

    fn extent_end(&self, head: u64, index: &Projection, frame: u32) -> Option<(u64, u32)> {
        let (start, slot) = self.extent_load(head, frame)?;
        let mut value = None;
        for n in 0..16 {
            let pc = start + 4 * n;
            let word = self.word(pc)?;
            if word >> 7 & 31 != 11 {
                break;
            }
            value = Some(constant_step(word, 11, value, ConstantInstructions::LogicalShifts)?);
            if value == Some(u64::from(index.len) * 16) {
                // sub a0, a0, a1 and beqz a0, +8 skip the exact-size error.
                return (self.word(pc + 4)? == 0x40b5_0533 && self.word(pc + 8)? == 0x0005_0463 && self.checked_error(pc + 12, 4))
                    .then_some((pc + 16, slot));
            }
        }
        None
    }

    fn projection(&self, head: u64, index: &Projection, frame: u32) -> Option<(u64, Option<u32>, bool)> {
        if [index.array, index.cursor, index.dest].into_iter().any(|slot| slot + 8 > frame.saturating_sub(16)) {
            return None;
        }
        let base = load(29, index.array);
        let (mut start, extent) = if self.word(head)? == base {
            (head, None)
        } else {
            let (start, slot) = self.extent_end(head, index, frame)?;
            (start, Some(slot))
        };
        if self.word(start)? != base {
            return None;
        }
        start += 4;
        let has_bounds = self.word(start)? == load(6, index.cursor);
        let cursor = if has_bounds {
            if self.constant(start + 4, 7)? != index.len || self.word(start + 8)? != 0x0073_6463 || !self.checked_error(start + 12, 2)
            {
                return None;
            }
            start += 16;
            6
        } else {
            5
        };
        let expected = [immediate(0x13, 1, 6, cursor, 4), 0x006e_82b3, store(5, index.dest)];
        expected.iter().enumerate().all(|(i, word)| self.word(start + 4 * i as u64) == Some(*word)).then_some((
            start + 12,
            extent,
            has_bounds,
        ))
    }

    fn bounded_edge(&self, source: u64, targeted: bool, index: &Projection) -> Result<(), CheckerError> {
        let word = self.word(source).ok_or_else(|| invalid("missing predecessor instruction"))?;
        let jump = targeted && word & 0xfff == 0x06f;
        if source < 12 {
            return Err(invalid("predecessor outside the finite index proof"));
        }
        let last = if jump { source - 4 } else { source };
        // A conditional followed by a distinct jump is the false edge.
        let conditional = self.word(last).unwrap_or_default();
        let branch_kind = if targeted && !jump { 6 } else { 7 };
        if conditional & 0x01ff_f07f == (6 << 20) | (5 << 15) | (branch_kind << 12) | 0x63 {
            if jump && self.incoming.get(&source).is_some_and(|sources| sources.contains(&last)) {
                return Err(invalid("both outcomes reach the projection"));
            }
            let ceiling = self.constant(last - 4, 6).ok_or_else(|| invalid("missing unsigned limit"))?;
            if ceiling == 0 || ceiling > index.len {
                return Err(invalid("incoming unsigned limit exceeds the array"));
            }
            let start = self.cursor_definition(last - 8, index.cursor).ok_or_else(|| invalid("incoming cursor slot differs"))?;
            return self.no_side_entries(start, source + 4);
        }
        if targeted && !jump
            || self.word(last) != Some(store(5, index.cursor))
            || self.constant(last - 4, 5).is_none_or(|literal| literal >= index.len)
        {
            return Err(invalid("incoming edge has no in-range cursor"));
        }
        self.no_side_entries(last - 4, source + 4)
    }

    fn cursor_definition(&self, pc: u64, slot: u32) -> Option<u64> {
        let word = self.word(pc)?;
        if word == load(5, slot) || word == store(5, slot) {
            return Some(pc);
        }
        // The reload peephole can substitute a register move for this load.
        let src = word >> 15 & 31;
        let previous = pc.checked_sub(4)?;
        (word == immediate(0x13, 0, 5, src, 0) && self.word(previous)? == store(src, slot)).then_some(previous)
    }
}

fn immediate(opcode: u32, kind: u32, dest: u32, base: u32, value: u32) -> u32 {
    (value << 20) | (base << 15) | (kind << 12) | (dest << 7) | opcode
}

fn load(dest: u32, offset: u32) -> u32 {
    immediate(0x03, 3, dest, 2, offset)
}

fn store(src: u32, offset: u32) -> u32 {
    ((offset >> 5) << 25) | (src << 20) | (2 << 15) | (3 << 12) | ((offset & 31) << 7) | 0x23
}

pub(crate) fn validate(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    let candidates = record
        .typed_semantics
        .entries
        .iter()
        .filter(|entry| entry.params.iter().any(|param| param.source == "witness" && param.ty.starts_with("[u128; ")))
        .flat_map(|entry| {
            entry
                .blocks
                .iter()
                .filter_map(move |block| Projection::first(entry, block).map(|index| ((entry.id.as_str(), block.id), (entry, index))))
        })
        .collect::<BTreeMap<_, _>>();
    let marked = record
        .blocks
        .iter()
        .filter(|block| block.allocated_lifecycle_labels.iter().any(|label| label.starts_with(MARKER)))
        .map(|block| block.range.start)
        .collect::<BTreeSet<_>>();
    if candidates.is_empty() && marked.is_empty() {
        return Ok(());
    }
    let mut incoming = BTreeMap::<u64, Vec<u64>>::new();
    for edge in &elf.control_flow {
        incoming.entry(edge.target).or_default().push(edge.address);
    }
    let machine = Machine {
        words: elf.instructions.iter().map(|insn| (insn.address, insn.word)).collect(),
        incoming,
        targets: elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect(),
        runtime_errors: record.runtime_error_exits.iter().map(|exit| (exit.address, exit.code)).collect(),
    };
    let entries = record.entries.iter().map(|entry| (entry.id.as_str(), entry)).collect::<BTreeMap<_, _>>();
    let machine_entries = record.entries.iter().map(|entry| entry.entry_block.as_str()).collect::<BTreeSet<_>>();
    let mut proved = BTreeSet::new();
    let mut incoming_words = BTreeMap::new();
    for block in &record.blocks {
        let Some(id) = block.lowering_block_id else { continue };
        let owner = block.owner_entry.as_str();
        let Some((typed, index)) = candidates.get(&(owner, id)) else { continue };
        let entry = entries[owner];
        let head = block.range.start;
        let (end, extent, has_bounds) = machine
            .projection(head, index, entry.frame_size_bytes)
            .ok_or_else(|| invalid("projection differs from its typed local or runtime checks"))?;
        machine.no_side_entries(head, end)?;
        if has_bounds {
            continue;
        }
        if !marked.contains(&head) {
            return Err(invalid("an unchecked projection lacks its machine range marker"));
        }
        let extent = extent.ok_or_else(|| invalid("projection has no retained exact-size failure edge"))?;
        let words = match incoming_words.entry(owner) {
            std::collections::btree_map::Entry::Occupied(cached) => cached.into_mut(),
            std::collections::btree_map::Entry::Vacant(cached) => {
                let words = crate::nested_machine::checked_incoming_stack_words(record, elf, entry, &machine.words)
                    .map_err(|error| invalid(&format!("array parameter prologue is unproved: {error}")))?;
                cached.insert(words)
            }
        };
        let pointer_word =
            typed.params.iter().take_while(|param| param.binding_id != index.binding).try_fold(0u32, |sum, param| {
                sum.checked_add(crate::fixed_results::parameter_word_width(record, typed, param))
                    .ok_or_else(|| invalid("array parameter ABI word overflows"))
            })?;
        let extent_word = pointer_word.checked_add(1).ok_or_else(|| invalid("array extent ABI word overflows"))?;
        if words.get(&index.array) != Some(&pointer_word) || words.get(&extent) != Some(&extent_word) {
            return Err(invalid("array pointer and extent do not match the typed incoming ABI words"));
        }
        let mut predecessors = machine.incoming.get(&head).map_or(0, Vec::len);
        for &source in machine.incoming.get(&head).into_iter().flatten() {
            machine.bounded_edge(source, true, index)?;
        }
        if let Some(previous) = head.checked_sub(4)
            && let Some(word) = machine.word(previous)
            && (word & 0x7f != 0x6f && word & 0x7f != 0x67 || word >> 7 & 31 != 0)
        {
            predecessors += 1;
            machine.bounded_edge(previous, false, index)?;
        }
        if predecessors == 0 || head == elf.entry || machine_entries.contains(block.id.as_str()) {
            return Err(invalid("projection has an unproved machine entry"));
        }
        proved.insert(head);
    }
    if proved != marked {
        return Err(invalid("range marker is detached from its typed projection"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inverted_branch_must_exclude_its_taken_edge_from_the_projection_jump() {
        let index = Projection { array: 0, binding: 0, cursor: 8, dest: 16, len: 8 };
        let mut machine = Machine {
            words: [
                (0x100, load(5, index.cursor)),
                (0x104, immediate(0x13, 0, 6, 0, index.len)),
                (0x108, 0x0062_f463), // bgeu t0, t1, +8
                (0x10c, 0x0080_006f), // j +8
            ]
            .into(),
            incoming: BTreeMap::from([(0x110, vec![0x108]), (0x114, vec![0x10c])]),
            targets: BTreeMap::from([(0x108, 0x110), (0x10c, 0x114)]),
            runtime_errors: BTreeMap::new(),
        };
        assert!(machine.bounded_edge(0x10c, true, &index).is_ok());
        machine.words.insert(0xfc, store(10, index.cursor));
        machine.words.insert(0x100, immediate(0x13, 0, 5, 10, 0)); // mv t0, a0
        assert!(machine.bounded_edge(0x10c, true, &index).is_ok());
        machine.words.insert(0xfc, store(10, index.cursor + 8));
        assert!(machine.bounded_edge(0x10c, true, &index).is_err());
        machine.words.insert(0xfc, store(10, index.cursor));
        machine.words.insert(0x108, 0x0062_f263); // bgeu t0, t1, +4
        machine.incoming.remove(&0x110);
        machine.incoming.insert(0x10c, vec![0x108]);
        machine.targets.insert(0x108, 0x10c);
        assert!(machine.bounded_edge(0x10c, true, &index).is_err());
    }
}
