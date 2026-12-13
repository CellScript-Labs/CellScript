// SPDX-License-Identifier: MIT
//! The CPC policy fixes the framing of each consecutive approval. A writer
//! owns the entire encoded seal, including its own length when present.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SealEncoding {
    /// Exactly this many proof bytes, with no header.
    Fixed { bytes: u32 },
    /// Little-endian u32 payload length followed by the proof.
    #[serde(rename = "u32-le")]
    U32Le { minimum: u32, maximum: u32 },
}

impl SealEncoding {
    /// Session limits apply to the complete encoded seal.
    pub fn encoded_bounds(self) -> Result<(u32, u32)> {
        match self {
            Self::Fixed { bytes } => {
                ensure!((1..=MAX_SEAL).contains(&bytes), "invalid fixed CPC seal width");
                Ok((bytes, bytes))
            }
            Self::U32Le { minimum, maximum } => {
                ensure!(minimum > 0 && minimum <= maximum && maximum <= MAX_SEAL - 4, "invalid framed CPC proof bounds");
                Ok((minimum + 4, maximum + 4))
            }
        }
    }

    pub fn encode(self, proof: &[u8]) -> Result<Vec<u8>> {
        self.encoded_bounds()?;
        let length = u32::try_from(proof.len())?;
        match self {
            Self::Fixed { bytes } => {
                ensure!(length == bytes, "wrong fixed CPC proof length");
                Ok(proof.to_vec())
            }
            Self::U32Le { minimum, maximum } => {
                ensure!((minimum..=maximum).contains(&length), "CPC proof outside policy bounds");
                Ok([length.to_le_bytes().as_slice(), proof].concat())
            }
        }
    }

    fn take(self, input: &[u8]) -> Result<(&[u8], &[u8])> {
        self.encoded_bounds()?;
        let (length, payload) = match self {
            Self::Fixed { bytes } => (bytes, input),
            Self::U32Le { minimum, maximum } => {
                let (header, payload) = input.split_first_chunk::<4>().context("missing CPC length prefix")?;
                let length = u32::from_le_bytes(*header);
                ensure!((minimum..=maximum).contains(&length), "CPC proof outside policy bounds");
                (length, payload)
            }
        };
        payload.split_at_checked(length as usize).context("truncated CPC proof")
    }

    /// Check a single response inside Authority::verify before invoking
    /// the member's actual verification algorithm on the returned bytes.
    pub fn decode(self, seal: &[u8]) -> Result<&[u8]> {
        let (proof, rest) = self.take(seal)?;
        ensure!(rest.is_empty(), "unexpected bytes after CPC proof");
        Ok(proof)
    }
}

impl Plan {
    /// Parse the final extra WitnessArgs lock in approval order. This
    /// checks framing only. Verify each proof against its member and digest.
    pub fn proofs<'a>(&self, lock: &'a [u8]) -> Result<Vec<&'a [u8]>> {
        ensure!((1..=MAX_WRITERS).contains(&self.approvals.len()), "invalid CPC approval count");
        let mut proofs = Vec::with_capacity(self.approvals.len());
        let mut rest = lock;
        for (i, member) in self.approvals.iter().enumerate() {
            let (proof, tail) = member.encoding.take(rest).with_context(|| format!("CPC approval {i}"))?;
            proofs.push(proof);
            rest = tail;
        }
        ensure!(rest.is_empty(), "unexpected bytes after CPC approvals");
        Ok(proofs)
    }
}
