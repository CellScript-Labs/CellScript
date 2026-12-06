//! Two wire encodings for the same machine blocks. The sparse form omits
//! empty inventories and restores them before machine verification.
use std::collections::BTreeMap;
use std::fmt;
use std::ops::{Deref, DerefMut};

use serde::de::{value::MapAccessDeserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::LoweringBlock;

const INVENTORIES: [&str; 4] = ["stack_slots", "scratch_register_avoid", "capabilities", "proof_ids"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringBlocks {
    blocks: Vec<LoweringBlock>,
    sparse: bool,
}

impl LoweringBlocks {
    pub fn from_blocks(blocks: Vec<LoweringBlock>) -> Self {
        Self { blocks, sparse: false }
    }

    pub fn use_sparse_encoding(&mut self) {
        self.sparse = true;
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

struct SparseRows<'a>(&'a [LoweringBlock]);

impl Serialize for SparseRows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut rows = serializer.serialize_seq(Some(self.0.len()))?;
        for block in self.0 {
            let Value::Object(fields) = serde_json::to_value(block).map_err(serde::ser::Error::custom)? else {
                return Err(serde::ser::Error::custom("lowering block must serialize as an object"));
            };
            // Keep the compact wire order independent of serde_json map features.
            let fields: BTreeMap<_, _> = fields
                .into_iter()
                .filter(|(name, value)| !INVENTORIES.contains(&name.as_str()) || !value.as_array().is_some_and(Vec::is_empty))
                .collect();
            rows.serialize_element(&fields)?;
        }
        rows.end()
    }
}

impl Serialize for LoweringBlocks {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Sparse<'a> {
            omit_empty_inventories_v1: SparseRows<'a>,
        }

        if self.sparse {
            Sparse { omit_empty_inventories_v1: SparseRows(&self.blocks) }.serialize(serializer)
        } else {
            self.blocks.serialize(serializer)
        }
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

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Sparse {
                    #[serde(deserialize_with = "read_sparse_rows")]
                    omit_empty_inventories_v1: Vec<LoweringBlock>,
                }

                let table = Sparse::deserialize(MapAccessDeserializer::new(map))?;
                Ok(LoweringBlocks { blocks: table.omit_empty_inventories_v1, sparse: true })
            }
        }

        deserializer.deserialize_any(Blocks)
    }
}
