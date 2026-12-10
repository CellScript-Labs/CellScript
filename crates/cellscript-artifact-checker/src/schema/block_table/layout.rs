//! Restore contiguous machine addresses and repeated digests from indexed rows.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::super::{LoweringBlock, MachineTerminator};
use super::compact;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub(super) struct Digest(#[serde(with = "compact::digest")] pub(super) String);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Header {
    pub(super) start: u64,
    pub(super) digests: Vec<Digest>,
}

fn block_id(index: usize) -> String {
    format!("mb{index:06}")
}

pub(super) fn can_index(blocks: &[LoweringBlock]) -> bool {
    !blocks.is_empty()
        && blocks.iter().enumerate().all(|(index, block)| {
            block.range.start < block.range.end
                && block.id == block_id(index)
                && (index == 0 || blocks[index - 1].range.end == block.range.start)
        })
}

impl Header {
    pub(super) fn for_blocks(blocks: &[LoweringBlock]) -> Self {
        let mut counts = BTreeMap::new();
        for block in blocks {
            *counts.entry(&block.byte_digest).or_insert(0usize) += 1;
        }
        let digests = counts.into_iter().filter(|(_, count)| *count > 1).map(|(hash, _)| Digest(hash.clone())).collect();
        Self { start: blocks[0].range.start, digests }
    }

    pub(super) fn pack(&self, fields: &mut Map<String, Value>, block: &LoweringBlock) {
        fields.remove("i");
        fields.remove("r");
        fields.insert("x".into(), Value::from(block.range.end - block.range.start));
        let terminator = match block.terminator {
            MachineTerminator::Fallthrough => 0,
            MachineTerminator::Jump => 1,
            MachineTerminator::ConditionalBranch => 2,
            MachineTerminator::Return => 3,
        };
        fields.insert("k".into(), Value::from(terminator + if block.reachable { 0 } else { 4 }));
        if let Ok(index) = self.digests.binary_search_by(|hash| hash.0.cmp(&block.byte_digest)) {
            fields.insert("d".into(), Value::from(index));
        }
    }

    pub(super) fn unpack(&self, fields: &mut Map<String, Value>, index: usize, address: &mut u64) -> Result<(), &'static str> {
        if fields.contains_key("i") || fields.contains_key("r") {
            return Err("indexed layout row contains an explicit ID or reachability field");
        }
        let width = fields
            .get("x")
            .and_then(Value::as_u64)
            .filter(|width| *width > 0)
            .ok_or("indexed layout row requires a positive width")?;
        let end = address.checked_add(width).ok_or("indexed layout block address overflow")?;
        let flags = fields.get("k").and_then(Value::as_u64).filter(|flags| *flags < 8).ok_or("invalid indexed layout terminator")?;
        let terminator = match flags & 3 {
            0 => "fallthrough",
            1 => "jump",
            2 => "conditional-branch",
            _ => "return",
        };
        if let Some(digest) = fields.get("d").and_then(Value::as_u64) {
            let hash = usize::try_from(digest)
                .ok()
                .and_then(|index| self.digests.get(index))
                .ok_or("indexed layout digest index is out of bounds")?;
            let wire_hash = serde_json::to_value(hash).map_err(|_| "invalid indexed layout digest")?;
            fields.insert("d".into(), wire_hash);
        }
        fields.insert("i".into(), Value::from(block_id(index)));
        fields.insert("r".into(), Value::from(flags < 4));
        fields.insert("k".into(), Value::from(terminator));
        fields.insert("x".into(), json!([*address, end]));
        *address = end;
        Ok(())
    }
}
