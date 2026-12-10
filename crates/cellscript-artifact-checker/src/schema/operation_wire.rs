//! Positional operations for metadata transport. Typed hashes use dense objects.

use std::fmt;

use serde::de::{value::MapAccessDeserializer, value::SeqAccessDeserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use super::{TypedSemanticCall, TypedSemanticConstant, TypedSemanticOperand, TypedSemanticOperation, TypedSemanticOperationDetail};

#[derive(Deserialize)]
struct PackedOperation(u32, String, Vec<u32>, Vec<PackedOperand>, TypedSemanticOperationDetail, Option<TypedSemanticCall>);

#[derive(Deserialize)]
struct PackedOperand(Option<u32>, String, Option<TypedSemanticConstant>);

struct WireOperation(TypedSemanticOperation);

impl<'de> Deserialize<'de> for WireOperation {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Operation;

        impl<'de> Visitor<'de> for Operation {
            type Value = WireOperation;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a typed operation object or six-field tuple")
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                TypedSemanticOperation::deserialize(MapAccessDeserializer::new(map)).map(WireOperation)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let PackedOperation(index, opcode, destinations, operands, detail, call) =
                    PackedOperation::deserialize(SeqAccessDeserializer::new(&mut seq))?;
                if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                    return Err(serde::de::Error::custom("packed operation contains trailing fields"));
                }
                let operands = operands
                    .into_iter()
                    .map(|PackedOperand(local, ty, constant)| TypedSemanticOperand { local, ty, constant })
                    .collect();
                Ok(WireOperation(TypedSemanticOperation { index, opcode, destinations, operands, detail, call }))
            }
        }

        deserializer.deserialize_any(Operation)
    }
}

pub(super) fn read_operations<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<TypedSemanticOperation>, D::Error> {
    Vec::<WireOperation>::deserialize(deserializer).map(|operations| operations.into_iter().map(|operation| operation.0).collect())
}

fn field<'a>(value: &'a mut Value, name: &str) -> serde_json::Result<&'a mut Value> {
    value.get_mut(name).ok_or_else(|| malformed(name))
}

fn array(value: &mut Value) -> serde_json::Result<&mut Vec<Value>> {
    value.as_array_mut().ok_or_else(|| malformed("expected array"))
}

fn malformed(field: &str) -> serde_json::Error {
    serde::ser::Error::custom(format!("invalid dense metadata operation field: {field}"))
}

fn pack_fields<const N: usize>(fields: &mut Map<String, Value>, order: [&str; N]) -> serde_json::Result<Vec<Value>> {
    if fields.len() != N {
        return Err(malformed("field count"));
    }
    order.into_iter().map(|field| fields.remove(field).ok_or_else(|| malformed(field))).collect()
}

/// Compact only operation and operand rows from a serialized metadata object.
/// Expanding the rows restores the dense typed-semantic hash projection.
pub fn compact_metadata_operations(metadata: &mut Value) -> serde_json::Result<()> {
    let typed = field(metadata, "typed_semantics")?;
    for entry in array(field(typed, "entries")?)? {
        for block in array(field(entry, "blocks")?)? {
            for operation in array(field(block, "operations")?)? {
                let fields = operation.as_object_mut().ok_or_else(|| malformed("operation object"))?;
                for operand in array(fields.get_mut("operands").ok_or_else(|| malformed("operands"))?)? {
                    let fields = operand.as_object_mut().ok_or_else(|| malformed("operand object"))?;
                    *operand = Value::Array(pack_fields(fields, ["local", "ty", "constant"])?);
                }
                *operation = Value::Array(pack_fields(fields, ["index", "opcode", "destinations", "operands", "detail", "call"])?);
            }
        }
    }
    Ok(())
}
