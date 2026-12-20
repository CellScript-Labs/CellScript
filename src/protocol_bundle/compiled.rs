//! Source-authenticated admission for ordinary CKB Lock and Type composition.
use super::*;
use crate::package::frozen_interface::{compile_ordinary_module, EntrySelection, FrozenCompiledModule};
use camino::Utf8PathBuf;

type ReplayCompilations = BTreeMap<(Utf8PathBuf, String, EntrySelection), FrozenCompiledModule>;

/// Rebuild each local locked package and compare the artifact and interface
/// with its supplied output. The manifest is relative to a trusted local
/// source directory. The resulting report is ordinary composition evidence.
pub fn check_compiled_protocol_bundle_file(path: &Path) -> Result<ProtocolBundleReport> {
    CompiledProtocolBundleReplay::default().check_file(path)
}

#[derive(Default)]
pub(crate) struct CompiledProtocolBundleReplay {
    compilations: ReplayCompilations,
}

impl CompiledProtocolBundleReplay {
    pub(crate) fn check_file(&mut self, path: &Path) -> Result<ProtocolBundleReport> {
        let bytes = read_bounded_file(path, MAX_MANIFEST_BYTES, "compiled ProtocolBundle manifest")?;
        let input: ProtocolBundleInput = serde_json::from_slice(&bytes).map_err(|error| {
            CompileError::without_span(format!("failed to parse compiled ProtocolBundle '{}': {error}", path.display()))
        })?;
        let base = path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        check_compiled_sources(&input, base, |artifact, base| rebuild_compiled_artifact(artifact, base, &mut self.compilations))
    }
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
    admit: impl FnMut(&ProtocolArtifactInput, &Path) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)>,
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
    compilations: &mut ReplayCompilations,
) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)> {
    let source = input.compiled_source.as_ref().ok_or_else(|| {
        CompileError::without_span(format!("compiled ProtocolBundle artifact '{}' has no local locked source", input.id))
    })?;
    let entry = match (input.script_role, input.entry.kind) {
        (ProtocolScriptRole::Lock, ProtocolEntryKind::Lock) => EntrySelection::Lock(input.entry.name.clone()),
        // A named artifact may explicitly select a shared status entry.
        // Resolve its locked declaration before admitting either concrete role.
        (ProtocolScriptRole::Lock, ProtocolEntryKind::Action) if source.artifact.is_some() => {
            EntrySelection::Action(input.entry.name.clone())
        }
        (ProtocolScriptRole::Type, ProtocolEntryKind::Action) => EntrySelection::Action(input.entry.name.clone()),
        _ => return Err(CompileError::without_span("compiled ProtocolBundle requires a direct Lock or Type artifact")),
    };
    let selection = source.artifact.clone().map(EntrySelection::Artifact).unwrap_or(entry);
    let root = confined_path(base, &source.package, "compiled source package")?;
    let root =
        Utf8PathBuf::from_path_buf(root).map_err(|_| CompileError::without_span("compiled source package path is not UTF-8"))?;
    let key = (root, source.environment.clone(), selection);
    if let Some(module) = compilations.get(&key)
        && module.matches_current_source(&key.0, &key.1)?
    {
        return admit_compiled_artifact(input, base, module);
    }
    let module = compile_ordinary_module(&key.0, &key.1, crate::CompileOptions::default(), key.2.clone())?;
    let admitted = admit_compiled_artifact(input, base, &module)?;
    if compilations.len() == MAX_ARTIFACTS && !compilations.contains_key(&key) {
        compilations.pop_first();
    }
    compilations.insert(key, module);
    Ok(admitted)
}

