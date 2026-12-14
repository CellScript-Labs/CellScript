// SPDX-License-Identifier: MIT
//! Observe the bounded helper ABI and its ordered transaction reads.
//! The observer must cover every step of one authenticated VM
//! generation. The ordinary group verifier remains responsible for exit,
//! signatures, deployment and the transaction's actual Script groups.
mod reads;
use super::{mismatch, Operation, Personalization, Program};
use crate::{
    ckb_blake2b256,
    code_origin::SuppliedInputCell,
    hex_encode,
    transcript::{
        message::{Frame, Mode, Part, SigningTranscript},
        resolved::MAX_BYTES,
        Span, MAX_DOMAIN, MAX_LOCAL_BYTES, MAX_SPANS,
    },
    CheckerError, CheckerRejectionCode, CKB_HASH_PERSONALIZATION,
};
use reads::Reads;
use std::sync::Arc;

pub const MAX_CALLS: usize = 64;
const MAX_REPLAY_BYTES: usize = 64 * 1024 * 1024;

fn budget() -> CheckerError {
    CheckerError::new(CheckerRejectionCode::V2400BudgetExceeded, "signing execution review exceeds its budget")
}

/// One concrete SDK operation per invocation in execution order. Repeated
/// calls in a loop retain separate positions even when the messages agree.
pub enum Expected<'a> {
    Packed { site: usize, transcript: &'a SigningTranscript },
    RawWithoutCellDeps { site: usize, lock_hash: [u8; 32], supplied: &'a [SuppliedInputCell<'a>] },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    pub site: usize,
    pub descriptor: String,
    pub digest: [u8; 32],
    /// Successful LOAD_TRANSACTION calls, including the size probe.
    pub transaction_reads: usize,
    /// Bytes copied from the packed transaction, counting repeated ranges.
    pub transaction_bytes: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Review {
    pub artifact_hash: String,
    pub typed_semantics_hash: String,
    pub packed_hash: [u8; 32],
    pub calls: Vec<Invocation>,
}

struct Pending {
    site: usize,
    output: u64,
    message: Option<SigningTranscript>,
    reads: Reads,
}

pub struct Capture {
    program: Arc<Program>,
    packed: Box<[u8]>,
    remaining: usize,
    limit: usize,
    failed: bool,
    pending: Option<Pending>,
    completed: Vec<(Pending, [u8; 32])>,
}

impl Program {
    /// Use the actual loaded program bytes and packed VM transaction. A
    /// step limit belongs to the VM runner. The separate invocation limit
    /// bounds storage even when the request contains repeated operations.
    pub fn capture(self: &Arc<Self>, loaded: &[u8], packed: &[u8], limit: usize) -> Result<Capture, CheckerError> {
        if !(1..=MAX_CALLS).contains(&limit) || packed.len() > MAX_BYTES {
            return Err(budget());
        }
        if self.sites.is_empty() || loaded.len() as u64 != self.artifact_bytes || hex_encode(&ckb_blake2b256(loaded)) != self.artifact
        {
            return Err(mismatch("expected the admitted signing executable"));
        }
        Ok(Capture {
            program: self.clone(),
            packed: packed.into(),
            remaining: MAX_REPLAY_BYTES,
            limit,
            failed: false,
            pending: None,
            completed: Vec::new(),
        })
    }
}

type Read<'a> = dyn FnMut(u64, &mut [u8]) -> bool + 'a;

fn load(read: &mut Read<'_>, address: u64, output: &mut [u8]) -> Result<(), CheckerError> {
    if address.checked_add(output.len() as u64).is_none() || (!output.is_empty() && !read(address, output)) {
        return Err(mismatch("unreadable signing helper buffer"));
    }
    Ok(())
}

