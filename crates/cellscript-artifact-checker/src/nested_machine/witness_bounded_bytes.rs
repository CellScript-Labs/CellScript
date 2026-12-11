//! Exact field-relative witness reads with a caller-owned 32-byte result.
use super::*;
use crate::view_types::{parse_witness_bytes_view_type, WitnessViewSyntax};
use crate::TypedSemanticOperation;

const SYMBOL: &str = "__ckb_witness_bounded_bytes32";
pub(super) const OWNER: &str = "runtime:__ckb_witness_bounded_bytes32";
const POLICY_SYMBOL: &str = "__ckb_witness_bounded_type_policy_args_blake2b";
pub(super) const POLICY_OWNER: &str = "runtime:__ckb_witness_bounded_type_policy_args_blake2b";

pub(super) fn validate(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    use Label::*;
    let (start, end) = streaming_hashes::extent(record, elf, OWNER)?;
    let words = elf.instructions.iter().map(|instruction| (instruction.address, instruction.word)).collect();
    let targets = elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect();
    let mut c = Decoder { pc: start, words: &words, targets: &targets, labels: BTreeMap::new(), branches: Vec::new() };
    if end - start == 8 {
        c.li(10, 1)?;
        return c.exact(0x8067);
    }
    c.addi(2, 2, -32)?;
    for (register, offset) in [(1, 24), (13, 0), (14, 8)] {
        c.hash_store(register, 2, offset, false)?;
    }
    streaming_hashes::call(&mut c, record, witness_exact_hash::RESOLVER)?;
    c.branch(1, 14, 0, Invalid)?;
    c.immediate(3, 3, 5, 2, 0)?;
    c.branch(6, 11, 5, HashBadOutput)?;
    c.sub(6, 11, 5)?;
    c.li(7, 32)?;
    c.branch(6, 6, 7, HashBadOutput)?;
    c.add(5, 10, 5)?;
    c.hash_store(7, 2, 16, false)?;
    c.addi(14, 13, 0)?;
    c.addi(13, 12, 0)?;
    c.addi(12, 5, 0)?;
    c.addi(11, 2, 16)?;
    c.immediate(3, 3, 10, 2, 8)?;
    c.constant(17, 2074)?;
    c.exact(0x73)?;
    c.branch(0, 10, 0, Ready)?;
    c.li(5, 3)?;
    c.branch(1, 10, 5, HashFailed)?;
    c.label(Ready);
    c.immediate(3, 3, 5, 2, 16)?;
    c.li(6, 32)?;
    c.branch(6, 5, 6, HashFailed)?;
    c.li(10, 0)?;
    c.hash_jump(Done)?;
    c.label(Invalid);
    c.addi(10, 14, 0)?;
    c.hash_jump(Done)?;
    c.label(HashBadOutput);
    c.li(10, 2)?;
    c.hash_jump(Done)?;
    c.label(HashFailed);
    c.li(10, 1)?;
    c.label(Done);
    c.immediate(3, 3, 1, 2, 24)?;
    c.addi(2, 2, 32)?;
    c.exact(0x8067)?;
    streaming_hashes::finish(&c, end)
}

pub(super) struct Call {
    pub owner: String,
    pub field: i64,
    pub maximum: i64,
    pub tag: Option<i64>,
}

fn is_read(operation: &TypedSemanticOperation, symbol: &str) -> bool {
    operation.call.as_ref().is_some_and(|call| call.target == symbol && call.contract == "versioned-runtime-helper")
}

pub(super) fn is_used(record: &VerifiedLoweringRecord) -> bool {
    record.entries.iter().any(|entry| matches!(entry.id.as_str(), OWNER | POLICY_OWNER))
        || record
            .typed_semantics
            .entries
            .iter()
            .flat_map(|entry| &entry.blocks)
            .flat_map(|block| &block.operations)
            .any(|op| is_read(op, SYMBOL) || is_read(op, POLICY_SYMBOL))
}

/// Pair each actual helper call with its typed read in the same lowered block.
pub(super) fn calls(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    terminal_sink: Option<u64>,
) -> Result<BTreeMap<u64, Call>, CheckerError> {
    let mut calls = calls_for(record, elf, terminal_sink, OWNER, SYMBOL)?;
    calls.extend(calls_for(record, elf, terminal_sink, POLICY_OWNER, POLICY_SYMBOL)?);
    Ok(calls)
}

