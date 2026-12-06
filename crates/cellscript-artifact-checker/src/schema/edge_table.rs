//! Lossless wire representation of lowering graph edges. The verifier
//! receives the same ordered edges from objects or the numbered form.
use std::fmt;
use std::ops::{Deref, DerefMut};

use serde::de::{value::MapAccessDeserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{EdgeKind, LoweringEdge};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringEdges {
    edges: Vec<LoweringEdge>,
    numbered: bool,
}

impl LoweringEdges {
    pub fn from_edges(edges: Vec<LoweringEdge>) -> Self {
        Self { edges, numbered: false }
    }

    pub fn use_numbered_encoding(&mut self) {
        self.numbered = true;
    }
}

impl Deref for LoweringEdges {
    type Target = Vec<LoweringEdge>;

    fn deref(&self) -> &Self::Target {
        &self.edges
    }
}

impl DerefMut for LoweringEdges {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.edges
    }
}

impl<'a> IntoIterator for &'a LoweringEdges {
    type Item = &'a LoweringEdge;
    type IntoIter = std::slice::Iter<'a, LoweringEdge>;

    fn into_iter(self) -> Self::IntoIter {
        self.edges.iter()
    }
}

impl<'a> IntoIterator for &'a mut LoweringEdges {
    type Item = &'a mut LoweringEdge;
    type IntoIter = std::slice::IterMut<'a, LoweringEdge>;

    fn into_iter(self) -> Self::IntoIter {
        self.edges.iter_mut()
    }
}

fn block_number(id: &str) -> Option<u32> {
    let digits = id.strip_prefix("mb")?;
    if digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_digit()) {
        digits.parse().ok()
    } else {
        None
    }
}

fn encode_edge(edge: &LoweringEdge) -> Option<[u32; 3]> {
    let kind = match edge.kind {
        EdgeKind::Fallthrough => 0,
        EdgeKind::Jump => 1,
        EdgeKind::ConditionalTaken => 2,
        EdgeKind::ConditionalFallthrough => 3,
        EdgeKind::Call => 4,
    };
    Some([block_number(&edge.from)?, block_number(&edge.to)?, kind])
}

fn decode_edge([from, to, kind]: [u32; 3]) -> Option<LoweringEdge> {
    if from > 999_999 || to > 999_999 {
        return None;
    }
    let kind = match kind {
        0 => EdgeKind::Fallthrough,
        1 => EdgeKind::Jump,
        2 => EdgeKind::ConditionalTaken,
        3 => EdgeKind::ConditionalFallthrough,
        4 => EdgeKind::Call,
        _ => return None,
    };
    Some(LoweringEdge { from: format!("mb{from:06}"), to: format!("mb{to:06}"), kind })
}

impl Serialize for LoweringEdges {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Numbered<'a> {
            by_block_number_v1: Rows<'a>,
        }

        struct Rows<'a>(&'a [LoweringEdge]);

        impl Serialize for Rows<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut rows = serializer.serialize_seq(Some(self.0.len()))?;
                for edge in self.0 {
                    let row = encode_edge(edge).ok_or_else(|| serde::ser::Error::custom("invalid numbered lowering block ID"))?;
                    rows.serialize_element(&row)?;
                }
                rows.end()
            }
        }

        if self.numbered {
            Numbered { by_block_number_v1: Rows(&self.edges) }.serialize(serializer)
        } else {
            self.edges.serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for LoweringEdges {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EdgeVisitor;

        impl<'de> Visitor<'de> for EdgeVisitor {
            type Value = LoweringEdges;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("lowering edges or a numbered lowering edge table")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
                let mut edges = Vec::new();
                while let Some(edge) = sequence.next_element()? {
                    edges.push(edge);
                }
                Ok(LoweringEdges::from_edges(edges))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Numbered {
                    by_block_number_v1: Vec<[u32; 3]>,
                }
                let table = Numbered::deserialize(MapAccessDeserializer::new(map))?;
                let edges = table
                    .by_block_number_v1
                    .into_iter()
                    .map(|row| decode_edge(row).ok_or_else(|| serde::de::Error::custom("invalid numbered lowering edge")))
                    .collect::<Result<_, _>>()?;
                Ok(LoweringEdges { edges, numbered: true })
            }
        }

        deserializer.deserialize_any(EdgeVisitor)
    }
}
