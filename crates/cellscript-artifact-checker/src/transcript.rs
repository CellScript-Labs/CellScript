// SPDX-License-Identifier: MIT
//! Ordered, bounded packed-transaction hashing. This profile describes a
//! digest operation. It grants no authority to sign, omit or edit bytes.
use crate::{canonical_hash, CheckerError, CheckerRejectionCode, TypedSemanticRecord};
use serde::{Deserialize, Serialize};

mod constraints;
pub mod execution;
pub use constraints::{ByteConstraint, ColumnConstraint, Constraints, Coordinate};
pub mod message;
pub mod resolved;

pub const RAW_PROFILE: &str = "cellscript-raw-without-cell-deps-blake2b-256-v1";
pub const RAW_HELPER: &str = "__ckb_raw_transaction_hash_without_cell_deps";
pub const RAW_ACCESS: &str = "raw-transaction-empty-cell-deps-hash";
pub const PROFILE: &str = "cellscript-packed-transaction-blake2b-256-v1";
pub const FRAMED_PROFILE: &str = "cellscript-framed-transaction-blake2b-256-v1";
pub const FRAMED_HELPER: &str = "__ckb_transaction_blake2b_framed";
pub const FRAMED_ACCESS: &str = "transaction-blake2b-framed";
pub const HELPER: &str = "__ckb_transaction_blake2b_personalized";
pub const ACCESS: &str = "transaction-blake2b-personalized";
pub const GATHER_HELPER: &str = "__ckb_transaction_blake2b_gather";
pub const GATHER_ACCESS: &str = "transaction-blake2b-gather";
pub const MAX_SPANS: usize = 32;
pub const MAX_LOCAL_BYTES: usize = 256;
pub const MAX_DOMAIN: usize = 16;

fn invalid(reason: &str) -> CheckerError {
    CheckerError::new(CheckerRejectionCode::V2410MetadataBindingMismatch, reason)
}

/// A fixed gather has no fifth local. Keep its domain explicit for wallets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Personalization {
    CkbDefaultHash,
    Local { id: u32 },
}

/// One closed operation in execution-site order. The raw projection
/// has no local arguments and cannot be represented by a packed gather.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Operation {
    Packed(Box<Site>),
    RawWithoutCellDeps(RawSite),
}

