//! Compact wire names and fixed-width values for the same checked blocks.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::super::{LoweringBlock, MachineRange, MachineTerminator, StackSlot};

#[derive(Serialize)]
#[serde(transparent)]
pub(super) struct BlockRef<'a>(#[serde(with = "Block")] pub(super) &'a LoweringBlock);

#[derive(Deserialize)]
#[serde(transparent)]
pub(super) struct OwnedBlock(#[serde(with = "Block")] pub(super) LoweringBlock);

// The remote definition keeps the verifier's block model and the compact
// wire fields in sync at compile time. Required fields stay required.
#[derive(Serialize, Deserialize)]
#[serde(remote = "LoweringBlock", deny_unknown_fields)]
struct Block {
    #[serde(rename = "i")]
    id: String,
    #[serde(rename = "o")]
    owner_entry: String,
    #[serde(rename = "r")]
    reachable: bool,
    #[serde(rename = "b", default, skip_serializing_if = "Option::is_none")]
    lowering_block_id: Option<u32>,
    #[serde(rename = "t", default, skip_serializing_if = "Option::is_none", with = "optional_digest")]
    typed_block_hash: Option<String>,
    #[serde(rename = "m", default, skip_serializing_if = "Option::is_none")]
    machine_label: Option<String>,
    #[serde(rename = "nr", default, skip_serializing_if = "Vec::is_empty")]
    nested_read_labels: Vec<String>,
    #[serde(rename = "nc", default, skip_serializing_if = "Vec::is_empty")]
    nested_cell_labels: Vec<String>,
    #[serde(rename = "no", default, skip_serializing_if = "Vec::is_empty")]
    nested_output_labels: Vec<String>,
    #[serde(rename = "er", default, skip_serializing_if = "Vec::is_empty")]
    exact_role_labels: Vec<String>,
    #[serde(rename = "ai", default, skip_serializing_if = "Vec::is_empty")]
    allocated_init_labels: Vec<String>,
    #[serde(rename = "aa", default, skip_serializing_if = "Vec::is_empty")]
    allocated_allocation_labels: Vec<String>,
    #[serde(rename = "al", default, skip_serializing_if = "Vec::is_empty")]
    allocated_lifecycle_labels: Vec<String>,
    #[serde(rename = "cv", default, skip_serializing_if = "Vec::is_empty")]
    cell_view_value_labels: Vec<String>,
    #[serde(rename = "k")]
    terminator: MachineTerminator,
    #[serde(rename = "x", with = "range_pair")]
    range: MachineRange,
    #[serde(rename = "d", with = "digest")]
    byte_digest: String,
    #[serde(rename = "f")]
    frame_size_bytes: u32,
    #[serde(rename = "a")]
    outgoing_argument_bytes: u32,
    #[serde(rename = "s", default, skip_serializing_if = "Vec::is_empty")]
    stack_slots: Vec<StackSlot>,
    #[serde(rename = "v", default, skip_serializing_if = "Vec::is_empty")]
    scratch_register_avoid: Vec<String>,
    #[serde(rename = "c", default, skip_serializing_if = "Vec::is_empty")]
    capabilities: Vec<String>,
    #[serde(rename = "p", default, skip_serializing_if = "Vec::is_empty")]
    proof_ids: Vec<String>,
}

mod range_pair {
    use super::*;

    pub(super) fn serialize<S: Serializer>(range: &MachineRange, serializer: S) -> Result<S::Ok, S::Error> {
        (range.start, range.end).serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<MachineRange, D::Error> {
        let (start, end) = <(u64, u64)>::deserialize(deserializer)?;
        Ok(MachineRange { start, end })
    }
}

pub(super) mod digest {
    use super::*;

    const HEX_WIDTH: usize = 64;
    const WIRE_WIDTH: usize = 43;
    const DIGEST_BYTES: usize = 32;
    const INVALID: &str = "invalid compact lowering block digest";

    pub(in super::super) fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        fn nibble(byte: u8) -> Option<u8> {
            match byte {
                b'0'..=b'9' => Some(byte - b'0'),
                b'a'..=b'f' => Some(byte - b'a' + 10),
                _ => None,
            }
        }
        if value.len() != HEX_WIDTH {
            return Err(serde::ser::Error::custom(INVALID));
        }
        let mut decoded = [0; DIGEST_BYTES];
        for (byte, pair) in decoded.iter_mut().zip(value.as_bytes().chunks_exact(2)) {
            let high = nibble(pair[0]).ok_or_else(|| serde::ser::Error::custom(INVALID))?;
            let low = nibble(pair[1]).ok_or_else(|| serde::ser::Error::custom(INVALID))?;
            *byte = (high << 4) | low;
        }
        serializer.serialize_str(&URL_SAFE_NO_PAD.encode(decoded))
    }

    pub(super) fn decode<E: serde::de::Error>(encoded: &str) -> Result<String, E> {
        if encoded.len() != WIRE_WIDTH {
            return Err(E::custom(INVALID));
        }
        // The decoder permits a three-byte output buffer for the final
        // group. Its actual unpadded payload must be exactly 32 bytes.
        let mut decoded = [0; DIGEST_BYTES + 1];
        let written = URL_SAFE_NO_PAD.decode_slice(encoded, &mut decoded).map_err(|_| E::custom(INVALID))?;
        if written != DIGEST_BYTES {
            return Err(E::custom(INVALID));
        }
        Ok(crate::hex_encode(&decoded[..written]))
    }

    pub(in super::super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        decode(&String::deserialize(deserializer)?)
    }
}

mod optional_digest {
    use super::*;

    pub(super) fn serialize<S: Serializer>(value: &Option<String>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(value) => digest::serialize(value, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
        Option::<String>::deserialize(deserializer)?.as_deref().map(digest::decode).transpose()
    }
}