fn admit_compiled_artifact(
    input: &ProtocolArtifactInput,
    base: &Path,
    module: &FrozenCompiledModule,
) -> Result<(ProtocolArtifactIdentity, Option<CheckerReport>, CompileMetadata)> {
    let Some(source) = &input.compiled_source else {
        return Err(CompileError::without_span("compiled ProtocolBundle requires a source recipe"));
    };
    if input.files.lowering_record.is_some() || input.files.source_map.is_some() {
        return Err(CompileError::without_span("compiled ProtocolBundle cannot carry independent evidence paths"));
    }
    let kind = match (input.script_role, input.entry.kind) {
        (ProtocolScriptRole::Lock, ProtocolEntryKind::Lock) => "lock",
        (ProtocolScriptRole::Lock, ProtocolEntryKind::Action) if source.artifact.is_some() => "action",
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
    if let Some(policy) = &supplied.runtime.policy_artifact {
        if source.artifact.as_deref() != Some(policy.declaration.name.as_str()) {
            return Err(CompileError::without_span("compiled ProtocolBundle recipe must name its selected Type policy artifact"));
        }
    } else if supplied.typed_semantics.foundation.entry_contract.exact_entry != format!("{kind}:{}", input.entry.name) {
        return Err(CompileError::without_span("compiled ProtocolBundle requires the exact selected Lock or action entry"));
    }
    let identity = resolve_artifact_identity(input, base, &supplied, None, Some(module.context_identity().to_string()))?;
    if identity.exact_role_contracts.is_some() {
        return Err(CompileError::without_span("exact selection contracts require independent artifact evidence"));
    }
    Ok((identity, None, supplied))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::{Lockfile, PackageManager, ResolutionOptions};

    #[test]
    fn replay_revalidates_locked_sources_and_each_group_artifact() {
        let directory = tempfile::tempdir().unwrap();
        let base = directory.path().canonicalize().unwrap();
        let package = base.join("fixture");
        std::fs::create_dir_all(package.join("src")).unwrap();
        let genesis = format!("0x{}", "11".repeat(32));
        std::fs::write(
            package.join("Cell.toml"),
            format!("[package]\nname = \"fixture\"\nversion = \"1.0.0\"\nedition = \"2027\"\ncellscript_version = \">=0.40.0-alpha.1\"\n[environments.dev]\nchain_id = \"test-chain\"\ngenesis_hash = \"{genesis}\"\n"),
        )
        .unwrap();
        let source_path = package.join("src/main.cell");
        let source = "module fixture; pub lock authorize() { true }";
        std::fs::write(&source_path, source).unwrap();
        let mut manager = PackageManager::new(&package);
        let manifest = manager.read_manifest().unwrap();
        let resolution = ResolutionOptions { environment: Some("dev".into()), offline: true, ..Default::default() };
        manager.resolve_dependencies_with_options(&resolution).unwrap();
        let mut lock = Lockfile::new();
        lock.package.source_hash = Some(crate::package::registry::compute_source_hash(&package).unwrap());
        lock.merge_resolution(&manager, &manifest, &resolution).unwrap();
        lock.write_to_root(&package).unwrap();

        let root = Utf8PathBuf::from_path_buf(package.clone()).unwrap();
        let selection = EntrySelection::Lock("authorize".into());
        let module = compile_ordinary_module(&root, "dev", Default::default(), selection.clone()).unwrap();
        let digest = hex_encode(&ckb_blake2b256(module.artifact()));
        let metadata = serde_json::to_vec(module.metadata()).unwrap();
        std::fs::write(base.join("lock.meta.json"), &metadata).unwrap();
        for artifact in ["first.elf", "second.elf"] {
            std::fs::write(base.join(artifact), module.artifact()).unwrap();
        }
        let mut input = ProtocolArtifactInput {
            id: "first".into(),
            package_coordinate: module.package_coordinate(),
            lock_node_id: module.lock_node_identity(),
            entry: ProtocolEntryIdentity { kind: ProtocolEntryKind::Lock, name: "authorize".into() },
            script_role: ProtocolScriptRole::Lock,
            files: ProtocolArtifactFiles {
                artifact: "first.elf".into(),
                metadata: "lock.meta.json".into(),
                lowering_record: None,
                source_map: None,
                builder_manifest: None,
            },
            compiled_source: Some(ProtocolCompiledSource { package: "fixture".into(), environment: "dev".into(), artifact: None }),
            deployment: ProtocolDeploymentIdentity {
                network: ProtocolNetworkIdentity { chain_id: "test-chain".into(), genesis_hash: genesis },
                script: ProtocolScriptIdentity { code_hash: format!("0x{digest}"), hash_type: "data2".into(), args: "0x".into() },
                artifact_hash: digest,
                code_cell_dep: ProtocolCellDep {
                    out_point: ProtocolOutPoint { tx_hash: format!("0x{}", "22".repeat(32)), index: 0 },
                    dep_type: ProtocolDepType::Code,
                },
            },
        };
        let mut compilations = ReplayCompilations::new();
        let (first, _, _) = rebuild_compiled_artifact(&input, &base, &mut compilations).unwrap();
        input.id = "second".into();
        input.files.artifact = "second.elf".into();
        input.deployment.script.args = "0x01".into();
        let (second, _, _) = rebuild_compiled_artifact(&input, &base, &mut compilations).unwrap();
        assert_ne!(first.deployment, second.deployment);
        assert_eq!(compilations.len(), 1);
        let key = (root, "dev".into(), selection);
        assert!(compilations[&key].matches_current_source(&key.0, &key.1).unwrap());

        std::fs::write(base.join("second.elf"), b"different bytes").unwrap();
        let error = rebuild_compiled_artifact(&input, &base, &mut compilations).unwrap_err();
        assert!(error.message.contains("does not match the local locked build"));
        std::fs::write(base.join("second.elf"), module.artifact()).unwrap();

        std::fs::write(&source_path, format!("{source}\n")).unwrap();
        assert!(rebuild_compiled_artifact(&input, &base, &mut compilations).is_err());
        std::fs::write(&source_path, source).unwrap();
        let lock_path = package.join("Cell.lock");
        let original_lock = std::fs::read_to_string(&lock_path).unwrap();
        std::fs::write(&lock_path, format!("{original_lock}\n# changed lock bytes\n")).unwrap();
        assert!(!compilations[&key].matches_current_source(&key.0, &key.1).unwrap());
        let error = rebuild_compiled_artifact(&input, &base, &mut compilations).unwrap_err();
        assert!(error.message.contains("differs from its frozen package, lock or network identity"));
    }
}
