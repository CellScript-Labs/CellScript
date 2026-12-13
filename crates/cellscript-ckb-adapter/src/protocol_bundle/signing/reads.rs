// SPDX-License-Identifier: MIT
//! Resolve authorized logical reads against the current Molecule transaction.
//! Only the session can edit a witness. Seal offsets in the plan always refer
//! to the original lock and are adjusted using the accepted response widths.
use super::{PackedTranscript, Writer};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::{Span, MAX_DOMAIN, MAX_LOCAL_BYTES, MAX_SPANS};
use ckb_types::{
    packed::{Transaction, WitnessArgsReader},
    prelude::*,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Read {
    /// Absolute range. When any seal can resize, this must precede the witness vector.
    Packed(Span),
    /// Contents of a witness, without the Molecule Bytes length.
    Witness { slot: u32 },
    /// A leading witness preceded by its current little-endian u64 byte count.
    FramedWitness { slot: u32 },
    /// Exactly one final seal in its author's lock field.
    Seal { writer: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcript {
    pub personalization: Vec<u8>,
    pub prefix: Vec<u8>,
    pub reads: Vec<Read>,
    pub suffix: Vec<u8>,
}

fn span(tx: &Transaction, data: &[u8]) -> Result<Span> {
    let offset = (data.as_ptr() as usize).checked_sub(tx.as_slice().as_ptr() as usize).context("read outside transaction")?;
    Ok(Span { offset: offset.try_into()?, length: data.len().try_into()? })
}

impl Transcript {
    /// At admission every writer has its placeholder width. At dispatch every
    /// width that can affect this request must be known from a predecessor.
    pub(super) fn resolve(
        &self,
        tx: &Transaction,
        writers: &[Writer],
        width: impl Fn(usize) -> Result<usize>,
    ) -> Result<PackedTranscript> {
        ensure!(
            self.reads.len() <= MAX_SPANS
                && self.prefix.len() <= MAX_LOCAL_BYTES
                && self.suffix.len() <= MAX_LOCAL_BYTES
                && self.personalization.len() <= MAX_DOMAIN,
            "signing transcript exceeds packed profile limits"
        );
        let mut prefix = self.prefix.clone();
        let mut spans = Vec::with_capacity(self.reads.len());
        let witnesses = tx.as_reader().witnesses();
        for (index, read) in self.reads.iter().enumerate() {
            spans.push(match read {
                Read::Packed(s) => s.clone(),
                Read::Witness { slot } | Read::FramedWitness { slot } => {
                    let raw = witnesses.get(*slot as usize).context("missing transcript witness")?.raw_data();
                    if matches!(read, Read::FramedWitness { .. }) {
                        ensure!(index == 0, "u64 witness framing must be the first read");
                        prefix.extend_from_slice(&(raw.len() as u64).to_le_bytes());
                    }
                    span(tx, raw)?
                }
                Read::Seal { writer } => {
                    let target = &writers.get(*writer).context("unknown seal reader target")?.seal;
                    let raw = witnesses.get(target.slot as usize).context("missing seal slot")?.raw_data();
                    let lock = WitnessArgsReader::from_slice(raw)?.lock().to_opt().context("missing seal lock")?.raw_data();
                    let mut start = target.offset as usize;
                    for (i, other) in writers.iter().enumerate() {
                        let s = &other.seal;
                        if s.slot == target.slot && s.offset < target.offset && s.can_resize() {
                            let length = width(i)?;
                            start = start
                                .checked_sub(s.placeholder as usize)
                                .and_then(|v| v.checked_add(length))
                                .context("seal displacement overflow")?;
                        }
                    }
                    let end = start.checked_add(width(*writer)?).context("seal extent overflow")?;
                    span(tx, lock.get(start..end).context("resolved seal outside lock")?)?
                }
            });
        }
        let resolved = PackedTranscript { personalization: self.personalization.clone(), prefix, spans, suffix: self.suffix.clone() };
        resolved.chunks(tx.as_slice())?;
        Ok(resolved)
    }
}
