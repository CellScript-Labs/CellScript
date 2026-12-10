//! Sparse wire forms restore the same block fields before machine verification.
use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Deref, DerefMut};

use serde::de::{value::MapAccessDeserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::LoweringBlock;

#[path = "block_table/compact.rs"]
mod compact;
#[path = "block_table/indexed.rs"]
mod indexed;
#[path = "block_table/layout.rs"]
mod layout;

const INVENTORIES: [&str; 4] = ["stack_slots", "scratch_register_avoid", "capabilities", "proof_ids"];
const OPTIONAL_FIELDS: [&str; 3] = ["lowering_block_id", "typed_block_hash", "machine_label"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Dense,
    SparseInventories,
    SparseOptionalFields,
    Compact,
    IndexedScopes,
    IndexedLayout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringBlocks {
    blocks: Vec<LoweringBlock>,
    encoding: Encoding,
}

impl LoweringBlocks {
    pub fn from_blocks(blocks: Vec<LoweringBlock>) -> Self {
        Self { blocks, encoding: Encoding::Dense }
    }

    pub fn use_sparse_encoding(&mut self) {
        self.encoding = Encoding::SparseInventories;
    }

    pub fn use_sparse_optional_encoding(&mut self) {
        self.encoding = Encoding::SparseOptionalFields;
    }

    pub fn use_compact_encoding(&mut self) {
        self.encoding = Encoding::Compact;
    }

    pub fn use_indexed_scope_encoding(&mut self) {
        self.encoding = Encoding::IndexedScopes;
    }

    pub fn try_index_layout(&mut self) -> bool {
        if !layout::can_index(&self.blocks) {
            return false;
        }
        self.encoding = Encoding::IndexedLayout;
        true
    }
}

impl Deref for LoweringBlocks {
    type Target = Vec<LoweringBlock>;

    fn deref(&self) -> &Self::Target {
        &self.blocks
    }
}

impl DerefMut for LoweringBlocks {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.blocks
    }
}

impl<'a> IntoIterator for &'a LoweringBlocks {
    type Item = &'a LoweringBlock;
    type IntoIter = std::slice::Iter<'a, LoweringBlock>;

    fn into_iter(self) -> Self::IntoIter {
        self.blocks.iter()
    }
}

impl<'a> IntoIterator for &'a mut LoweringBlocks {
    type Item = &'a mut LoweringBlock;
    type IntoIter = std::slice::IterMut<'a, LoweringBlock>;

    fn into_iter(self) -> Self::IntoIter {
        self.blocks.iter_mut()
    }
}

struct SparseRows<'a> {
    blocks: &'a [LoweringBlock],
    omit_null_fields: bool,
}

impl Serialize for SparseRows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut rows = serializer.serialize_seq(Some(self.blocks.len()))?;
        for block in self.blocks {
            let Value::Object(fields) = serde_json::to_value(block).map_err(serde::ser::Error::custom)? else {
                return Err(serde::ser::Error::custom("lowering block must serialize as an object"));
            };
            // Keep the compact wire order independent of serde_json map features.
            let fields: BTreeMap<_, _> = fields
                .into_iter()
                .filter(|(name, value)| {
                    !(INVENTORIES.contains(&name.as_str()) && value.as_array().is_some_and(Vec::is_empty)
                        || self.omit_null_fields && OPTIONAL_FIELDS.contains(&name.as_str()) && value.is_null())
                })
                .collect();
            rows.serialize_element(&fields)?;
        }
        rows.end()
    }
}

