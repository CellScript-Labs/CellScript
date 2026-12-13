//! Whole-slot witnesses are selected by a manifest field, never by guessing
//! whether their payload parses as a WitnessArgs table.
use super::*;
use std::collections::BTreeSet;

#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum WitnessWire {
    Raw { raw: CompleteSlot },
    WitnessArgs(WitnessArgsWire),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CompleteSlot {
    schema_hash: String,
    commitment: String,
    bytes: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Claim {
    name: String,
    artifact: String,
    index: u32,
    field: String,
    abi: String,
    ownership: String,
    value_commitment: Option<String>,
    signing_domain: Option<String>,
}

pub(super) fn frozen_slots(bundle: &BundleWire) -> Result<BTreeSet<usize>> {
    let slots = &bundle.transaction.witnesses;
    let mut frozen = BTreeSet::new();
    let mut domains = HashMap::new();
    let mut writers = HashSet::new();
    for (index, witness) in slots.iter().enumerate() {
        if let WitnessWire::Raw { raw } = witness {
            require_hash32("raw witness schema hash", &raw.schema_hash)?;
            require_hash32("raw witness commitment", &raw.commitment)?;
            frozen.insert(index);
        }
    }
    let mut names = HashSet::new();
    for claim in &bundle.witnesses {
        if claim.name.is_empty()
            || claim.name.len() > 512
            || claim.name.chars().any(char::is_control)
            || !names.insert((&claim.artifact, &claim.name))
        {
            bail!("invalid or duplicate ProtocolBundle witness claim name");
        }
        let i = claim.index as usize;
        let Some(WitnessWire::Raw { raw }) = slots.get(i) else {
            if claim.field == "raw" {
                bail!("raw claim has no whole witness at index {i}");
            }
            continue;
        };
        let domain = claim.signing_domain.as_deref().context("missing raw witness signing domain")?;
        if claim.field != "raw"
            || claim.abi != raw.schema_hash
            || claim.value_commitment.as_ref() != Some(&raw.commitment)
            || !bundle.artifacts.iter().any(|artifact| artifact.id == claim.artifact)
            || domain.trim().is_empty()
            || domain.len() > 512
            || domain.chars().any(char::is_control)
            || domains.insert(i, domain).is_some_and(|old| old != domain)
        {
            bail!("raw witness {i} has inconsistent schema, ownership, domain or bytes");
        }
        match claim.ownership.as_str() {
            "exclusive-write" if writers.insert(i) => {}
            "shared-read" => {}
            _ => bail!("invalid or duplicate raw witness writer at index {i}"),
        }
    }
    if writers.len() != frozen.len() {
        bail!("every raw witness requires exactly one writer");
    }
    Ok(frozen)
}

pub(super) fn pack_slot(index: usize, witness: &WitnessWire) -> Result<Bytes> {
    match witness {
        WitnessWire::WitnessArgs(fields) => Ok(parse_witness(index, fields)?.as_bytes()),
        WitnessWire::Raw { raw } => {
            if raw.bytes.len() > 8 * 1024 * 1024 {
                bail!("raw witness {index} exceeds the hex input budget");
            }
            let bytes = parse_hex("raw witness bytes", &raw.bytes)?;
            if hash_hex(&bytes) != raw.commitment {
                bail!("raw witness {index} does not match its commitment");
            }
            Ok(Bytes::from(bytes))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RawHead {
    pub slot: u32,
    pub schema: String,
    pub domain: String,
    pub commitment: String,
}

/// A raw head can be staged only when the admitted Lock owns the whole
/// placeholder and no shared reader relies on its unsigned commitment.
/// The ordinary SDK unlocker continues to freeze every raw slot.
pub(super) fn raw_head(bundle: &BundleWire, group: &ProtocolBundleScriptGroupEvidence) -> Option<RawHead> {
    if group.script_role != "lock" || !group.direct_script_group {
        return None;
    }
    let index = group.input_indexes.iter().find(|input| input.group_index == 0)?.global_index;
    let WitnessWire::Raw { raw } = bundle.transaction.witnesses.get(index as usize)? else {
        return None;
    };
    let mut claims = bundle.witnesses.iter().filter(|claim| claim.index == index);
    let owner = claims.next()?;
    if claims.next().is_some() || owner.ownership != "exclusive-write" || owner.artifact != group.artifact {
        return None;
    }
    Some(RawHead {
        slot: index,
        schema: raw.schema_hash.clone(),
        domain: owner.signing_domain.clone()?,
        commitment: raw.commitment.clone(),
    })
}
