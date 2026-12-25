//! Index repeated block scope and frame descriptions without changing checked fields.

use serde::de::Error as _;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use super::{compact, layout, LoweringBlock};
use crate::CheckerBudgets;

type Scope<'a> = (&'a str, u32, u32);

fn scope(block: &LoweringBlock) -> Scope<'_> {
    (&block.owner_entry, block.frame_size_bytes, block.outgoing_argument_bytes)
}

pub(super) struct TableRef<'a> {
    blocks: &'a [LoweringBlock],
    with_layout: bool,
}

impl<'a> TableRef<'a> {
    pub(super) fn new(blocks: &'a [LoweringBlock]) -> Self {
        Self { blocks, with_layout: false }
    }

    pub(super) fn with_layout(blocks: &'a [LoweringBlock]) -> Self {
        Self { blocks, with_layout: true }
    }
}

impl Serialize for TableRef<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut scopes = self.blocks.iter().map(scope).collect::<Vec<_>>();
        scopes.sort_unstable();
        scopes.dedup();
        let layout = if self.with_layout {
            if !layout::can_index(self.blocks) {
                return Err(serde::ser::Error::custom("machine blocks do not have a contiguous numbered layout"));
            }
            Some(layout::Header::for_blocks(self.blocks))
        } else {
            None
        };
        let mut table = serializer.serialize_map(Some(2 + usize::from(layout.is_some())))?;
        table.serialize_entry("scopes", &scopes)?;
        if let Some(layout) = &layout {
            table.serialize_entry("layout", layout)?;
        }
        table.serialize_entry("rows", &Rows { blocks: self.blocks, scopes: &scopes, layout: layout.as_ref() })?;
        table.end()
    }
}

struct Rows<'a> {
    blocks: &'a [LoweringBlock],
    scopes: &'a [Scope<'a>],
    layout: Option<&'a layout::Header>,
}

impl Serialize for Rows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut sequence = serializer.serialize_seq(Some(self.blocks.len()))?;
        for block in self.blocks {
            let index = self.scopes.binary_search(&scope(block)).map_err(serde::ser::Error::custom)?;
            let Value::Object(mut fields) = serde_json::to_value(compact::BlockRef(block)).map_err(serde::ser::Error::custom)? else {
                return Err(serde::ser::Error::custom("compact lowering block must serialize as an object"));
            };
            fields.insert("o".into(), Value::from(index));
            fields.remove("f");
            fields.remove("a");
            if let Some(layout) = self.layout {
                layout.pack(&mut fields, block);
            }
            // Keys in sorted order whatever order the enabled serde_json
            // features give a map: the record's bytes do not depend on the build.
            let fields = crate::checker::canonical_json_value(&Value::Object(fields));
            sequence.serialize_element(&fields)?;
        }
        sequence.end()
    }
}

pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<LoweringBlock>, D::Error> {
    read_table(deserializer, false)
}

pub(super) fn deserialize_layout<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<LoweringBlock>, D::Error> {
    read_table(deserializer, true)
}

fn read_table<'de, D: Deserializer<'de>>(deserializer: D, with_layout: bool) -> Result<Vec<LoweringBlock>, D::Error> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Table {
        scopes: Vec<(String, u32, u32)>,
        rows: Vec<Map<String, Value>>,
        layout: Option<layout::Header>,
    }

    let Table { scopes, rows, layout } = Table::deserialize(deserializer)?;
    if with_layout != layout.is_some() {
        return Err(D::Error::custom("indexed lowering block layout header disagrees with its encoding"));
    }
    if let Some(layout) = &layout
        && (rows.is_empty()
            || rows.len() > CheckerBudgets::default().blocks as usize
            || layout.digests.len() > rows.len() / 2
            || layout.digests.windows(2).any(|pair| pair[0] >= pair[1]))
    {
        return Err(D::Error::custom("invalid indexed lowering block layout tables"));
    }
    if scopes.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(D::Error::custom("indexed lowering block scopes must be ordered and unique"));
    }
    let mut referenced = vec![false; scopes.len()];
    let mut expanded_owner_bytes = 0u64;
    let mut blocks = Vec::with_capacity(rows.len());
    let mut address = layout.as_ref().map_or(0, |layout| layout.start);
    for (row, mut fields) in rows.into_iter().enumerate() {
        if let Some(layout) = &layout {
            layout.unpack(&mut fields, row, &mut address).map_err(D::Error::custom)?;
        }
        let index = fields
            .get("o")
            .and_then(Value::as_u64)
            .and_then(|index| usize::try_from(index).ok())
            .ok_or_else(|| D::Error::custom("indexed lowering block is missing its scope index"))?;
        let (owner, frame, arguments) =
            scopes.get(index).ok_or_else(|| D::Error::custom("indexed lowering block scope index is out of bounds"))?;
        if fields.contains_key("f") || fields.contains_key("a") {
            return Err(D::Error::custom("indexed lowering block must take its frame from the scope table"));
        }
        // A short row must not amplify one long owner name without a bound.
        // Retain the existing maximum record byte budget for expanded names.
        expanded_owner_bytes = expanded_owner_bytes
            .checked_add(owner.len() as u64)
            .filter(|size| *size <= CheckerBudgets::default().record_bytes)
            .ok_or_else(|| D::Error::custom("indexed lowering block owners exceed the expanded name budget"))?;
        referenced[index] = true;
        fields.insert("o".into(), Value::from(owner.clone()));
        fields.insert("f".into(), Value::from(*frame));
        fields.insert("a".into(), Value::from(*arguments));
        let block: compact::OwnedBlock = serde_json::from_value(Value::Object(fields)).map_err(D::Error::custom)?;
        blocks.push(block.0);
    }
    if referenced.contains(&false) {
        return Err(D::Error::custom("indexed lowering block table contains unused scopes"));
    }
    Ok(blocks)
}