impl Serialize for LoweringBlocks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.encoding == Encoding::Dense {
            return self.blocks.serialize(serializer);
        }
        struct CompactRows<'a>(&'a [LoweringBlock]);

        impl Serialize for CompactRows<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut rows = serializer.serialize_seq(Some(self.0.len()))?;
                for block in self.0 {
                    rows.serialize_element(&compact::BlockRef(block))?;
                }
                rows.end()
            }
        }

        let mut table = serializer.serialize_map(Some(1))?;
        let key = match self.encoding {
            Encoding::Dense => unreachable!("dense block arrays are serialized before the table"),
            Encoding::SparseInventories => "omit_empty_inventories_v1",
            Encoding::SparseOptionalFields => "omit_empty_fields_v2",
            Encoding::Compact => {
                table.serialize_entry("compact_blocks_v1", &CompactRows(&self.blocks))?;
                return table.end();
            }
            Encoding::IndexedScopes => {
                table.serialize_entry("indexed_scopes_v1", &indexed::TableRef::new(&self.blocks))?;
                return table.end();
            }
            Encoding::IndexedLayout => {
                table.serialize_entry("indexed_layout_v1", &indexed::TableRef::with_layout(&self.blocks))?;
                return table.end();
            }
        };
        table.serialize_entry(
            key,
            &SparseRows { blocks: &self.blocks, omit_null_fields: self.encoding == Encoding::SparseOptionalFields },
        )?;
        table.end()
    }
}

fn read_sparse_rows<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<LoweringBlock>, D::Error> {
    struct Rows;

    impl<'de> Visitor<'de> for Rows {
        type Value = Vec<LoweringBlock>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a sequence of sparse lowering blocks")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<Self::Value, A::Error> {
            let mut blocks = Vec::new();
            while let Some(mut fields) = rows.next_element::<serde_json::Map<String, Value>>()? {
                for field in INVENTORIES {
                    fields.entry(field).or_insert_with(|| Value::Array(Vec::new()));
                }
                blocks.push(serde_json::from_value(Value::Object(fields)).map_err(serde::de::Error::custom)?);
            }
            Ok(blocks)
        }
    }

    deserializer.deserialize_seq(Rows)
}

impl<'de> Deserialize<'de> for LoweringBlocks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Blocks;

        impl<'de> Visitor<'de> for Blocks {
            type Value = LoweringBlocks;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("lowering blocks or a sparse lowering block table")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<Self::Value, A::Error> {
                let mut blocks = Vec::new();
                while let Some(block) = rows.next_element()? {
                    blocks.push(block);
                }
                Ok(LoweringBlocks::from_blocks(blocks))
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                #[derive(Deserialize)]
                enum Sparse {
                    #[serde(rename = "omit_empty_inventories_v1")]
                    Inventories(#[serde(deserialize_with = "read_sparse_rows")] Vec<LoweringBlock>),
                    #[serde(rename = "omit_empty_fields_v2")]
                    OptionalFields(#[serde(deserialize_with = "read_sparse_rows")] Vec<LoweringBlock>),
                    #[serde(rename = "compact_blocks_v1")]
                    Compact(Vec<compact::OwnedBlock>),
                    #[serde(rename = "indexed_scopes_v1")]
                    Indexed(#[serde(deserialize_with = "indexed::deserialize")] Vec<LoweringBlock>),
                    #[serde(rename = "indexed_layout_v1")]
                    Layout(#[serde(deserialize_with = "indexed::deserialize_layout")] Vec<LoweringBlock>),
                }

                let (blocks, encoding) = match Sparse::deserialize(MapAccessDeserializer::new(&mut map))? {
                    Sparse::Inventories(blocks) => (blocks, Encoding::SparseInventories),
                    Sparse::OptionalFields(blocks) => (blocks, Encoding::SparseOptionalFields),
                    Sparse::Compact(rows) => (rows.into_iter().map(|row| row.0).collect(), Encoding::Compact),
                    Sparse::Indexed(blocks) => (blocks, Encoding::IndexedScopes),
                    Sparse::Layout(blocks) => (blocks, Encoding::IndexedLayout),
                };
                if map.next_key::<serde::de::IgnoredAny>()?.is_some() {
                    return Err(serde::de::Error::custom("expected one sparse lowering block encoding"));
                }
                Ok(LoweringBlocks { blocks, encoding })
            }
        }

        deserializer.deserialize_any(Blocks)
    }
}
