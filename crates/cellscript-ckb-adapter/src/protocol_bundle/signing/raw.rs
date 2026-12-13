// SPDX-License-Identifier: MIT
//! Commit the entire per-slot write plan before ProtocolBundle admission.
use super::{canonical_hash, SealField, Writer, MAX_SEAL, MAX_WRITERS};
use anyhow::{ensure, Context, Result};

/// Put the result in the raw slot's schema_hash and its exclusive claim's
/// ABI. Each raw writer supplies the application's layout digest in its
/// SealField. Signing policy and transcript checks remain independent.
pub fn raw_seal_schema(slot: u32, writers: &[Writer]) -> Result<String> {
    ensure!((1..=MAX_WRITERS).contains(&writers.len()), "invalid writer count");
    let mut reservations = Vec::new();
    let mut layout = None;
    let mut intervals = Vec::new();
    for (index, writer) in writers.iter().enumerate().filter(|(_, w)| w.seal.slot == slot) {
        let seal = &writer.seal;
        let SealField::Raw { schema_hash, commitment, .. } = &seal.field else { anyhow::bail!("mixed raw and WitnessArgs writers") };
        super::super::require_hash32("raw layout", schema_hash)?;
        super::super::require_hash32("raw commitment", commitment)?;
        ensure!(layout.replace(&seal.field).is_none_or(|prior| prior == &seal.field), "conflicting raw slot declarations");
        ensure!(!seal.can_resize() && (1..=MAX_SEAL).contains(&seal.placeholder), "raw seal requires a fixed width");
        let end = seal.offset.checked_add(seal.placeholder).context("raw seal range overflow")?;
        intervals.push(seal.offset..end);
        reservations.push((index, writer.owner, writer.verifier, writer.policy, seal));
    }
    ensure!(!reservations.is_empty(), "raw slot has no reservations");
    intervals.sort_unstable_by_key(|range| range.start);
    ensure!(intervals.windows(2).all(|pair| pair[0].end <= pair[1].start), "overlapping raw seals");
    Ok(format!("0x{}", canonical_hash("cellscript-raw-seal-layout-v1", &(slot, reservations))?))
}
