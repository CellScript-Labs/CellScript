//! Select a bounded payload from a physical witness slot. The caller
//! resolves any group-relative coordinate against the actual transaction.
//! The table offsets are shared, but only the selected BytesOpt is decoded.
use crate::runtime_errors::CellScriptRuntimeError;
pub use cellscript_artifact_checker::view_types::{WitnessBytesOwner, WitnessBytesViewType};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundedWitness<'a> {
    pub slot: usize,
    pub view: WitnessBytesViewType,
    /// Start of the payload in the serialized witness, after any length word.
    pub offset: usize,
    pub bytes: &'a [u8],
}

/// Resolve the physical slot, framing and declared maximum before selecting
/// any record. A present empty field succeeds even at a maximum of zero.
/// A missing slot mirrors a failed LOAD_WITNESS. Host input cannot certify
/// the actual SourceView, the transaction or the success of a VM syscall.
pub fn bounded_witness<B: AsRef<[u8]>>(
    witnesses: &[B],
    slot: usize,
    view: WitnessBytesViewType,
) -> Result<BoundedWitness<'_>, CellScriptRuntimeError> {
    use CellScriptRuntimeError::{SyscallFailed, WitnessBoundExceeded};
    if view.maximum > crate::ast::MAX_WITNESS_BYTES_VIEW {
        return Err(WitnessBoundExceeded);
    }
    let witness = witnesses.get(slot).ok_or(SyscallFailed)?.as_ref();
    let range = payload_range(witness, view.owner).map_err(FieldError::runtime)?;
    if range.len() as u64 > view.maximum {
        return Err(WitnessBoundExceeded);
    }
    Ok(BoundedWitness { slot, view, offset: range.start, bytes: &witness[range] })
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum FieldError {
    ShortHeader,
    InvalidOffsets,
    PastEnd,
    Absent,
    ShortLength,
    InvalidLength,
}

impl FieldError {
    fn runtime(self) -> CellScriptRuntimeError {
        use CellScriptRuntimeError::{WitnessFieldAbsent, WitnessFieldTruncated, WitnessMalformed};
        match self {
            Self::PastEnd => WitnessFieldTruncated,
            Self::Absent => WitnessFieldAbsent,
            Self::ShortHeader | Self::InvalidOffsets | Self::ShortLength | Self::InvalidLength => WitnessMalformed,
        }
    }
}

pub(crate) fn payload_range(bytes: &[u8], owner: WitnessBytesOwner) -> Result<Range<usize>, FieldError> {
    if owner == WitnessBytesOwner::Raw {
        return Ok(0..bytes.len());
    }
    if bytes.len() < 16 {
        return Err(FieldError::ShortHeader);
    }
    let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("bounded u32 slice")) as usize;
    let [total, lock, entry, output] = [word(0), word(4), word(8), word(12)];
    if total != bytes.len() || lock != 16 || entry < lock || output < entry {
        return Err(FieldError::InvalidOffsets);
    }
    if output > total {
        return Err(FieldError::PastEnd);
    }
    let field = match owner {
        WitnessBytesOwner::Lock => lock..entry,
        WitnessBytesOwner::Entry => entry..output,
        WitnessBytesOwner::OutputType => output..total,
        WitnessBytesOwner::Raw => unreachable!("raw witnesses bypass the table"),
    };
    if field.is_empty() {
        return Err(FieldError::Absent);
    }
    if field.len() < 4 {
        return Err(FieldError::ShortLength);
    }
    if word(field.start) != field.len() - 4 {
        return Err(FieldError::InvalidLength);
    }
    Ok(field.start + 4..field.end)
}
