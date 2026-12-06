//! Source-authenticated admission for ordinary CKB Lock and Type composition.
use super::*;
use crate::package::frozen_interface::{compile_ordinary_module, EntrySelection, FrozenCompiledModule};
use camino::Utf8Path;

/// Rebuild each local locked package and compare the artifact and interface
/// with its supplied output. The manifest is relative to a trusted local
/// source directory. The resulting report is ordinary composition evidence.
pub fn check_compiled_protocol_bundle_file(path: &Path) -> Result<ProtocolBundleReport> {
    let bytes = read_bounded_file(path, MAX_MANIFEST_BYTES, "compiled ProtocolBundle manifest")?;
    let input: ProtocolBundleInput = serde_json::from_slice(&bytes).map_err(|error| {
        CompileError::without_span(format!("failed to parse compiled ProtocolBundle '{}': {error}", path.display()))
    })?;
    let base = path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    check_compiled_sources(&input, base, rebuild_compiled_artifact)
}

/// Compose using immutable local source compilations retained by the caller.
/// The artifact and metadata files must still match each admitted compilation.
pub fn check_compiled_protocol_bundle(
    input: &ProtocolBundleInput,
    base: &Path,
    modules: &BTreeMap<String, &FrozenCompiledModule>,
) -> Result<ProtocolBundleReport> {
    if modules.len() != input.artifacts.len() {
        return Err(CompileError::without_span("compiled modules must cover the authored artifacts exactly"));
    }
    check_compiled_sources(input, base, |artifact, base| {
        let module = modules
            .get(&artifact.id)
            .ok_or_else(|| CompileError::without_span(format!("no locally compiled module for '{}'", artifact.id)))?;
        admit_compiled_artifact(artifact, base, module)
    })
}

fn check_compiled_sources(
    input: &ProtocolBundleInput,
    base: &Path,
    admit: impl Fn(&ProtocolArtifactInput, &Path) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)>,
) -> Result<ProtocolBundleReport> {
    if !input.closed_roles.is_empty() || !input.deployment_lines.is_empty() {
        return Err(CompileError::without_span("closed roles and deployment-line admission require independent artifact evidence"));
    }
    assemble_protocol_report(input, base, true, admit, |artifacts, metadata| {
        if !open_handle_parameters(artifacts, metadata).is_empty() {
            return Err(CompileError::without_span("open handle admission requires independent artifact evidence"));
        }
        Ok(Vec::new())
    })
}

fn rebuild_compiled_artifact(
    input: &ProtocolArtifactInput,
    base: &Path,
) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)> {
    let source = input.compiled_source.as_ref().ok_or_else(|| {
        CompileError::without_span(format!("compiled ProtocolBundle artifact '{}' has no local locked source", input.id))
    })?;
    let entry = match (input.script_role, input.entry.kind) {
        (ProtocolScriptRole::Lock, ProtocolEntryKind::Lock) => EntrySelection::Lock(input.entry.name.clone()),
        (ProtocolScriptRole::Type, ProtocolEntryKind::Action) => EntrySelection::Action(input.entry.name.clone()),
        _ => return Err(CompileError::without_span("compiled ProtocolBundle requires a direct Lock or Type artifact")),
    };
    let selection = source.artifact.clone().map(EntrySelection::Artifact).unwrap_or(entry);
    let root = confined_path(base, &source.package, "compiled source package")?;
    let root = Utf8Path::from_path(&root).ok_or_else(|| CompileError::without_span("compiled source package path is not UTF-8"))?;
    let module = compile_ordinary_module(root, &source.environment, crate::CompileOptions::default(), selection)?;
    admit_compiled_artifact(input, base, &module)
}

fn admit_compiled_artifact(
    input: &ProtocolArtifactInput,
    base: &Path,
    module: &FrozenCompiledModule,
) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)> {
    if input.compiled_source.is_none() || input.files.lowering_record.is_some() || input.files.source_map.is_some() {
        return Err(CompileError::without_span(
            "compiled ProtocolBundle requires a source recipe and cannot carry independent evidence paths",
        ));
    }
    let kind = match (input.script_role, input.entry.kind) {
        (ProtocolScriptRole::Lock, ProtocolEntryKind::Lock) => "lock",
        (ProtocolScriptRole::Type, ProtocolEntryKind::Action) => "action",
        _ => return Err(CompileError::without_span("compiled ProtocolBundle requires a direct Lock or Type artifact")),
    };
    let (chain_id, genesis_hash) = module.deployment_network();
    if input.package_coordinate != module.package_coordinate()
        || input.lock_node_id != module.lock_node_identity()
        || input.deployment.network.chain_id != chain_id
        || input.deployment.network.genesis_hash != genesis_hash
    {
        return Err(CompileError::without_span(format!(
            "compiled ProtocolBundle artifact '{}' differs from its frozen package, lock or network identity",
            input.id
        )));
    }
    let artifact_path = confined_path(base, &input.files.artifact, "compiled artifact")?;
    let metadata_path = confined_path(base, &input.files.metadata, "compiled metadata")?;
    let artifact = read_bounded_file(&artifact_path, MAX_ARTIFACT_BYTES, "compiled artifact")?;
    let metadata = read_bounded_file(&metadata_path, MAX_METADATA_BYTES, "compiled metadata")?;
    let supplied: CompileMetadata = serde_json::from_slice(&metadata)?;
    if artifact != module.artifact() || serde_json::to_vec(&supplied)? != serde_json::to_vec(module.metadata())? {
        return Err(CompileError::without_span(format!(
            "compiled ProtocolBundle artifact '{}' does not match the local locked build",
            input.id
        )));
    }
    if supplied.target_profile.name != "ckb" || input.deployment.script.hash_type == "type" {
        return Err(CompileError::without_span("compiled ProtocolBundle requires data-hash deployment of a ckb artifact"));
    }
    if supplied.typed_semantics.foundation.entry_contract.exact_entry != format!("{kind}:{}", input.entry.name) {
        return Err(CompileError::without_span("compiled ProtocolBundle requires the exact selected Lock or action entry"));
    }
    let identity = resolve_artifact_identity(input, base, &supplied, None, Some(module.context_identity().to_string()))?;
    if identity.exact_role_contracts.is_some() {
        return Err(CompileError::without_span("exact selection contracts require independent artifact evidence"));
    }
    Ok((identity, None, supplied))
}
