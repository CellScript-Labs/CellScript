// SPDX-License-Identifier: MIT
//! Bind the ordered signing operations of a checked bundle to returning
//! machine calls. A site can execute zero, one or many times. Only a trusted
//! VM observation can select the path through the checked call inventory.
use super::{Operation, Personalization, FRAMED_HELPER, FRAMED_PROFILE, GATHER_HELPER, HELPER, RAW_HELPER};
use crate::{CheckerBudgets, CheckerError, CheckerRejectionCode, CheckerReport, ParsedElf, VerifiedLoweringRecord};
use std::collections::{BTreeMap, VecDeque};

mod capture;
pub use capture::{Capture, Expected, Invocation, Review, MAX_CALLS};

fn mismatch(message: &'static str) -> CheckerError {
    CheckerError::new(CheckerRejectionCode::V2420TypedMachineBindingInvalid, message)
}

/// Machine coordinates refer to the admitted ELF. The return address
/// distinguishes two uses of the same helper within a single typed block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub entry: u64,
    pub resume: u64,
}

#[derive(Debug)]
pub struct Program {
    artifact: String,
    artifact_bytes: u64,
    semantic: String,
    interface: String,
    sites: Vec<Operation>,
    locations: Vec<Location>,
    // There are at most four signing helper entries.
    targets: Vec<u64>,
    returns: BTreeMap<u64, usize>,
    ecalls: Vec<u64>,
}

fn identity(operation: &Operation) -> (&str, u32, &'static str) {
    match operation {
        Operation::RawWithoutCellDeps(site) => (&site.entry, site.block, RAW_HELPER),
        Operation::Packed(site) => {
            let symbol = if site.profile == FRAMED_PROFILE {
                FRAMED_HELPER
            } else if site.personalization == Personalization::CkbDefaultHash {
                GATHER_HELPER
            } else {
                HELPER
            };
            (&site.entry, site.block, symbol)
        }
    }
}

impl Program {
    /// Run the ordinary independent checker. No caller-supplied list of
    /// trusted PCs or inferred branch choices can replace bundle admission.
    pub fn admit(
        artifact: &[u8],
        metadata: &[u8],
        record: &[u8],
        source_map: &[u8],
        budgets: &CheckerBudgets,
    ) -> Result<(CheckerReport, Self), CheckerError> {
        crate::checker::check_signing_bundle(artifact, metadata, record, source_map, budgets)
    }

    pub fn sites(&self) -> &[Operation] {
        &self.sites
    }

    pub fn locations(&self) -> &[Location] {
        &self.locations
    }

    pub fn artifact_hash(&self) -> &str {
        &self.artifact
    }

    pub fn interface_hash(&self) -> &str {
        &self.interface
    }

    pub fn typed_semantics_hash(&self) -> &str {
        &self.semantic
    }

    pub(crate) fn bind(record: &VerifiedLoweringRecord, elf: &ParsedElf, sites: Vec<Operation>) -> Result<Self, CheckerError> {
        let mut targets = BTreeMap::new();
        for entry in &record.entries {
            let Some(symbol) = entry.id.strip_prefix("runtime:") else { continue };
            if !matches!(symbol, HELPER | GATHER_HELPER | FRAMED_HELPER | RAW_HELPER) {
                continue;
            }
            let block =
                record.blocks.iter().find(|b| b.id == entry.entry_block).ok_or_else(|| mismatch("missing signing helper entry"))?;
            if block.owner_entry != entry.id || targets.insert(block.range.start, symbol).is_some() {
                return Err(mismatch("ambiguous signing helper entry"));
            }
        }

        let mut locations = Vec::with_capacity(sites.len());
        let mut returns = BTreeMap::new();
        if !targets.is_empty() || !sites.is_empty() {
            // Keep one queue for all four profiles. Comparing a separate
            // count per profile would miss a swap of two different hashes.
            let mut actual = BTreeMap::<(&str, u32), VecDeque<(&str, Location)>>::new();
            let mut blocks = record.blocks.iter().collect::<Vec<_>>();
            blocks.sort_by_key(|b| b.range.start);
            let mut current = BTreeMap::new();
            let mut edges = elf.control_flow.iter().filter(|e| targets.contains_key(&e.target)).peekable();
            for block in blocks {
                let owner = block.owner_entry.as_str();
                if let Some(id) = block.lowering_block_id {
                    current.insert(owner, id);
                }
                while let Some(edge) = edges.next_if(|e| block.range.contains(e.address)) {
                    let id = *current.get(owner).ok_or_else(|| mismatch("signing call outside a typed block"))?;
                    let index = elf
                        .instructions
                        .binary_search_by_key(&edge.address, |i| i.address)
                        .map_err(|_| mismatch("missing signing call instruction"))?;
                    if !matches!(elf.instructions[index].word & 0xfff, 0x0ef | 0x0e7) {
                        return Err(mismatch("signing helper requires a returning machine call"));
                    }
                    let resume = edge.address.checked_add(4).ok_or_else(|| mismatch("signing return address overflow"))?;
                    actual.entry((owner, id)).or_default().push_back((targets[&edge.target], Location { entry: edge.target, resume }));
                }
            }
            for (index, site) in sites.iter().enumerate() {
                let (owner, block, symbol) = identity(site);
                let (callee, location) = actual
                    .get_mut(&(owner, block))
                    .and_then(VecDeque::pop_front)
                    .ok_or_else(|| mismatch("missing typed signing call"))?;
                if symbol != callee || returns.insert(location.resume, index).is_some() {
                    return Err(mismatch("signing call order differs from the typed block"));
                }
                locations.push(location);
            }
            if edges.next().is_some() || actual.values().any(|q| !q.is_empty()) {
                return Err(mismatch("unexpected signing call in the executable"));
            }
        }
        Ok(Self {
            artifact: record.artifact_hash.clone(),
            artifact_bytes: record.artifact_size_bytes,
            semantic: record.typed_semantics_hash.clone(),
            interface: record.typed_semantics.interface_hash.clone(),
            sites,
            locations,
            targets: targets.into_keys().collect(),
            returns,
            ecalls: elf.instructions.iter().filter(|i| i.word == 0x73).map(|i| i.address).collect(),
        })
    }
}
