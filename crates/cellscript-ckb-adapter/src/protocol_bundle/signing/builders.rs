// SPDX-License-Identifier: MIT
//! Recover an ordered list of typed hash operations from the exact entry
//! builder admitted by the application. A serialized report cannot establish
//! trust in its own bundle hash. Compare that hash to local admission first.
use super::super::{
    parse_raw_hash32, require_hash32, BundleWire, ProtocolBundleMaterializationEvidence, ProtocolBundleReadyToSignEvidence,
    ProtocolBundleScriptGroupEvidence, MAX_PROTOCOL_BUNDLE_REPORT_BYTES,
};
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::{
    canonical_hash,
    transcript::{Operation, Site},
};
use serde_json::Value;

const BUILDER: &str = "cellscript-generated-action-builder-v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::protocol_bundle) struct BuilderBinding {
    bundle_hash: String,
    artifact: String,
    role: String,
    script: [u8; 32],
    executable: [u8; 32],
    interface: [u8; 32],
    semantics: [u8; 32],
    manifest: [u8; 32],
    raw_head: Option<super::super::witness::RawHead>,
}

pub(in crate::protocol_bundle) fn builder_bindings(
    bundle_hash: &str,
    bundle: &BundleWire,
    groups: &[ProtocolBundleScriptGroupEvidence],
) -> Result<Vec<BuilderBinding>> {
    let mut out = Vec::new();
    for artifact in &bundle.artifacts {
        let Some(manifest) = &artifact.builder_manifest_hash else { continue };
        let group = groups.iter().find(|g| g.artifact == artifact.id).context("missing builder Script group")?;
        if !group.direct_script_group
            || !matches!((group.entry_kind.as_str(), group.script_role.as_str()), ("action", "type" | "lock") | ("lock", "lock"))
        {
            continue;
        }
        out.push(BuilderBinding {
            bundle_hash: bundle_hash.to_owned(),
            artifact: artifact.id.clone(),
            role: group.script_role.clone(),
            script: require_hash32("signing Script", &group.script_hash)?,
            executable: parse_raw_hash32("signing executable", &artifact.artifact_hash)?,
            interface: parse_raw_hash32("signing interface", &artifact.interface_hash)?,
            semantics: parse_raw_hash32("signing semantics", &artifact.typed_semantics_hash)?,
            manifest: parse_raw_hash32("signing manifest", manifest)?,
            raw_head: super::super::witness::raw_head(bundle, group),
        });
    }
    Ok(out)
}

/// An application-authenticated bundle and its checked builder projection.
/// No execution, branch selection or authorization evidence is implied.
#[derive(Debug)]
pub struct SigningSites {
    binding: BuilderBinding,
    sites: Vec<Operation>,
}

impl ProtocolBundleReadyToSignEvidence {
    /// Supply the hash returned by trusted local admission and the matching
    /// generated builder. The two assurance modes have distinct manifests.
    pub fn signing_sites(&self, admitted_bundle_hash: &str, artifact: &str, manifest: &[u8]) -> Result<SigningSites> {
        self.validate_identity()?;
        SigningSites::admit(&self.signing_builders, &self.bundle_hash, admitted_bundle_hash, artifact, manifest)
    }
}

impl ProtocolBundleMaterializationEvidence {
    /// Review an assembled transaction, including frozen external bytes.
    /// This does not grant the signing permissions of a prepared transaction.
    pub fn signing_sites(&self, admitted_bundle_hash: &str, artifact: &str, manifest: &[u8]) -> Result<SigningSites> {
        SigningSites::admit(&self.signing_builders, &self.bundle_hash, admitted_bundle_hash, artifact, manifest)
    }
}

impl SigningSites {
    fn admit(
        builders: &[BuilderBinding],
        bundle_hash: &str,
        admitted_bundle_hash: &str,
        artifact: &str,
        manifest: &[u8],
    ) -> Result<Self> {
        let binding = builders.iter().find(|b| b.artifact == artifact).context("missing direct entry builder")?;
        ensure!(bundle_hash == admitted_bundle_hash && binding.bundle_hash == admitted_bundle_hash, "stale signing bundle");
        ensure!(manifest.len() <= MAX_PROTOCOL_BUNDLE_REPORT_BYTES, "oversize signing builder");
        let mut value: Value = serde_json::from_slice(manifest)?;
        ensure!(
            value["schema"] == BUILDER && canonical_hash(BUILDER, &value)? == hex::encode(binding.manifest),
            "signing builder differs from admitted manifest"
        );
        ensure!(
            value["artifact_hash"] == hex::encode(binding.executable)
                && value["interface_hash"] == hex::encode(binding.interface)
                && value["typed_semantics_hash"] == hex::encode(binding.semantics),
            "signing builder does not match the selected executable, interface and typed semantics"
        );
        let sites: Vec<Operation> = serde_json::from_value(value["signing_transcripts"].take())?;
        ensure!(!sites.is_empty(), "no signing sites in selected entry builder");
        Ok(SigningSites { binding: binding.clone(), sites })
    }

