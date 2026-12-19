//! Structural checks, source validation, optional optimization and artifact construction.
use super::*;

pub(super) mod diagnostics;
#[cfg(test)]
mod runtime_binding_tests;

pub(super) struct PreparedIr {
    pub optimized_ast: Option<ast::Module>,
    pub ir: ir::IrModule,
}

impl PreparedIr {
    pub(super) fn metadata(
        &self,
        ast: &ast::Module,
        resolver: Option<&ModuleResolver>,
        format: ArtifactFormat,
        profile: TargetProfile,
        options: &CompileOptions,
        trusted: &[package::CkbTrustedExternalVerifierConfig],
    ) -> Result<CompileMetadata> {
        let mut metadata =
            compile_metadata_from_ir(&self.ir, format, profile, options.edition, options.primitive_assurance.as_deref());
        apply_trusted_external_verifiers(&mut metadata, &self.ir, trusted)?;
        // The AST retains public declarations whose helper frames were erased.
        bind_public_interface(&mut metadata, ast, resolver)?;
        Ok(metadata)
    }
}

pub(super) fn prepare_compile_ir(
    ast: &ast::Module,
    options: &CompileOptions,
    resolver: Option<(&ModuleResolver, &str)>,
    entry_scope: Option<&CompileEntryScope>,
    trusted: &[package::CkbTrustedExternalVerifierConfig],
) -> Result<PreparedIr> {
    prepare_compile_ir_with_arena_inlining(ast, options, resolver, entry_scope, trusted, true)
}

fn prepare_compile_ir_with_arena_inlining(
    ast: &ast::Module,
    options: &CompileOptions,
    resolver: Option<(&ModuleResolver, &str)>,
    entry_scope: Option<&CompileEntryScope>,
    trusted: &[package::CkbTrustedExternalVerifierConfig],
    inline_owned_arenas: bool,
) -> Result<PreparedIr> {
    // 3. Type check
    if let Some((resolver, module_name)) = resolver {
        types::check_with_resolver(ast, resolver, module_name)?;
    } else {
        types::check(ast)?;
    }
    flow::check(ast)?;

    // Validate source lowering before optional rewrites can erase declarations.
    // Retired syntax and invalid helper bodies must not become acceptable
    // merely because inlining or dead-code elimination removes their evidence.
    let generate_ir = |module: &ast::Module| match resolver {
        Some((resolver, module_name)) => ir::generate_with_resolver(module, resolver, module_name),
        None => ir::generate(module),
    };
    let source_ir = generate_ir(ast)?;
    zk_witness_policy::validate_calls(&source_ir, trusted)?;

    let optimized_ast = if options.diagnostics.enabled(OptimizationPass::ConstantFolding)
        || options.diagnostics.enabled(OptimizationPass::Inlining)
        || options.diagnostics.enabled(OptimizationPass::DeadCode)
    {
        let mut optimized = ast.clone();
        optimize::optimize_module(&mut optimized, options.diagnostics)?;
        optimize::preserve_effect_contracts(ast, &mut optimized, resolver.map(|(resolver, _)| resolver))?;
        if let Some((resolver, module_name)) = resolver {
            types::check_with_resolver(&optimized, resolver, module_name)?;
        } else {
            types::check(&optimized)?;
        }
        flow::check(&optimized)?;
        Some(optimized)
    } else {
        None
    };
    let lowering_ast = optimized_ast.as_ref().unwrap_or(ast);

    // 4. Generate IR
    let replay_helpers =
        options.diagnostics.enabled(OptimizationPass::Inlining) && options.diagnostics.enabled(OptimizationPass::DeadCode);
    let ir = if replay_helpers {
        ir::generate_optimized(lowering_ast, resolver, &source_ir, entry_scope, options.diagnostics, inline_owned_arenas)?
    } else if optimized_ast.is_some() {
        generate_ir(lowering_ast)?
    } else {
        source_ir
    };
    let mut ir = entry_scope::select_compile_entry(ir, entry_scope)?;
    // Artifact selection resolves physical source/group bindings. Reconstruct
    // those facts before representation-only IR optimization.
    let scoped_facts = effects::populate(&mut ir)?;
    if replay_helpers
        && options.diagnostics.enabled(OptimizationPass::ConstantFolding)
        && let Some(scope @ (CompileEntryScope::Action(_) | CompileEntryScope::Lock(_))) = entry_scope
    {
        let mut specialized = ir.clone();
        // The first projection includes all the original call edges. Rebuild
        // the closure after specialization erases branches and their calls.
        if ir::call_constraints::specialize_direct_branches(&mut specialized)
            && let Ok(projected) = entry_scope::scope_ir_to_entry(&specialized, scope)
            && effects::infer_ir(&projected).is_ok_and(|inferred| scoped_facts.preserved_in_projection(&inferred))
        {
            ir = projected;
        }
    }
    if replay_helpers {
        // Select the entry's concrete nominal layouts before storage erasure
        // can remove their last executable use.
        ir::eliminate_dead_record_storage(&mut ir);
    }
    ir::optimize_runtime_operations(&mut ir, options.diagnostics);
    if options.diagnostics.enabled(OptimizationPass::BranchFusion) {
        ir::fuse_condition_branches(
            &mut ir,
            options.diagnostics.enabled(OptimizationPass::ConstantFolding) && options.diagnostics.enabled(OptimizationPass::DeadCode),
        );
        ir::fuse_constructor_dispatch(&mut ir, &scoped_facts);
    }
    if options.diagnostics.enabled(OptimizationPass::DeadCode) {
        ir::coalesce_wide_results(&mut ir);
        ir::eliminate_dead_literal_writes(&mut ir);
    }
    let optimized_facts = effects::infer_ir(&ir)?;
    for item in &ir.items {
        let name = match item {
            ir::IrItem::Action(value) => &value.name,
            ir::IrItem::Function(value) => &value.name,
            ir::IrItem::Lock(value) => &value.name,
            _ => continue,
        };
        if scoped_facts.get(name) != optimized_facts.get(name) {
            return Err(error::SourceDiagnosticCode::UnresolvedEffect
                .error(format!("IR optimization changed the resolved effect contract of '{name}'"), error::Span::default()));
        }
    }
    executable_surface::validate_ir_module(&ir)?;
    Ok(PreparedIr { optimized_ast, ir })
}

