// SPDX-License-Identifier: MIT
//! Resolve authorized logical reads against the current Molecule transaction.
//! Only the session can edit a witness. Seal offsets in the plan always refer
//! to the original payload and are adjusted using the accepted response widths.
use super::{Frame, Mode, SigningTranscript, Writer};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::message::Part;
use cellscript_artifact_checker::transcript::{Span, MAX_SPANS};
use ckb_types::{packed::Transaction, prelude::*};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Read {
    /// Absolute range. When any seal can resize, this must precede the witness vector.
    Packed { span: Span, frame: Frame },
    /// Witness contents with the selected length framing at this position.
    Witness { slot: u32, frame: Frame },
    /// Exactly one final seal in its author's declared payload.
    Seal { writer: usize, frame: Frame },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcript {
    pub mode: Mode,
    pub prefix: Vec<u8>,
    pub reads: Vec<Read>,
    pub suffix: Vec<u8>,
}

fn span(tx: &Transaction, data: &[u8]) -> Result<Span> {
    let offset = (data.as_ptr() as usize).checked_sub(tx.as_slice().as_ptr() as usize).context("read outside transaction")?;
    Ok(Span { offset: offset.try_into()?, length: data.len().try_into()? })
}

impl Transcript {
    pub(super) fn initial(&self, tx: &Transaction, writers: &[Writer]) -> Result<SigningTranscript> {
        self.resolve(tx, writers, |i| Ok(writers[i].seal.placeholder as usize))
    }

    /// At admission every writer has its placeholder width. At dispatch every
    /// width that can affect this request must be known from a predecessor.
    pub(super) fn resolve(
        &self,
        tx: &Transaction,
        writers: &[Writer],
        width: impl Fn(usize) -> Result<usize>,
    ) -> Result<SigningTranscript> {
        ensure!(self.reads.len() <= MAX_SPANS, "too many signing reads");
        let mut parts = Vec::with_capacity(self.reads.len());
        let witnesses = tx.as_reader().witnesses();
        for read in &self.reads {
            let (span, frame) = match read {
                Read::Packed { span, frame } => {
                    let end = span.offset.checked_add(span.length).context("signing message span overflow")?;
                    ensure!(end as usize <= tx.as_slice().len(), "signing span outside transaction");
                    (span.clone(), *frame)
                }
                Read::Witness { slot, frame } => {
                    let raw = witnesses.get(*slot as usize).context("missing transcript witness")?.raw_data();
                    (span(tx, raw)?, *frame)
                }
                Read::Seal { writer, frame } => {
                    let target = &writers.get(*writer).context("unknown seal reader target")?.seal;
                    let raw = witnesses.get(target.slot as usize).context("missing seal slot")?.raw_data();
                    let payload = target.field.payload(raw)?;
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
                    (span(tx, payload.get(start..end).context("resolved seal outside payload")?)?, *frame)
                }
            };
            parts.push(Part { span, frame });
        }
        // The initial placeholders can be wider than any final signature.
        // Admission measures the declared range. Evaluation checks the
        // concrete spans and message size on the actual candidate.
        Ok(SigningTranscript { mode: self.mode.clone(), prefix: self.prefix.clone(), parts, suffix: self.suffix.clone() })
    }
}