impl Operation {
    pub fn packed(&self) -> Option<&Site> {
        match self {
            Self::Packed(site) => Some(site),
            Self::RawWithoutCellDeps(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawSite {
    pub profile: String,
    pub entry: String,
    pub block: u32,
    pub operation: u32,
    pub digest: u32,
}

impl RawSite {
    /// The caller authenticates the deployed entry and its selected Lock.
    /// No range, domain or field can be supplied by the wallet.
    pub fn review_lock(
        &self,
        packed: &[u8],
        supplied: &[crate::code_origin::SuppliedInputCell<'_>],
        lock_hash: [u8; 32],
    ) -> Result<resolved::Review, CheckerError> {
        if self.profile != RAW_PROFILE {
            return Err(invalid("unknown raw transaction transcript profile"));
        }
        resolved::review(
            packed,
            supplied,
            lock_hash,
            resolved::Profile::ResolvedFields {
                personalization: *b"ckb-default-hash",
                fields: vec![resolved::Field::RawWithoutCellDeps {}],
            },
        )
    }
}

/// Operand identities belong to the typed function's local namespace.
/// Preserve repeated operands and separate calls in the same block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Site {
    pub profile: String,
    pub entry: String,
    pub block: u32,
    pub operation: u32,
    pub offsets: u32,
    pub lengths: u32,
    pub prefix: u32,
    pub suffix: u32,
    pub personalization: Personalization,
    /// Empty for plain gathers. Otherwise one explicit format per span.
    pub frames: Vec<message::Frame>,
    pub constraints: Constraints,
    pub digest: u32,
}

impl Site {
    fn check_plain(&self, personalization: &[u8]) -> Result<(), CheckerError> {
        if !self.frames.is_empty()
            || self.profile != PROFILE
            || (self.personalization == Personalization::CkbDefaultHash && personalization != b"ckb-default-hash")
        {
            return Err(invalid("incorrect packed transcript profile or fixed domain"));
        }
        Ok(())
    }

    /// Check the site constraint before evaluating already resolved bytes.
    /// Callers still establish the values of dynamic locals.
    pub fn digest(&self, input: &PackedTranscript, packed: &[u8]) -> Result<[u8; 32], CheckerError> {
        self.check_plain(&input.personalization)?;
        self.constraints.check_shape(&input.personalization, &input.prefix, &input.suffix, input.spans.len())?;
        self.constraints.check_spans(input.spans.iter(), packed)?;
        input.digest(packed)
    }

    /// Check invariant arguments before earlier writers supply their seals.
    /// The span coordinates can still move. This check neither authenticates
    /// their values nor constructs a digest for an unsigned placeholder.
    pub fn check_signing_shape(&self, input: &message::SigningTranscript) -> Result<(), CheckerError> {
        input.input_bytes()?;
        let message::Mode::Blake2b256 { personalization } = &input.mode else {
            return Err(invalid("direct message cannot match a hash operation"));
        };
        if input.parts.iter().all(|part| part.frame == message::Frame::Raw) {
            self.check_plain(personalization)?;
        } else if self.profile != FRAMED_PROFILE
            || !matches!(self.personalization, Personalization::Local { .. })
            || !self.frames.iter().copied().eq(input.parts.iter().map(|part| part.frame))
        {
            return Err(invalid("signing frames differ from the typed hash operation"));
        }
        self.constraints.check_shape(personalization, &input.prefix, &input.suffix, input.parts.len())
    }

    /// Match both the resolved bytes and the interleaving specified by the
    /// admitted operation. Empty and repeated spans have independent frames.
    pub fn signing_digest(&self, input: &message::SigningTranscript, packed: &[u8]) -> Result<[u8; 32], CheckerError> {
        self.check_signing_shape(input)?;
        self.constraints.check_spans(input.parts.iter().map(|part| &part.span), packed)?;
        input.evaluate(packed)?.digest()
    }
}

pub fn accesses_agree<'a>(sites: &[Operation], operations: impl Iterator<Item = &'a str>) -> bool {
    let mut expected = [0usize; 4];
    for operation in sites {
        let index = match operation {
            Operation::RawWithoutCellDeps(site) if site.profile == RAW_PROFILE => 3,
            Operation::Packed(site) if site.profile == FRAMED_PROFILE => 2,
            Operation::Packed(site) if site.profile == PROFILE => usize::from(site.personalization != Personalization::CkbDefaultHash),
            _ => return false,
        };
        expected[index] += 1;
    }
    let mut counts = [0usize; 4];
    for operation in operations {
        match operation {
            GATHER_ACCESS => counts[0] += 1,
            ACCESS => counts[1] += 1,
            FRAMED_ACCESS => counts[2] += 1,
            RAW_ACCESS => counts[3] += 1,
            _ => {}
        }
    }
    counts == expected
}

pub(crate) fn frame_word(op: &crate::TypedSemanticOperation) -> Result<u64, CheckerError> {
    let Some(operand) = op.operands.get(5) else { return Err(invalid("missing typed framing word")) };
    let Some(crate::TypedSemanticConstant::U64(n)) = &operand.constant else {
        return Err(invalid("framing word must be an unsigned constant"));
    };
    let word: u64 = n.parse().map_err(|_| invalid("framing word exceeds u64"))?;
    if operand.ty != "u64" || operand.local.is_some() || word.to_string() != *n {
        return Err(invalid("invalid framing word operand"));
    }
    Ok(word)
}

fn frame_list(mut word: u64) -> Result<Vec<message::Frame>, CheckerError> {
    use message::Frame;
    let mut frames = Vec::new();
    while word != 0 {
        frames.push(match word & 3 {
            1 => Frame::Raw,
            2 => Frame::U32Le,
            3 => Frame::U64Le,
            _ => return Err(invalid("missing intermediate span frame")),
        });
        word >>= 2;
    }
    if frames.iter().all(|f| *f == Frame::Raw) {
        return Err(invalid("unframed spans require a plain gather"));
    }
    Ok(frames)
}

pub fn sites(typed: &TypedSemanticRecord) -> Result<Vec<Operation>, CheckerError> {
    let mut result = Vec::new();
    for entry in &typed.entries {
        for block in &entry.blocks {
            if !block.operations.iter().any(|op| {
                op.call
                    .as_ref()
                    .is_some_and(|call| matches!(call.target.as_str(), GATHER_HELPER | HELPER | FRAMED_HELPER | RAW_HELPER))
            }) {
                continue;
            }
            let mut facts = constraints::Block::default();
            for op in &block.operations {
                let (call, arity) = match &op.call {
                    Some(call) if call.target == RAW_HELPER => {
                        if call.contract != "versioned-runtime-helper"
                            || op.opcode != "call"
                            || !call.params.is_empty()
                            || call.return_type != "hash"
                            || !op.operands.is_empty()
                            || op.destinations.len() != 1
                        {
                            return Err(invalid("invalid raw transaction hash signature"));
                        }
                        result.push(Operation::RawWithoutCellDeps(RawSite {
                            profile: RAW_PROFILE.into(),
                            entry: entry.id.clone(),
                            block: block.id,
                            operation: op.index,
                            digest: op.destinations[0],
                        }));
                        facts.observe(op);
                        continue;
                    }
                    Some(call) if call.target == GATHER_HELPER => (call, 4),
                    Some(call) if call.target == HELPER => (call, 5),
                    Some(call) if call.target == FRAMED_HELPER => (call, 6),
                    _ => {
                        facts.observe(op);
                        continue;
                    }
                };
                let signature = ["Vec<u64>", "Vec<u64>", "Vec<u8>", "Vec<u8>", "Vec<u8>", "u64"];
                let signature = &signature[..arity];
                if call.contract != "versioned-runtime-helper"
                    || op.opcode != "call"
                    || call.params != signature
                    || call.return_type != "hash"
                    || op.operands.len() != signature.len()
                    || op.destinations.len() != 1
                {
                    return Err(invalid("invalid packed transaction hash signature"));
                }
                let mut ids = [0; 5];
                for ((id, operand), expected) in ids.iter_mut().zip(&op.operands).zip(signature.iter().copied()) {
                    if operand.ty != expected || operand.constant.is_some() {
                        return Err(invalid("incorrect packed transaction transcript operand type"));
                    }
                    *id = operand.local.ok_or_else(|| invalid("missing packed transaction transcript local"))?;
                }
                result.push(Operation::Packed(Box::new(Site {
                    profile: if arity == 6 { FRAMED_PROFILE } else { PROFILE }.into(),
                    frames: if arity == 6 { frame_list(frame_word(op)?)? } else { vec![] },
                    entry: entry.id.clone(),
                    block: block.id,
                    operation: op.index,
                    offsets: ids[0],
                    lengths: ids[1],
                    prefix: ids[2],
                    suffix: ids[3],
                    personalization: if arity == 4 { Personalization::CkbDefaultHash } else { Personalization::Local { id: ids[4] } },
                    constraints: facts.constraints(ids, arity == 4),
                    digest: op.destinations[0],
                })));
            }
        }
    }
    Ok(result)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Span {
    pub offset: u32,
    pub length: u32,
}

/// Concrete operation arguments. Offsets refer to the full Molecule
/// Transaction, including its witnesses. No outpoint lookup is implied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackedTranscript {
    pub personalization: Vec<u8>,
    pub prefix: Vec<u8>,
    pub spans: Vec<Span>,
    pub suffix: Vec<u8>,
}

impl PackedTranscript {
    fn validate(&self) -> Result<(), CheckerError> {
        if self.personalization.len() > MAX_DOMAIN
            || self.prefix.len() > MAX_LOCAL_BYTES
            || self.suffix.len() > MAX_LOCAL_BYTES
            || self.spans.len() > MAX_SPANS
        {
            return Err(invalid("packed transaction transcript exceeds profile limits"));
        }
        Ok(())
    }

    /// Preserve the declared domain length in the identity even when
    /// BLAKE2 padding yields the same parameter block.
    pub fn descriptor_hash(&self) -> Result<String, CheckerError> {
        self.validate()?;
        canonical_hash(PROFILE, self)
    }

    pub fn chunks<'a>(&'a self, packed: &'a [u8]) -> Result<Vec<&'a [u8]>, CheckerError> {
        self.validate()?;
        let mut chunks = Vec::with_capacity(self.spans.len() + 2);
        chunks.push(self.prefix.as_slice());
        for span in &self.spans {
            let end = span.offset.checked_add(span.length).ok_or_else(|| invalid("packed transaction span overflow"))?;
            chunks
                .push(packed.get(span.offset as usize..end as usize).ok_or_else(|| invalid("packed transaction span outside input"))?);
        }
        chunks.push(self.suffix.as_slice());
        Ok(chunks)
    }

    pub fn digest(&self, packed: &[u8]) -> Result<[u8; 32], CheckerError> {
        Ok(digest_chunks(&self.personalization, self.chunks(packed)?))
    }
}

// Callers check the profile bounds before streaming either packed or framed bytes.
fn digest_chunks(domain: &[u8], chunks: impl IntoIterator<Item = impl AsRef<[u8]>>) -> [u8; 32] {
    let mut state = blake2b_simd::Params::new().hash_length(32).personal(domain).to_state();
    for chunk in chunks {
        state.update(chunk.as_ref());
    }
    let mut digest = [0; 32];
    digest.copy_from_slice(state.finalize().as_bytes());
    digest
}