/// Every phase of a module compile walks named types. One budget for all of
/// them keeps a compile from spending it again in each phase.
pub(super) fn compile_ast_with_build(
    ast: &ast::Module,
    options: &CompileOptions,
    resolver: Option<(&ModuleResolver, &str)>,
    build: Option<&BuildConfig>,
    ckb_deploy: Option<&package::CkbDeployConfig>,
    entry_scope: Option<&CompileEntryScope>,
    executable_surface_policy: ExecutableSurfacePolicy,
) -> Result<CompileResult> {
    let budget = crate::type_walk::Scope::start(crate::type_walk::MAX_TYPE_WALK_STEPS);
    let result =
        compile_ast_with_build_within_budget(ast, options, resolver, build, ckb_deploy, entry_scope, executable_surface_policy);
    if budget.refused() {
        return Err(crate::type_walk::refusal());
    }
    result
}

fn compile_ast_with_build_within_budget(
    ast: &ast::Module,
    options: &CompileOptions,
    resolver: Option<(&ModuleResolver, &str)>,
    build: Option<&BuildConfig>,
    ckb_deploy: Option<&package::CkbDeployConfig>,
    entry_scope: Option<&CompileEntryScope>,
    executable_surface_policy: ExecutableSurfacePolicy,
) -> Result<CompileResult> {
    validate_compile_options(options)?;
    let target_profile = TargetProfile::from_options(options, build)?;
    target_profile.ensure_compile_supported()?;
    let artifact_format = ArtifactFormat::from_target(resolve_target(options, build))?;
    let trusted = ckb_deploy.map_or(&[][..], |ckb| ckb.trusted_external_verifiers.as_slice());
    let codegen_options = codegen::CodegenOptions { diagnostics: options.diagnostics, debug: options.debug, target_profile };
    let mut inline_owned_arenas =
        options.diagnostics.enabled(OptimizationPass::Inlining) && options.diagnostics.enabled(OptimizationPass::DeadCode);
    let (prepared, mut metadata, generated) = loop {
        let prepared = prepare_compile_ir_with_arena_inlining(ast, options, resolver, entry_scope, trusted, inline_owned_arenas)?;
        let ir = &prepared.ir;
        let mut metadata =
            prepared.metadata(ast, resolver.map(|(resolver, _)| resolver), artifact_format, target_profile, options, trusted)?;
        if let Some(ckb) = ckb_deploy {
            zk_package::validate(ir, ckb)?;
        }
        bind_typed_semantics(&mut metadata, ir, ast, resolver.map(|(resolver, _)| resolver), options.source_contracts)?;
        let target_policy_violations = target_profile_artifact_policy_violations(&metadata, target_profile);
        if !target_policy_violations.is_empty() {
            return Err(CompileError::without_span(format!(
                "target profile policy failed for '{}':\n  - {}",
                target_profile.name(),
                target_policy_violations.join("\n  - ")
            )));
        }
        validate_executable_surface(&metadata, executable_surface_policy)?;

        let generated = match options.artifact_assurance {
            ArtifactAssurance::Compiled => codegen::generate(ir, &codegen_options, artifact_format)
                .map(|bytes| codegen::GeneratedArtifact { bytes, machine_layout: None }),
            ArtifactAssurance::Independent => codegen::generate_with_evidence(ir, &codegen_options, artifact_format),
        };
        match generated {
            Ok(generated) => break (prepared, metadata, generated),
            Err(error)
                if inline_owned_arenas
                    && std::error::Error::source(&error).is_some_and(|cause| cause.is::<codegen::ArenaFrameLimit>()) =>
            {
                // Try the separate invocation frames while retaining the
                // other optimizations and rebuilding their bound metadata.
                inline_owned_arenas = false;
            }
            Err(error) => {
                return Err(if error.code.is_some() { error } else { error.with_code(crate::error::DiagnosticCode::E2000) });
            }
        }
    };
    let lowering_ast = prepared.optimized_ast.as_ref().unwrap_or(ast);
    let ir = &prepared.ir;
    let mut artifact_bytes = generated.bytes;
    if artifact_bytes.is_empty() {
        return Err(CompileError::new("backend produced an empty artifact", error::Span::default())
            .with_code(crate::error::DiagnosticCode::E2001));
    }

    // 5b. Debug info generation (embed DWARF section when debug option enabled and artifact is ELF).
    // Gated out of the wasm build: the debug module pulls native tooling
    // and DWARF embedding is not needed in the browser playground.
    #[cfg(not(feature = "wasm"))]
    if options.debug && artifact_format == ArtifactFormat::RiscvElf {
        let mut debug_gen =
            debug::DebugInfoGenerator::new(lowering_ast.name.clone(), std::path::PathBuf::from(lowering_ast.name.clone()));
        for item in &lowering_ast.items {
            if let ast::Item::Action(action) = item {
                for stmt in &action.body {
                    debug_gen.add_line_info(0, stmt_span(stmt));
                }
            }
        }
        let dwarf = debug_gen.generate_dwarf();
        let mut debug_sections = Vec::new();
        let mut elf_with_debug = artifact_bytes.clone();
        dwarf.write_to_elf(&mut elf_with_debug, &mut debug_sections);
        if !elf_with_debug.is_empty() {
            artifact_bytes = elf_with_debug;
        }
        metadata.debug_info_sections = debug_sections.iter().map(|s| s.name.clone()).collect();
    }

    if metadata.runtime.vm_abi.embedded_in_artifact {
        artifact_bytes = append_vm_abi_trailer(artifact_bytes, metadata.runtime.vm_abi.version);
    }
    let artifact_hash = ckb_blake2b256(&artifact_bytes);
    bind_artifact_metadata(&mut metadata, &artifact_bytes, &artifact_hash);
    bind_constraints_metadata(&mut metadata, &artifact_bytes, artifact_format, target_profile, ir, &codegen_options)?;
    metadata.runtime.builder_assumptions = crate::assumptions::builder_assumptions_from_metadata(&metadata);
    metadata.runtime.proof_plan_soundness = crate::proof_plan::soundness::check_metadata(&metadata, options.is_assurance_strict_016());
    if options.is_assurance_strict_016() {
        crate::proof_plan::soundness::validate_metadata(&metadata, true)?;
    }
    if options.is_ckb_source_strict_018() {
        validate_primitive_strict_018_metadata(&metadata)?;
    }

    let verified_artifact_draft =
        generated.machine_layout.map(|layout| verified_artifact::VerifiedArtifactDraft::new(layout, lowering_ast, ir));
    if artifact_format == ArtifactFormat::RiscvElf && options.artifact_assurance == ArtifactAssurance::Compiled {
        metadata.verified_artifact = VerifiedArtifactMetadata::not_requested();
    }
    Ok(CompileResult {
        artifact_bytes,
        artifact_format,
        artifact_hash,
        metadata,
        ast: ast.clone(),
        #[cfg(not(feature = "wasm"))]
        schema_review: Some(crate::schema_acknowledgement::SchemaReviewCompilation::build(
            ir,
            ast,
            resolver.map(|(resolver, _)| resolver),
        )?),
        verified_lowering_record: None,
        source_artifact_map: None,
        verified_artifact_draft,
        cache_hit: false,
    })
}

