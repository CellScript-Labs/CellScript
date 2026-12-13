//! Application predicates on a named physical witness reader. These do
//! not infer an ABI, a guest read, or permission to write the slot.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum WitnessExpectation {
    Absent {},
    Bytes { offset: u32, bytes: String, exact_size: Option<u32> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WitnessRead {
    pub index: u32,
    pub field: ProtocolWitnessField,
    pub expect: WitnessExpectation,
}

enum Payload<'a> {
    Absent,
    Committed,
    Present(&'a str),
}

impl<'a> Payload<'a> {
    fn optional(bytes: Option<&'a str>, commitment: Option<&str>) -> Self {
        match (bytes, commitment) {
            (Some(bytes), _) => Self::Present(bytes),
            (None, Some(_)) => Self::Committed,
            (None, None) => Self::Absent,
        }
    }

    fn resolve(slot: &'a ProtocolWitnessSlot, field: ProtocolWitnessField) -> Result<Self> {
        use ProtocolWitnessField::*;
        match (slot, field) {
            (ProtocolWitnessSlot::Raw { raw }, Raw) => Ok(Self::Present(&raw.bytes)),
            (ProtocolWitnessSlot::WitnessArgs(args), Lock) => Ok(Self::optional(args.lock_bytes.as_deref(), args.lock.as_deref())),
            (ProtocolWitnessSlot::WitnessArgs(args), InputType) => {
                Ok(Self::optional(args.input_type_bytes.as_deref(), args.input_type.as_deref()))
            }
            (ProtocolWitnessSlot::WitnessArgs(args), OutputType) => {
                Ok(Self::optional(args.output_type_bytes.as_deref(), args.output_type.as_deref()))
            }
            _ => Err(CompileError::without_span("witness reader representation does not match the transaction")),
        }
    }
}

impl WitnessRead {
    pub(super) fn assess<'a>(
        &'a self,
        name: &'a str,
        claim: &'a ProtocolWitnessClaim,
        slots: &[ProtocolWitnessSlot],
        conflicts: &mut Vec<ProtocolBundleConflict>,
        unknown: &mut Vec<ProtocolBundleConflict>,
        pending: &mut PendingReads<'a>,
    ) -> Result<()> {
        if let WitnessExpectation::Bytes { bytes, .. } = &self.expect {
            canonical_hex_bytes(bytes, "required witness bytes")?;
        }
        let key = format!("{name}:{}:{}@witness[{}].{:?}", claim.artifact, claim.name, claim.index, claim.field);
        let owner = vec![claim.artifact.clone()];
        if claim.ownership != ProtocolWitnessOwnership::SharedRead || (claim.index, claim.field) != (self.index, self.field) {
            push_conflict(
                conflicts,
                "RC212",
                "witness-read",
                key,
                owner,
                format!("requires a shared reader at witness[{}].{:?}", self.index, self.field),
            );
            return Ok(());
        }
        // The bundle records a missing physical slot as PB211. That is
        // different from an absent optional field in a present slot.
        let Some(slot) = slots.get(self.index as usize) else { return Ok(()) };
        let failure = match (&self.expect, Payload::resolve(slot, self.field)?) {
            (WitnessExpectation::Absent {}, Payload::Absent) => return Ok(()),
            (WitnessExpectation::Absent {}, _) => "field must be absent".into(),
            (WitnessExpectation::Bytes { .. }, Payload::Absent) => "field must be present".into(),
            (WitnessExpectation::Bytes { offset, bytes, exact_size }, Payload::Committed) => {
                pending.0.entry((claim.index, claim.field)).or_default().push(Read {
                    name,
                    artifact: &claim.artifact,
                    start: u64::from(*offset),
                    hex: &bytes[2..],
                    size: *exact_size,
                });
                push_conflict(unknown, "RC307", "witness-read", key, owner, "only a witness commitment is available");
                return Ok(());
            }
            (WitnessExpectation::Bytes { offset, bytes, exact_size }, Payload::Present(data)) => {
                if matches_bytes(data, *offset, bytes, *exact_size) {
                    return Ok(());
                }
                format!("byte predicate failed at offset {offset} for {} witness bytes", data.len() / 2 - 1)
            }
        };
        push_conflict(conflicts, "RC213", "witness-read", key, owner, failure);
        Ok(())
    }
}

// A missing payload prevents a positive byte check. Contradictory read
// requirements can still be disproved without opening the commitment.
#[derive(Default)]
pub(super) struct PendingReads<'a>(BTreeMap<(u32, ProtocolWitnessField), Vec<Read<'a>>>);

struct Read<'a> {
    name: &'a str,
    artifact: &'a str,
    start: u64,
    hex: &'a str,
    size: Option<u32>,
}

impl Read<'_> {
    fn end(&self) -> u64 {
        self.start + (self.hex.len() / 2) as u64
    }
}

impl PendingReads<'_> {
    pub(super) fn check(self, conflicts: &mut Vec<ProtocolBundleConflict>) {
        for ((index, field), mut reads) in self.0 {
            reads.sort_by_key(|r| r.start);
            let exact = reads.iter().find(|r| r.size.is_some());
            let mut longest = &reads[0];
            for read in &reads {
                let conflict = if let Some(bound) = exact
                    && (read.size.is_some() && read.size != bound.size || bound.size.is_some_and(|s| read.end() > u64::from(s)))
                {
                    Some((bound, "inconsistent field lengths"))
                } else if read.start < longest.end() {
                    // Earlier consistent reads form one known interval up to
                    // the furthest end. Compare each incoming byte at most once.
                    let start = ((read.start - longest.start) * 2) as usize;
                    let shared = (longest.hex.len() - start).min(read.hex.len());
                    (longest.hex[start..start + shared] != read.hex[..shared]).then_some((longest, "incompatible overlapping bytes"))
                } else {
                    None
                };
                if let Some((other, reason)) = conflict {
                    push_conflict(
                        conflicts,
                        "RC214",
                        "witness-read",
                        format!("witness[{index}].{field:?}"),
                        claim_artifacts([other.artifact, read.artifact].into_iter()),
                        format!("{} and {} require {reason}", other.name, read.name),
                    );
                    break;
                }
                if read.end() > longest.end() {
                    longest = read;
                }
            }
        }
    }
}