fn calls_for(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    terminal_sink: Option<u64>,
    helper: &str,
    symbol: &str,
) -> Result<BTreeMap<u64, Call>, CheckerError> {
    let mut expected = BTreeMap::new();
    for entry in &record.typed_semantics.entries {
        for block in &entry.blocks {
            let views = block
                .operations
                .iter()
                .filter(|operation| is_read(operation, symbol))
                .map(|operation| {
                    let view = operation
                        .operands
                        .first()
                        .and_then(|operand| parse_witness_bytes_view_type(&operand.ty, WitnessViewSyntax::TrimArguments))
                        .filter(|view| view.maximum <= 65_536)
                        .ok_or_else(|| invalid("bounded witness read has no typed view"))?;
                    let tag = if helper == POLICY_OWNER {
                        if view.owner != crate::view_types::WitnessBytesOwner::Entry || view.maximum > 4076 {
                            return Err(invalid("policy witness digest requires a bounded entry field"));
                        }
                        let Some(crate::TypedSemanticConstant::U64(tag)) =
                            operation.operands.get(3).and_then(|operand| operand.constant.as_ref())
                        else {
                            return Err(invalid("policy witness digest has no static dispatch tag"));
                        };
                        Some(i64::from(tag.parse::<u32>().map_err(|_| invalid("policy witness tag exceeds u32"))?))
                    } else {
                        None
                    };
                    Ok((view, tag))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if !views.is_empty() {
                expected.insert((entry.id.as_str(), block.id), views.into_iter());
            }
        }
    }
    let Some(entry) = record.entries.iter().find(|entry| entry.id == helper) else {
        return if expected.is_empty() { Ok(BTreeMap::new()) } else { Err(invalid("bounded witness read helper is missing")) };
    };
    let target = record
        .blocks
        .iter()
        .find(|block| block.id == entry.entry_block)
        .ok_or_else(|| invalid("bounded witness bytes32 helper has no entry block"))?
        .range
        .start;
    let addresses = elf.control_flow.iter().filter(|edge| edge.target == target).map(|edge| edge.address).collect::<BTreeSet<_>>();
    let words = elf.instructions.iter().map(|instruction| (instruction.address, instruction.word)).collect::<BTreeMap<_, _>>();
    let targets = elf.control_flow.iter().map(|edge| (edge.address, edge.target)).collect();
    let mut blocks = record.blocks.iter().collect::<Vec<_>>();
    blocks.sort_by_key(|block| block.range.start);
    let mut current = BTreeMap::new();
    let mut calls = BTreeMap::new();
    for block in blocks {
        let owner = block.owner_entry.as_str();
        if let Some(id) = block.lowering_block_id {
            current.insert(owner, id);
        }
        for &address in addresses.range(block.range.start..block.range.end) {
            let (view, tag) = current
                .get(owner)
                .and_then(|id| expected.get_mut(&(owner, *id)))
                .and_then(Iterator::next)
                .ok_or_else(|| invalid("bounded witness bytes32 machine call has no typed read"))?;
            let instruction = words[&address];
            if !matches!(instruction & 0x7f, 0x6f | 0x67) || instruction >> 7 & 31 != 1 {
                return Err(invalid("bounded witness bytes32 is entered without a returning call"));
            }
            let mut guard =
                Decoder { pc: address + 4, words: &words, targets: &targets, labels: BTreeMap::new(), branches: Vec::new() };
            guard.branch(0, 10, 0, Label::Done)?;
            if Some(guard.jump()?) != terminal_sink || guard.branches[0].1 != guard.pc {
                return Err(invalid("bounded witness bytes32 result must only be published on success"));
            }
            calls.insert(address, Call { owner: owner.to_owned(), field: view.owner.tag() as i64, maximum: view.maximum as i64, tag });
        }
    }
    if expected.values_mut().any(|reads| reads.next().is_some()) {
        return Err(invalid("bounded witness bytes32 typed read has no machine call"));
    }
    Ok(calls)
}