/// Compile a package from the source closure already admitted by an owning
/// locked graph. Upgrade review uses this for dependency-owned actions without
/// consulting the dependency's independent lockfile or selecting new versions.
#[cfg(all(feature = "cli", not(feature = "wasm")))]
pub(crate) fn compile_loaded_package_modules(
    root: &std::path::Path,
    entry_path: &Utf8Path,
    modules: Vec<LoadedModule>,
    mut options: CompileOptions,
) -> Result<CompileResult> {
    let root = Utf8Path::from_path(root).ok_or_else(|| CompileError::without_span("package root is not valid UTF-8"))?;
    let root = canonical_utf8_path(root)?;
    let manifest = load_manifest(&root)?;
    options.edition = manifest.package.edition;
    let entry_path = canonical_utf8_path(entry_path)?;
    let source_units = modules
        .iter()
        .map(|module| {
            let role = if module.path == entry_path {
                "entry"
            } else if module.path.starts_with(&root) {
                "package"
            } else {
                "dependency"
            };
            source_unit_from_bytes(module.path.to_string(), role.to_string(), module.source.as_bytes())
        })
        .collect();
    let project = prepare_loaded_project_for_entry_diagnostics(&entry_path, modules, manifest.deploy.ckb.as_ref(), |module| {
        loaded_module_package_id(&module.path)
    })
    .map_err(diagnostics_to_compile_error)?;
    let diagnostics = project_frontend_diagnostics(&project, true);
    if diagnostics.iter().any(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error) {
        return Err(diagnostics_to_compile_error(diagnostics));
    }
    let ast = &project.entry().ast;
    let empty_ckb = package::CkbDeployConfig::default();
    let scope = artifact::resolve_single_entry_scope(&manifest.artifacts, None)?;
    let mut result = compile_ast_with_build(
        ast,
        &options,
        Some((&project.resolver, &ast.name)),
        Some(&manifest.build),
        Some(manifest.deploy.ckb.as_ref().unwrap_or(&empty_ckb)),
        scope.as_ref(),
        ExecutableSurfacePolicy::AllowFailClosed,
    )?;
    bind_compile_result_source_metadata(&mut result, source_units)?;
    apply_manifest_deploy_metadata(&mut result.metadata, &manifest)?;
    result.validate()?;
    Ok(result)
}