fn vector(read: &mut Read<'_>, ptr: u64, max: usize, stride: usize) -> Result<Vec<u8>, CheckerError> {
    let header = ptr.checked_sub(8).ok_or_else(|| mismatch("missing signing vector header"))?;
    let mut word = [0; 8];
    load(read, header, &mut word)?;
    let n = u64::from_le_bytes(word);
    if n > max as u64 {
        return Err(budget());
    }
    let mut buffer = vec![0; n as usize * stride];
    load(read, ptr, &mut buffer)?;
    Ok(buffer)
}

fn coordinates(read: &mut Read<'_>, ptr: u64) -> Result<Vec<u32>, CheckerError> {
    vector(read, ptr, MAX_SPANS, 8)?
        .chunks_exact(8)
        .map(|chunk| {
            u32::try_from(u64::from_le_bytes(chunk.try_into().unwrap())).map_err(|_| mismatch("signing coordinate exceeds u32"))
        })
        .collect()
}

impl Pending {
    fn begin(site: usize, operation: &Operation, a: &[u64], read: &mut Read<'_>) -> Result<Self, CheckerError> {
        let Operation::Packed(call) = operation else {
            return Ok(Self { site, output: a[3], message: None, reads: Reads::default() });
        };
        let offsets = coordinates(read, a[0])?;
        let lengths = coordinates(read, a[1])?;
        let framed = !call.frames.is_empty();
        if offsets.len() != lengths.len() || (framed && call.frames.len() != offsets.len()) {
            return Err(mismatch("signing vector lengths disagree"));
        }
        if framed {
            let word = call.frames.iter().rev().fold(0u64, |word, frame| {
                (word << 2)
                    | match frame {
                        Frame::Raw => 1,
                        Frame::U32Le => 2,
                        Frame::U64Le => 3,
                    }
            });
            if word != a[5] {
                return Err(mismatch("executed signing frames differ from the admitted operation"));
            }
        }
        let (personalization, output) = match call.personalization {
            Personalization::CkbDefaultHash => (CKB_HASH_PERSONALIZATION.to_vec(), a[4]),
            Personalization::Local { .. } => (vector(read, a[4], MAX_DOMAIN, 1)?, if framed { a[6] } else { a[5] }),
        };
        let parts = offsets
            .into_iter()
            .zip(lengths)
            .enumerate()
            .map(|(index, (offset, length))| Part {
                frame: call.frames.get(index).copied().unwrap_or(Frame::Raw),
                span: Span { offset, length },
            })
            .collect();
        let message = SigningTranscript {
            mode: Mode::Blake2b256 { personalization },
            parts,
            prefix: vector(read, a[2], MAX_LOCAL_BYTES, 1)?,
            suffix: vector(read, a[3], MAX_LOCAL_BYTES, 1)?,
        };
        Ok(Self { site, output, message: Some(message), reads: Reads::default() })
    }
}

impl Capture {
    /// Call immediately before every instruction of this VM. The read
    /// callback fills the entire buffer on success. Any error is terminal
    /// even if the runner elects to continue executing the guest.
    pub fn step(&mut self, pc: u64, registers: &[u64], mut read: impl FnMut(u64, &mut [u8]) -> bool) -> Result<(), CheckerError> {
        if self.failed {
            return Err(mismatch("signing observation already failed"));
        }
        if let Some(call) = self.pending.as_mut() {
            if call.reads.awaiting_reply() {
                self.failed = true;
                call.reads.returned(pc, registers, &mut read, &self.packed)?;
                self.failed = false;
                return Ok(());
            }
            if self.program.ecalls.binary_search(&pc).is_ok() {
                self.failed = true;
                call.reads.request(pc, registers, &mut read, call.message.as_ref(), &self.packed, &mut self.remaining)?;
                self.failed = false;
                return Ok(());
            }
        }
        let returning = self.pending.as_ref().is_some_and(|call| pc == self.program.locations[call.site].resume);
        if !returning && !self.program.targets.contains(&pc) {
            return Ok(());
        }
        self.failed = true;
        let a = registers.get(10..17).ok_or_else(|| mismatch("missing signing argument registers"))?;
        if returning {
            let call = self.pending.take().ok_or_else(|| mismatch("missing signing invocation"))?;
            if a[0] != 0 {
                return Err(mismatch("signing helper returned an error"));
            }
            if !call.reads.complete() {
                return Err(mismatch("signing helper did not complete its transaction reads"));
            }
            let mut digest = [0; 32];
            load(&mut read, call.output, &mut digest)?;
            self.completed.push((call, digest));
        } else {
            if self.pending.is_some() {
                return Err(mismatch("unfinished signing invocation"));
            }
            if self.completed.len() >= self.limit {
                return Err(budget());
            }
            let site = *self.program.returns.get(&registers[1]).ok_or_else(|| mismatch("unknown signing return address"))?;
            if self.program.locations[site].entry != pc {
                return Err(mismatch("signing caller reached another helper"));
            }
            self.pending = Some(Pending::begin(site, &self.program.sites[site], a, &mut read)?);
        }
        self.failed = false;
        Ok(())
    }

