// SPDX-License-Identifier: MIT
//! Reconstruct closed, externally defined transaction messages. The
//! profile and Lock identity must be selected by a trusted application.
//! Bytes supplied for an OutPoint are observations, never a proof of liveness.
mod fields;
mod segment;
pub use fields::Field;
pub use segment::{review_segment_extension, Column, IndexRange, Segment, SegmentExtension};

use super::{
    invalid,
    message::{Mode, SigningTranscript},
    Site,
};
use crate::{
    canonical_hash, ckb_blake2b256,
    code_origin::{molecule, SuppliedInputCell},
    hex_encode, CheckerError, CKB_HASH_PERSONALIZATION,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub const PROFILE: &str = "cellscript-resolved-lock-message-v1";
pub const MAX_INPUTS: usize = molecule::MAX_CELLS;
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
const SECP_SEAL: usize = 65;

/// Relative to the raw payload of the selected witness, without its Bytes count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WitnessRange {
    pub slot: u32,
    pub offset: u32,
    pub length: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Profile {
    /// Standard single-signature Lock with a present, exactly 65-byte seal.
    SecpSighash {},
    /// Optional unframed witnessed message, raw transaction hash, all input
    /// Cells and data in input order, then extras. Data and extras use u32 LE.
    ResolvedInputs {
        personalization: [u8; 16],
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<WitnessRange>,
    },
    /// Raw transaction hash, resolved inputs, packed group head type fields,
    /// group continuations and extras. Excludes the entire head Lock field.
    ResolvedGroup { personalization: [u8; 16] },
    /// Ordered projections of canonical packed fields and the selected Lock.
    ResolvedFields { personalization: [u8; 16], fields: Vec<Field> },
    /// One witness message and four counted transaction ranges. Application
    /// policy authenticates the message, offsets, counts and seal placement.
    ResolvedSegment { personalization: [u8; 16], message: WitnessRange, segment: Segment },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Source {
    WitnessRange { range: WitnessRange },
    TransactionHash {},
    RawWithoutCellDeps {},
    LockArgs { index: usize, offset: u32, length: u32 },
    Count { column: Column },
    Input { index: usize },
    Output { index: usize },
    OutputData { index: usize },
    CellDep { index: usize },
    HeaderDep { index: usize },
    ResolvedCell { index: usize },
    InputData { index: usize },
    GroupHead { slot: usize, zero_offset: usize, zero_bytes: usize },
    InputType { slot: usize },
    OutputType { slot: usize },
    GroupWitness { slot: usize },
    Extra { slot: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Frame {
    None,
    U32Le,
    U64Le,
}

/// One ordered update, with a commitment to its payload after normalization
/// and before framing. The length word, when present, immediately precedes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Update {
    pub source: Source,
    pub frame: Frame,
    pub bytes: usize,
    pub payload_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub out_point: String,
    pub output_hash: String,
    pub data_hash: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Coverage {
    pub profile: Profile,
    pub lock_hash: String,
    pub group_inputs: Vec<usize>,
    pub inputs: Vec<Input>,
    pub witness_count: usize,
    /// Present witness slots with no bytes in the message. A partially
    /// included slot appears as an exact range in updates. A segment can
    /// omit extras as well as input-aligned slots.
    pub omitted_slots: Vec<usize>,
    pub absent_group_slots: Vec<usize>,
    pub updates: Vec<Update>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Review {
    pub schema: &'static str,
    pub descriptor: String,
    pub packed_hash: String,
    pub coverage: Coverage,
    pub digest: [u8; 32],
}

struct Stream<'a> {
    /// Optional second description of the same wire message. Chunk
    /// boundaries may differ, but each framed byte must agree in order.
    expected: Option<VecDeque<&'a [u8]>>,
    hash: blake2b_simd::State,
    updates: Vec<Update>,
}

impl Stream<'_> {
    fn feed(&mut self, bytes: &[u8]) -> Result<(), CheckerError> {
        if let Some(expected) = &mut self.expected {
            let mut remaining = bytes;
            while !remaining.is_empty() {
                let next = expected.front_mut().ok_or_else(|| invalid("resolved Lock message exceeds typed transcript"))?;
                let count = next.len().min(remaining.len());
                if next[..count] != remaining[..count] {
                    return Err(invalid("resolved Lock bytes differ from typed transcript"));
                }
                remaining = &remaining[count..];
                *next = &next[count..];
                if next.is_empty() {
                    expected.pop_front();
                }
            }
        }
        self.hash.update(bytes);
        Ok(())
    }

    fn update(&mut self, source: Source, frame: Frame, payload: &[u8]) -> Result<(), CheckerError> {
        self.update_parts(source, frame, &[payload])
    }

    fn update_parts(&mut self, source: Source, frame: Frame, parts: &[&[u8]]) -> Result<(), CheckerError> {
        let bytes =
            parts.iter().try_fold(0usize, |n, part| n.checked_add(part.len())).ok_or_else(|| invalid("message length overflow"))?;
        match frame {
            Frame::None => {}
            Frame::U32Le => {
                let len = u32::try_from(bytes).map_err(|_| invalid("u32 framing overflow"))?;
                self.feed(&len.to_le_bytes())?;
            }
            Frame::U64Le => {
                self.feed(&(bytes as u64).to_le_bytes())?;
            }
        }
        let mut commitment = blake2b_simd::Params::new().hash_length(32).personal(CKB_HASH_PERSONALIZATION).to_state();
        for part in parts {
            self.feed(part)?;
            commitment.update(part);
        }
        self.updates.push(Update { source, frame, bytes, payload_hash: hex_encode(commitment.finalize().as_bytes()) });
        Ok(())
    }

    fn group_head(&mut self, slot: usize, witness: &[u8], profile: &Profile) -> Result<(), CheckerError> {
        let fields = molecule::fields(witness, 3)?;
        for field in &fields[1..] {
            if !field.is_empty() {
                molecule::fixed(field, 1, MAX_BYTES)?;
            }
        }
        if matches!(profile, Profile::ResolvedGroup { .. }) {
            if !fields[0].is_empty() {
                molecule::fixed(fields[0], 1, MAX_BYTES)?;
            }
            // Keep the inner Bytes count in each present BytesOpt. A missing
            // field contributes only the outer zero count.
            self.update(Source::InputType { slot }, Frame::U32Le, fields[1])?;
            return self.update(Source::OutputType { slot }, Frame::U32Le, fields[2]);
        }
        let lock = molecule::fixed(fields[0], 1, SECP_SEAL)?;
        if lock.len() != SECP_SEAL {
            return Err(invalid("expected 65-byte WitnessArgs.lock"));
        }
        // Only this field changes. Preserve the original table including
        // absent vs present-empty values and the exact packed length.
        let zero_offset = lock.as_ptr() as usize - witness.as_ptr() as usize;
        self.update_parts(
            Source::GroupHead { slot, zero_offset, zero_bytes: SECP_SEAL },
            Frame::U64Le,
            &[&witness[..zero_offset], &[0; SECP_SEAL], &witness[zero_offset + SECP_SEAL..]],
        )
    }
}

fn resolve_inputs(
    raw: &[u8],
    supplied: &[SuppliedInputCell<'_>],
    lock_hash: &[u8; 32],
) -> Result<(Vec<Input>, Vec<usize>), CheckerError> {
    let inputs = molecule::raw_inputs(raw)?;
    if inputs.len() / 44 != supplied.len() {
        return Err(invalid("incomplete resolved input sequence"));
    }
    let mut group = Vec::new();
    let mut context = Vec::new();
    for (index, (input, cell)) in inputs.chunks_exact(44).zip(supplied).enumerate() {
        if input[8..] != cell.out_point {
            return Err(invalid("resolved input does not match packed OutPoint"));
        }
        if ckb_blake2b256(molecule::output_lock(cell.output)?) == *lock_hash {
            group.push(index);
        }
        context.push(Input {
            out_point: hex_encode(&cell.out_point),
            output_hash: hex_encode(&ckb_blake2b256(cell.output)),
            data_hash: hex_encode(&ckb_blake2b256(cell.data)),
        });
    }
    if group.is_empty() {
        return Err(invalid("requested Lock has no input group"));
    }
    Ok((context, group))
}

/// Select a concrete Lock by its complete Script hash. The descriptor commits
/// to the resolved coverage. The separate packed hash also binds omitted bytes
/// and seals. Neither hash is a substitute for the actual protocol digest.
pub fn review(
    packed: &[u8],
    supplied: &[SuppliedInputCell<'_>],
    lock_hash: [u8; 32],
    profile: Profile,
) -> Result<Review, CheckerError> {
    review_inner(packed, supplied, lock_hash, profile, None)
}

/// Check exact framed bytes against a selected gather. Keep the operation
/// descriptor and coverage descriptor separate. Equal bytes do not imply
/// equal source ranges or prove the branch was taken.
pub fn review_packed_site(
    packed: &[u8],
    supplied: &[SuppliedInputCell<'_>],
    lock_hash: [u8; 32],
    profile: Profile,
    site: &Site,
    input: &SigningTranscript,
) -> Result<Review, CheckerError> {
    let result = review_inner(packed, supplied, lock_hash, profile, Some(input))?;
    if site.signing_digest(input, packed)? != result.digest {
        return Err(invalid("resolved Lock digest differs from typed operation"));
    }
    Ok(result)
}

fn review_inner(
    packed: &[u8],
    supplied: &[SuppliedInputCell<'_>],
    lock_hash: [u8; 32],
    profile: Profile,
    comparison: Option<&SigningTranscript>,
) -> Result<Review, CheckerError> {
    if supplied.len() > MAX_INPUTS || packed.len() > MAX_BYTES {
        return Err(invalid("transaction exceeds resolved signing budget"));
    }
    let mut remaining = MAX_BYTES - packed.len();
    for cell in supplied {
        remaining = remaining
            .checked_sub(cell.output.len())
            .and_then(|n| n.checked_sub(cell.data.len()))
            .ok_or_else(|| invalid("resolved Cells exceed signing budget"))?;
    }
    let tx = molecule::fields(packed, 2)?;
    let (inputs, group_inputs) = resolve_inputs(tx[0], supplied, &lock_hash)?;
    let witnesses = molecule::dynamic(tx[1], molecule::MAX_CELLS)?
        .into_iter()
        .map(|w| molecule::fixed(w, 1, MAX_BYTES))
        .collect::<Result<Vec<_>, _>>()?;
    let head = group_inputs[0];
    let first = witnesses.get(head).ok_or_else(|| invalid("missing Lock group head witness"))?;
    let mut omitted_slots = (0..witnesses.len()).collect::<Vec<_>>();
    let absent_group_slots = group_inputs.iter().copied().filter(|i| *i >= witnesses.len()).collect();
    let domain = match &profile {
        Profile::SecpSighash {} => CKB_HASH_PERSONALIZATION,
        Profile::ResolvedInputs { personalization, .. }
        | Profile::ResolvedFields { personalization, .. }
        | Profile::ResolvedGroup { personalization }
        | Profile::ResolvedSegment { personalization, .. } => personalization,
    };
    let chunks = if let Some(input) = comparison {
        if !matches!(&input.mode, Mode::Blake2b256 { personalization } if personalization.as_slice() == domain) {
            return Err(invalid("resolved Lock requires the exact typed domain"));
        }
        Some(input.chunks(packed)?)
    } else {
        None
    };
    let expected = chunks.as_ref().map(|parts| parts.iter().filter(|part| !part.is_empty()).map(|part| part.as_ref()).collect());
    let mut stream =
        Stream { expected, hash: blake2b_simd::Params::new().hash_length(32).personal(domain).to_state(), updates: Vec::new() };
    if let Profile::ResolvedInputs { message: Some(range), .. } | Profile::ResolvedSegment { message: range, .. } = profile {
        let slot = range.slot as usize;
        let end = range.offset.checked_add(range.length).ok_or_else(|| invalid("witness message overflow"))?;
        let message = witnesses
            .get(slot)
            .and_then(|w| w.get(range.offset as usize..end as usize))
            .ok_or_else(|| invalid("witness message outside slot"))?;
        stream.update(Source::WitnessRange { range }, Frame::None, message)?;
        if !message.is_empty() {
            omitted_slots.retain(|i| *i != slot);
        }
    }
    if let Profile::ResolvedFields { fields, .. } = &profile {
        stream.fields(tx[0], (head, supplied[head].output), &witnesses, &mut omitted_slots, fields)?;
    } else if let Profile::ResolvedSegment { segment, .. } = profile {
        stream.segment(tx[0], supplied, &group_inputs, segment)?;
    } else {
        stream.update(Source::TransactionHash {}, Frame::None, &ckb_blake2b256(tx[0]))?;
        let frame = if matches!(profile, Profile::SecpSighash {}) {
            Frame::U64Le
        } else {
            for (index, cell) in supplied.iter().enumerate() {
                stream.update(Source::ResolvedCell { index }, Frame::None, cell.output)?;
                stream.update(Source::InputData { index }, Frame::U32Le, cell.data)?;
            }
            Frame::U32Le
        };
        if matches!(profile, Profile::SecpSighash {} | Profile::ResolvedGroup { .. }) {
            stream.group_head(head, first, &profile)?;
            omitted_slots.retain(|i| group_inputs.binary_search(i).is_err());
            for &slot in &group_inputs[1..] {
                if let Some(w) = witnesses.get(slot) {
                    stream.update(Source::GroupWitness { slot }, frame, w)?;
                }
            }
        }
        omitted_slots.retain(|slot| *slot < inputs.len());
        for (slot, w) in witnesses.iter().enumerate().skip(inputs.len()) {
            stream.update(Source::Extra { slot }, frame, w)?;
        }
    }
    if stream.expected.is_some_and(|remaining| !remaining.is_empty()) {
        return Err(invalid("typed transcript exceeds resolved Lock message"));
    }
    let coverage = Coverage {
        profile,
        lock_hash: hex_encode(&lock_hash),
        group_inputs,
        inputs,
        witness_count: witnesses.len(),
        omitted_slots,
        absent_group_slots,
        updates: stream.updates,
    };
    let mut digest = [0; 32];
    digest.copy_from_slice(stream.hash.finalize().as_bytes());
    Ok(Review {
        schema: PROFILE,
        descriptor: canonical_hash(PROFILE, &coverage)?,
        packed_hash: hex_encode(&ckb_blake2b256(packed)),
        coverage,
        digest,
    })
}

#[cfg(test)]
mod tests;
