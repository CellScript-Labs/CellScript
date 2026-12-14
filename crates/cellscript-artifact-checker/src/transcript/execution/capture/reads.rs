// SPDX-License-Identifier: MIT
//! A descriptor covers logical bytes. The guest loads their intersections
//! with consecutive BLAKE2b blocks. Predict these reads from the message,
//! independently of the guest's private descriptor queue and its registers.
use super::{budget, load, mismatch, CheckerError, Frame, Read, SigningTranscript};
use crate::code_origin::molecule;
use std::collections::VecDeque;

const BLOCK: usize = 128;
const LOAD_TRANSACTION: u64 = 2051;

struct Segment {
    offset: usize,
    remaining: usize,
    position: usize,
}

struct Reply {
    resume: u64,
    buffer: u64,
    size: u64,
    offset: usize,
    count: usize,
}

#[derive(Default)]
pub(super) struct Reads {
    segments: VecDeque<Segment>,
    reply: Option<Reply>,
    pub(super) calls: usize,
    pub(super) bytes: usize,
}

fn word(read: &mut Read<'_>, address: u64) -> Result<u64, CheckerError> {
    let mut bytes = [0; 8];
    load(read, address, &mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

impl Reads {
    fn first(&mut self, message: Option<&SigningTranscript>, packed: &[u8]) -> Result<(usize, usize), CheckerError> {
        if let Some(message) = message {
            let mut position = message.prefix.len();
            for part in &message.parts {
                position += match part.frame {
                    Frame::Raw => 0,
                    Frame::U32Le => 4,
                    Frame::U64Le => 8,
                };
                let offset = part.span.offset as usize;
                let remaining = part.span.length as usize;
                if offset > packed.len() || remaining > packed.len() - offset {
                    return Err(mismatch("executed signing span exceeds the transaction"));
                }
                if remaining != 0 {
                    self.segments.push_back(Segment { offset, remaining, position });
                    position += remaining;
                }
            }
            // A size-only request precedes even an all-local gather.
            Ok((0, 0))
        } else {
            // Read the outer and raw table headers, version and dependency
            // count. The reconstructed 36-byte prefix occupies local memory.
            let raw = molecule::fields(packed, 2)?[0];
            let fields = molecule::fields(raw, 6)?;
            let remaining = fields[2..].iter().map(|field| field.len()).sum::<usize>();
            if remaining != 0 {
                self.segments.push_back(Segment { offset: 12 + raw.len() - remaining, remaining, position: 36 });
            }
            Ok((0, 48))
        }
    }

    fn next(&mut self) -> Result<(usize, usize), CheckerError> {
        let segment = self.segments.front_mut().ok_or_else(|| mismatch("unexpected signing transaction read"))?;
        let offset = segment.offset;
        let count = segment.remaining.min(BLOCK - segment.position % BLOCK);
        segment.offset += count;
        segment.remaining -= count;
        segment.position += count;
        if segment.remaining == 0 {
            self.segments.pop_front();
        }
        Ok((offset, count))
    }

    pub(super) fn awaiting_reply(&self) -> bool {
        self.reply.is_some()
    }

    pub(super) fn complete(&self) -> bool {
        self.calls > 0 && self.segments.is_empty() && self.reply.is_none()
    }

    pub(super) fn request(
        &mut self,
        pc: u64,
        registers: &[u64],
        read: &mut Read<'_>,
        message: Option<&SigningTranscript>,
        packed: &[u8],
        remaining: &mut usize,
    ) -> Result<(), CheckerError> {
        let (offset, count) = if self.calls == 0 { self.first(message, packed)? } else { self.next()? };
        let a = registers.get(10..18).ok_or_else(|| mismatch("missing transaction read registers"))?;
        if a[7] != LOAD_TRANSACTION || a[2] != offset as u64 || word(read, a[1])? != count as u64 {
            return Err(mismatch("signing syscall differs from the ordered transaction reads"));
        }
        *remaining = remaining.checked_sub(count).ok_or_else(budget)?;
        self.reply = Some(Reply {
            resume: pc.checked_add(4).ok_or_else(|| mismatch("invalid signing syscall PC"))?,
            buffer: a[0],
            size: a[1],
            offset,
            count,
        });
        Ok(())
    }

    pub(super) fn returned(&mut self, pc: u64, registers: &[u64], read: &mut Read<'_>, packed: &[u8]) -> Result<(), CheckerError> {
        let r = self.reply.take().ok_or_else(|| mismatch("missing signing syscall"))?;
        // CKB reports all available bytes from offset, even for a size
        // probe or when the requested prefix is shorter.
        let tail = packed.get(r.offset..).ok_or_else(|| mismatch("signing read exceeds transaction"))?;
        if pc != r.resume || registers.get(10) != Some(&0) || word(read, r.size)? != tail.len() as u64 {
            return Err(mismatch("unexpected signing transaction read result"));
        }
        let mut block = [0; BLOCK];
        let bytes = &mut block[..r.count];
        load(read, r.buffer, bytes)?;
        if tail.get(..r.count) != Some(bytes) {
            return Err(mismatch("guest signing read differs from the packed transaction"));
        }
        self.calls += 1;
        self.bytes += r.count;
        Ok(())
    }
}