    pub(super) fn lock_site(
        &self,
        evidence: &ProtocolBundleMaterializationEvidence,
        index: usize,
    ) -> Result<(&Operation, [u8; 32], &str)> {
        let binding = &self.binding;
        ensure!(
            binding.role == "lock" && evidence.bundle_hash == binding.bundle_hash && evidence.signing_builders.contains(binding),
            "signing operation belongs to another Lock or materialization"
        );
        let site = self.sites.get(index).context("unknown Lock signing operation")?;
        Ok((site, binding.script, &binding.artifact))
    }

    /// Preserve operation order and repeated reads. Never select a site by
    /// matching a requested digest or by finding a convenient domain.
    pub fn sites(&self) -> &[Operation] {
        &self.sites
    }

    /// Bind every packed operation to the same deployed Type, public
    /// interface and preparation. The caller must still select and check
    /// the executed operation on each concrete transaction.
    pub fn packed_type_sites(
        &self,
        prep: &ProtocolBundleReadyToSignEvidence,
        identity: [u8; 32],
        executable: [u8; 32],
        interface: [u8; 32],
    ) -> Result<Vec<&Site>> {
        prep.validate_identity()?;
        let binding = &self.binding;
        ensure!(
            binding.bundle_hash == prep.bundle_hash
                && prep.signing_builders.contains(binding)
                && binding.role == "type"
                && binding.script == identity
                && binding.executable == executable
                && binding.interface == interface,
            "signing builder belongs to another preparation, Type or interface"
        );
        let mut locations = std::collections::BTreeSet::new();
        self.sites()
            .iter()
            .map(|op| {
                let site = op.packed().context("expected only packed Type operations")?;
                ensure!(locations.insert((&site.entry, site.block, site.operation)), "repeated Type signing operation in builder");
                Ok(site)
            })
            .collect()
    }
}

impl SigningSites {
    /// Observe one authenticated Script group on a concrete candidate.
    /// The caller must supply the measured VM deployment and group, then
    /// check the ordinary verifier result separately from the observed calls.
    pub fn capture_execution(
        &self,
        program: &std::sync::Arc<cellscript_artifact_checker::transcript::execution::Program>,
        group: &crate::ScriptRef,
        loaded: &[u8],
        candidate: &ckb_types::core::TransactionView,
        limit: usize,
    ) -> Result<cellscript_artifact_checker::transcript::execution::Capture> {
        use ckb_types::prelude::*;
        let role = match group.role {
            crate::ScriptRole::Lock => "lock",
            crate::ScriptRole::Type => "type",
        };
        let binding = &self.binding;
        ensure!(
            binding.role == role && group.script.calc_script_hash().as_slice() == binding.script,
            "observed signing Script or role differs from the admitted builder"
        );
        ensure!(
            program.artifact_hash() == hex::encode(binding.executable)
                && program.interface_hash() == hex::encode(binding.interface)
                && program.typed_semantics_hash() == hex::encode(binding.semantics)
                && program.sites() == self.sites(),
            "checked signing program differs from the admitted builder"
        );
        Ok(program.capture(loaded, candidate.data().as_slice(), limit)?)
    }
}

/// Match the declared write to the direct Lock group and its authenticated
/// builder. The application still approves the exact signer and interval.
pub(super) fn check_raw_writer(prep: &ProtocolBundleReadyToSignEvidence, writer: &super::Writer, schema: &str) -> Result<()> {
    use super::coverage::Profile;
    let super::SealField::Raw { artifact, signing_domain, commitment, .. } = &writer.seal.field else {
        anyhow::bail!("missing raw signing scope")
    };
    let super::SigningPlan::Lock { lock_hash, profile } = &writer.transcript else {
        anyhow::bail!("raw seal requires a resolved Lock transcript")
    };
    ensure!(
        matches!(profile, Profile::ResolvedFields { .. } | Profile::ResolvedInputs { .. } | Profile::ResolvedSegment { .. }),
        "raw seal cannot use a WitnessArgs Lock profile"
    );
    ensure!(
        prep.signing_builders.iter().any(|binding| {
            binding.bundle_hash == prep.bundle_hash
                && binding.script == *lock_hash
                && binding.executable == writer.executable
                && binding.interface == writer.interface
                && binding.artifact == *artifact
                && binding.raw_head.as_ref().is_some_and(|head| {
                    head.slot == writer.seal.slot
                        && head.schema == schema
                        && head.domain == *signing_domain
                        && head.commitment == *commitment
                })
        }),
        "raw seal differs from the exclusive Lock claim or deployment"
    );
    Ok(())
}
