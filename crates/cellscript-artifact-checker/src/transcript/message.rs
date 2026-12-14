// SPDX-License-Identifier: MIT
//! Concrete signing input after the application has authorized and resolved
//! the reads. A descriptor commits to framing even if two byte streams agree.
use super::{invalid, PackedTranscript, Span, MAX_DOMAIN, MAX_LOCAL_BYTES, MAX_SPANS};
use crate::{canonical_hash, CheckerError};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

pub const PROFILE: &str = "cellscript-resolved-signing-message-v1";
pub const MAX_DIRECT_BYTES: usize = 65536;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Mode {
    Blake2b256 { personalization: Vec<u8> },
    Direct {},
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Frame {
    Raw,
    U32Le,
    U64Le,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub frame: Frame,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SigningTranscript {
    pub mode: Mode,
    pub parts: Vec<Part>,
    pub prefix: Vec<u8>,
    pub suffix: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum SigningMessage {
    Blake2b256 { digest: [u8; 32] },
    Direct { bytes: Vec<u8> },
}

impl SigningMessage {
    /// A 32-byte direct message still has no digest.
    pub fn digest(&self) -> Result<[u8; 32], CheckerError> {
        match self {
            Self::Blake2b256 { digest } => Ok(*digest),
            Self::Direct { .. } => Err(invalid("direct signing message has no digest")),
        }
    }
}

impl SigningTranscript {
    /// Length of the complete ordered input, before any digest operation.
    pub fn input_bytes(&self) -> Result<usize, CheckerError> {
        self.measure(None)
    }

    /// Size an authorized resize before signature dispatch. Each occurrence
    /// has its own width and frame. This grants no access to projected bytes.
    pub fn projected_input_bytes(&self, widths: &[u32]) -> Result<usize, CheckerError> {
        if widths.len() != self.parts.len() {
            return Err(invalid("missing or extra signing width"));
        }
        self.measure(Some(widths))
    }

    fn measure(&self, widths: Option<&[u32]>) -> Result<usize, CheckerError> {
        if self.parts.len() > MAX_SPANS || self.prefix.len() > MAX_LOCAL_BYTES || self.suffix.len() > MAX_LOCAL_BYTES {
            return Err(invalid("signing message exceeds part or local byte limits"));
        }
        if let Mode::Blake2b256 { personalization } = &self.mode
            && personalization.len() > MAX_DOMAIN
        {
            return Err(invalid("signing message domain too long"));
        }
        let mut length = self.prefix.len() + self.suffix.len();
        for (index, part) in self.parts.iter().enumerate() {
            part.span.offset.checked_add(part.span.length).ok_or_else(|| invalid("signing message span overflow"))?;
            let size = widths.map_or(part.span.length, |values| values[index]);
            let frame = match part.frame {
                Frame::Raw => 0,
                Frame::U32Le => 4,
                Frame::U64Le => 8,
            };
            length = length
                .checked_add(frame)
                .and_then(|n| n.checked_add(size as usize))
                .ok_or_else(|| invalid("signing message length overflow"))?;
        }
        if matches!(self.mode, Mode::Direct {}) && length > MAX_DIRECT_BYTES {
            return Err(invalid("direct signing message exceeds byte limit"));
        }
        Ok(length)
    }

    /// Only a plain packed BLAKE2b operation may be compared with a guest
    /// hash site. Framed host reads have their own descriptor.
    pub fn packed(&self) -> Result<Option<PackedTranscript>, CheckerError> {
        self.input_bytes()?;
        let Mode::Blake2b256 { personalization } = &self.mode else { return Ok(None) };
        if self.parts.iter().any(|p| p.frame != Frame::Raw) {
            return Ok(None);
        }
        Ok(Some(PackedTranscript {
            personalization: personalization.clone(),
            prefix: self.prefix.clone(),
            spans: self.parts.iter().map(|p| p.span.clone()).collect(),
            suffix: self.suffix.clone(),
        }))
    }

    pub fn descriptor_hash(&self) -> Result<String, CheckerError> {
        match self.packed()? {
            Some(input) => input.descriptor_hash(),
            None => canonical_hash(PROFILE, self),
        }
    }

    /// Each declared length comes from the very span that contributes
    /// the next bytes. Repeated and present-empty reads retain their frames.
    pub fn chunks<'a>(&'a self, packed: &'a [u8]) -> Result<Vec<Cow<'a, [u8]>>, CheckerError> {
        self.input_bytes()?;
        let mut result = Vec::with_capacity(2 * self.parts.len() + 2);
        result.push(Cow::Borrowed(self.prefix.as_slice()));
        for Part { frame, span } in &self.parts {
            let end = (span.offset + span.length) as usize;
            let bytes = packed.get(span.offset as usize..end).ok_or_else(|| invalid("signing span outside transaction"))?;
            match frame {
                Frame::Raw => {}
                Frame::U32Le => result.push(Cow::Owned(span.length.to_le_bytes().to_vec())),
                Frame::U64Le => result.push(Cow::Owned(u64::from(span.length).to_le_bytes().to_vec())),
            }
            result.push(Cow::Borrowed(bytes));
        }
        result.push(Cow::Borrowed(self.suffix.as_slice()));
        Ok(result)
    }

    pub fn evaluate(&self, packed: &[u8]) -> Result<SigningMessage, CheckerError> {
        let chunks = self.chunks(packed)?;
        Ok(match &self.mode {
            Mode::Direct {} => SigningMessage::Direct { bytes: chunks.concat() },
            Mode::Blake2b256 { personalization } => {
                SigningMessage::Blake2b256 { digest: super::digest_chunks(personalization, chunks) }
            }
        })
    }
}

#[cfg(test)]
mod tests;
