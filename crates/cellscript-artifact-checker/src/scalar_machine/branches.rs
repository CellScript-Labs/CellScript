//! Bind non-fused bounded-body branches and jumps to their typed successors.
//! Empty fallthroughs retain inventory evidence without inventing instructions.
use super::*;
use std::collections::BTreeSet;

const PREFIX: &str = ".Lallocated_branch_";

fn condition(block: &crate::TypedSemanticBlock) -> Option<&TypedSemanticOperand> {
    block.operations.last().filter(|op| op.opcode == "branch-condition").and_then(|op| op.operands.first())
}

fn unconditional_successor(block: &crate::TypedSemanticBlock) -> Result<Option<u32>, CheckerError> {
    Ok(match (block.terminator.as_str(), block.successors.as_slice()) {
        ("jump", [next]) => Some(*next),
        ("branch", [yes, no]) if yes == no => Some(*yes),
        ("branch", [yes, no]) => match condition(block).and_then(|operand| operand.constant.as_ref()) {
            Some(value) => Some(if literal(value)? != 0 { *yes } else { *no }),
            None => None,
        },
        _ => None,
    })
}

pub(super) fn target(
    entry: &str,
    mut id: u32,
    typed_blocks: &BTreeMap<u32, &crate::TypedSemanticBlock>,
    starts: &BTreeMap<(&str, u32), u64>,
    work: &mut usize,
) -> Result<u64, CheckerError> {
    let mut visited = BTreeSet::new();
    loop {
        *work += 1;
        if *work > 4_000_000 || !visited.insert(id) {
            return Err(invalid("bounded branch target resolution cycles or exceeds its budget"));
        }
        if let Some(start) = starts.get(&(entry, id)) {
            return Ok(*start);
        }
        let block = typed_blocks.get(&id).ok_or_else(|| invalid("bounded branch target is absent"))?;
        // An empty jump or constant branch can share its successor's address.
        // Its marker is still independently checked below. No value or error
        // operation may be skipped when resolving an edge.
        let next = (block.runtime_error.is_none()
            && (block.operations.is_empty()
                || matches!(block.operations.as_slice(), [op] if block.terminator == "branch" && op.opcode == "branch-condition")))
        .then(|| unconditional_successor(block))
        .transpose()?
        .flatten()
        .ok_or_else(|| invalid(format!("bounded branch target {entry}:{id} has no machine entry")))?;
        id = next;
    }
}