    /// A verifier load must occur between complete hash operations. This
    /// count establishes event order only. Finish still checks every input,
    /// call site, digest and transaction byte.
    pub fn completed_at_boundary(&self) -> Result<usize, CheckerError> {
        if self.failed || self.pending.is_some() {
            return Err(mismatch("verifier invocation outside a signing operation boundary"));
        }
        Ok(self.completed.len())
    }

    /// Require exact SDK operation order, input identity and independently
    /// reconstructed digests. No empty or interrupted observation can pass.
    pub fn finish(self, packed: &[u8], expected: &[Expected<'_>]) -> Result<Review, CheckerError> {
        if self.failed || self.pending.is_some() || expected.is_empty() || expected.len() != self.completed.len() {
            return Err(mismatch("incomplete signing observation or wrong invocation count"));
        }
        if self.packed.as_ref() != packed {
            return Err(mismatch("signing observation belongs to another transaction"));
        }
        let mut remaining = MAX_REPLAY_BYTES;
        let mut calls = Vec::with_capacity(expected.len());
        for ((call, digest), request) in self.completed.into_iter().zip(expected) {
            let site = call.site;
            let (descriptor, computed) = match (&self.program.sites[site], call.message, request) {
                (Operation::Packed(op), Some(actual), Expected::Packed { site: index, transcript })
                    if *index == site && &actual == *transcript =>
                {
                    for part in &actual.parts {
                        remaining = remaining.checked_sub(part.span.length as usize).ok_or_else(budget)?;
                    }
                    (actual.descriptor_hash()?, op.signing_digest(&actual, packed)?)
                }
                (Operation::RawWithoutCellDeps(op), None, Expected::RawWithoutCellDeps { site: index, lock_hash, supplied })
                    if *index == site =>
                {
                    remaining = remaining.checked_sub(packed.len()).ok_or_else(budget)?;
                    if supplied.len() > crate::transcript::resolved::MAX_INPUTS {
                        return Err(budget());
                    }
                    for cell in *supplied {
                        remaining = remaining
                            .checked_sub(cell.output.len())
                            .and_then(|n| n.checked_sub(cell.data.len()))
                            .ok_or_else(budget)?;
                    }
                    let review = op.review_lock(packed, supplied, *lock_hash)?;
                    (review.descriptor, review.digest)
                }
                _ => return Err(mismatch("executed signing operation differs from the requested path or arguments")),
            };
            if computed != digest {
                return Err(mismatch("signing helper returned a different digest"));
            }
            calls.push(Invocation {
                site,
                descriptor,
                digest,
                transaction_reads: call.reads.calls,
                transaction_bytes: call.reads.bytes,
            });
        }
        Ok(Review {
            artifact_hash: self.program.artifact.clone(),
            typed_semantics_hash: self.program.semantic.clone(),
            packed_hash: ckb_blake2b256(packed),
            calls,
        })
    }
}