pub(super) fn validate<'a>(
    record: &'a VerifiedLoweringRecord,
    machine: &Machine<'_>,
    fused_blocks: &BTreeSet<(&str, u32)>,
    required: &mut flow::Markers<'a>,
) -> Result<flow::Fallthroughs<'a>, CheckerError> {
    let mut expected = BTreeMap::new();
    let mut typed_blocks = BTreeMap::new();
    for entry in record.typed_semantics.entries.iter().filter(|entry| covered_entry(entry)) {
        typed_blocks.insert(entry.id.as_str(), entry.blocks.iter().map(|block| (block.id, block)).collect());
        for block in &entry.blocks {
            if matches!(block.terminator.as_str(), "branch" | "jump")
                && block.runtime_error.is_none()
                && !fused_blocks.contains(&(entry.id.as_str(), block.id))
            {
                expected.insert((entry.id.as_str(), block.id), (entry, block));
            }
        }
    }
    let mut starts = BTreeMap::new();
    let mut boundaries = BTreeMap::new();
    let mut attribution = BTreeMap::new();
    let mut current = BTreeMap::new();
    let mut blocks = record.blocks.iter().collect::<Vec<_>>();
    blocks.sort_by_key(|block| block.range.start);
    for block in blocks {
        let owner = block.owner_entry.as_str();
        if let Some(id) = block.lowering_block_id {
            current.insert(owner, id);
            starts.entry((owner, id)).or_insert(block.range.start);
        }
        attribution.insert(block.range.start, (owner, current.get(owner).copied()));
        for label in &block.allocated_lifecycle_labels {
            let Some(suffix) = label.strip_prefix(PREFIX) else { continue };
            let parts = suffix.split('_').collect::<Vec<_>>();
            if parts.len() != 3 || !matches!(parts[2], "begin" | "end") {
                return Err(invalid("invalid bounded branch marker"));
            }
            let id = parts[0].parse::<u32>().map_err(|_| invalid("invalid bounded branch block"))?;
            let nonce = parts[1].parse::<u32>().map_err(|_| invalid("invalid bounded branch nonce"))?;
            if boundaries.insert((owner, id, nonce, parts[2]), block.range.start).is_some() {
                return Err(invalid("duplicate bounded branch marker"));
            }
        }
    }
    let mut incoming = BTreeMap::<u64, Vec<u64>>::new();
    for (&source, &destination) in machine.targets {
        incoming.entry(destination).or_default().push(source);
    }
    let mut work = 0;
    let mut consumed = 0;
    let mut fallthroughs = flow::Fallthroughs::new();
    for (&(owner, id, nonce, edge), &start) in &boundaries {
        if edge != "begin" {
            continue;
        }
        let &end = boundaries.get(&(owner, id, nonce, "end")).ok_or_else(|| invalid("bounded branch end is absent"))?;
        let (entry, block) = expected.remove(&(owner, id)).ok_or_else(|| invalid("extra bounded source branch"))?;
        if start > end || end - start > 64 {
            return Err(invalid("reversed or excessive bounded branch span"));
        }
        for pc in (start..end).step_by(4) {
            if attribution.range(..=pc).next_back().map(|(_, value)| *value) != Some((owner, Some(id))) {
                return Err(invalid("bounded branch leaves its typed block"));
            }
        }
        if start < end {
            for (_, sources) in incoming.range((std::ops::Bound::Excluded(start), std::ops::Bound::Excluded(end))) {
                work += sources.len();
                if work > 4_000_000 || sources.iter().any(|pc| !(start..end).contains(pc)) {
                    return Err(invalid("bounded branch preparation can be bypassed or exceeds its proof budget"));
                }
            }
        }
        let resolve = |id, work: &mut usize| target(entry.id.as_str(), id, &typed_blocks[owner], &starts, work);
        let mut c = Cursor::new(start, end, machine.words, machine.targets);
        let control;
        if let Some(chosen) = unconditional_successor(block)? {
            let chosen = resolve(chosen, &mut work)?;
            control = start;
            if start == end {
                if end != chosen {
                    return Err(invalid("empty bounded branch does not fall through to its typed successor"));
                }
                if starts.contains_key(&(owner, id)) {
                    fallthroughs.insert((owner, id), chosen);
                } else if block.operations.iter().any(|op| op.opcode != "branch-condition") {
                    return Err(invalid("unmapped fallthrough contains source operations"));
                }
            } else if c.jump_target()? != chosen {
                return Err(invalid("bounded jump has the wrong source successor"));
            }
        } else {
            let [yes, no] = block.successors.as_slice() else { return Err(invalid("bounded branch lacks two typed successors")) };
            let yes = resolve(*yes, &mut work)?;
            let no = resolve(*no, &mut work)?;
            let operand = condition(block).ok_or_else(|| invalid("bounded branch has no typed condition"))?;
            if !scalar(&operand.ty) {
                return Err(invalid("bounded branch condition is not scalar"));
            }
            let frame = record
                .entries
                .iter()
                .find(|candidate| candidate.id == owner)
                .ok_or_else(|| invalid("branch owner is absent"))?
                .frame_size_bytes;
            let locals = entry.locals.iter().map(|local| (local.id, local)).collect();
            super::operand(&mut c, operand, &locals, frame, 5)?;
            control = c.pc;
            match end - c.pc {
                4 if end == yes => {
                    let label = c.target(no);
                    c.branch(0, 5, 0, label)?;
                }
                4 if end == no => {
                    let label = c.target(yes);
                    c.branch(1, 5, 0, label)?;
                }
                8 => {
                    let label = c.target(no);
                    c.branch(0, 5, 0, label)?;
                    let label = c.target(yes);
                    c.jump(label)?;
                }
                _ => return Err(invalid("bounded branch has an unbound fallthrough or extent")),
            }
        }
        c.finish()?;
        // Empty source jumps are label aliases, not executable events. Other
        // terminators must be reached, with their decoded edges exposed to flow.
        if start != end {
            let position = flow::operation_position(block.operations.len() as u32, 0)?;
            if required.insert((owner, id, position), (start, control, 0)).is_some() {
                return Err(invalid("bounded branch overlaps another required operation"));
            }
        }
        consumed += 2;
    }
    if !expected.is_empty() || consumed != boundaries.len() {
        return Err(invalid("missing bounded source branch or orphan marker"));
    }
    Ok(fallthroughs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TypedSemanticBlock, TypedSemanticRuntimeError};

    #[test]
    fn empty_constant_branch_resolves_only_its_taken_edge() {
        let mut block = TypedSemanticBlock {
            id: 0,
            operations: vec![TypedSemanticOperation {
                opcode: "branch-condition".into(),
                operands: vec![TypedSemanticOperand {
                    ty: "bool".into(),
                    constant: Some(TypedSemanticConstant::Bool(false)),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            successors: vec![1, 2],
            terminator: "branch".into(),
            runtime_error: None,
        };
        let starts = BTreeMap::from([(("entry", 2), 0x120)]);
        let resolve = |block: &TypedSemanticBlock| target("entry", 0, &BTreeMap::from([(0, block)]), &starts, &mut 0);
        assert_eq!(resolve(&block).unwrap(), 0x120);
        block.operations[0].operands[0].constant = None;
        block.operations[0].operands[0].local = Some(0);
        assert!(resolve(&block).is_err());
        block.operations[0].operands[0].local = None;
        block.operations[0].operands[0].constant = Some(TypedSemanticConstant::Bool(false));
        block.runtime_error = Some(TypedSemanticRuntimeError { protocol: None, code: 5, name: "AssertionFailed".into() });
        assert!(resolve(&block).is_err());
    }
}
