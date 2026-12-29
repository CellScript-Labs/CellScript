#[test]
fn numbered_edge_table_checks_the_same_graph_and_exact_wire_identity() {
    use cellscript_artifact_checker::{canonical_bytes, check_bundle, parse_lowering_record};

    let mut fixture = Fixture::new();
    let original = fixture.record.edges.to_vec();
    let legacy = canonical_bytes(&fixture.record).unwrap();
    fixture.record.edges.use_numbered_encoding();
    let compact = canonical_bytes(&fixture.record).unwrap();
    assert!(compact.len() < legacy.len());
    let budgets = CheckerBudgets::default();
    assert_eq!(parse_lowering_record(&compact, &budgets).unwrap().edges.as_slice(), original);

    let check = |fixture: &Fixture, bytes: &[u8]| {
        check_bundle(
            &fixture.artifact,
            &serde_json::to_vec(&fixture.metadata).unwrap(),
            bytes,
            &canonical_bytes(&fixture.source_map).unwrap(),
            &budgets,
        )
    };
    assert_eq!(check(&fixture, &compact).unwrap_err().code, CheckerRejectionCode::V2410MetadataBindingMismatch);
    fixture.rebind_sidecars();
    check(&fixture, &compact).unwrap();

    let mut malformed: Value = serde_json::from_slice(&compact).unwrap();
    malformed["edges"]["by_block_number_v1"][0][2] = serde_json::json!(5);
    let malformed = serde_json::to_vec(&malformed).unwrap();
    assert_eq!(parse_lowering_record(&malformed, &budgets).unwrap_err().code, CheckerRejectionCode::V2401MalformedJson);

    let mut trusted_budget = budgets.clone();
    trusted_budget.edges = u32::try_from(original.len() - 1).unwrap();
    fixture.record.limits.edges = trusted_budget.edges;
    fixture.rebind_sidecars();
    let error = check_bundle(
        &fixture.artifact,
        &serde_json::to_vec(&fixture.metadata).unwrap(),
        &canonical_bytes(&fixture.record).unwrap(),
        &canonical_bytes(&fixture.source_map).unwrap(),
        &trusted_budget,
    )
    .unwrap_err();
    assert_eq!(error.code, CheckerRejectionCode::V2400BudgetExceeded);
}

#[test]
fn sparse_block_table_checks_the_same_blocks_and_exact_wire_identity() {
    use cellscript_artifact_checker::{canonical_bytes, check_bundle, parse_lowering_record};

    let mut fixture = Fixture::new();
    let original = fixture.record.blocks.to_vec();
    let legacy = canonical_bytes(&fixture.record).unwrap();
    let budgets = CheckerBudgets::default();
    assert_eq!(parse_lowering_record(&legacy, &budgets).unwrap().blocks.as_slice(), original);

    fixture.record.blocks.use_sparse_encoding();
    let compact = canonical_bytes(&fixture.record).unwrap();
    assert!(compact.len() < legacy.len());
    assert_eq!(parse_lowering_record(&compact, &budgets).unwrap().blocks.as_slice(), original);
    let check = |fixture: &Fixture, bytes: &[u8]| {
        check_bundle(
            &fixture.artifact,
            &serde_json::to_vec(&fixture.metadata).unwrap(),
            bytes,
            &canonical_bytes(&fixture.source_map).unwrap(),
            &budgets,
        )
    };
    assert_eq!(check(&fixture, &compact).unwrap_err().code, CheckerRejectionCode::V2410MetadataBindingMismatch);
    fixture.rebind_sidecars();
    check(&fixture, &compact).unwrap();

    let mut noncanonical: Value = serde_json::from_slice(&compact).unwrap();
    noncanonical["blocks"]["omit_empty_inventories_v1"][0]["stack_slots"] = serde_json::json!([]);
    assert_eq!(
        parse_lowering_record(&serde_json::to_vec(&noncanonical).unwrap(), &budgets).unwrap_err().code,
        CheckerRejectionCode::V2402NonCanonicalJson
    );

    let mut nonempty = fixture.record.clone();
    nonempty.blocks[0].proof_ids.push("required-proof".to_string());
    let restored = parse_lowering_record(&canonical_bytes(&nonempty).unwrap(), &budgets).unwrap();
    assert_eq!(restored.blocks.as_slice(), nonempty.blocks.as_slice());

    fixture.record.blocks[0].byte_digest = "00".repeat(32);
    fixture.rebind_sidecars();
    let error = check(&fixture, &canonical_bytes(&fixture.record).unwrap()).unwrap_err();
    assert_eq!(error.code, CheckerRejectionCode::V2415BlockDigestMismatch);
}

#[test]
fn sparse_optional_block_table_preserves_checked_blocks_and_exact_wire_identity() {
    use cellscript_artifact_checker::{canonical_bytes, check_bundle, parse_lowering_record};

    let mut fixture = Fixture::new();
    let original = fixture.record.blocks.to_vec();
    let without_binding = original.iter().position(|block| block.lowering_block_id.is_none()).unwrap();
    fixture.record.blocks.use_sparse_encoding();
    let sparse = canonical_bytes(&fixture.record).unwrap();
    fixture.record.blocks.use_sparse_optional_encoding();
    let compact = canonical_bytes(&fixture.record).unwrap();
    assert!(compact.len() < sparse.len());
    let budgets = CheckerBudgets::default();
    assert_eq!(parse_lowering_record(&compact, &budgets).unwrap().blocks.as_slice(), original);

    let check = |fixture: &Fixture, bytes: &[u8]| {
        check_bundle(
            &fixture.artifact,
            &serde_json::to_vec(&fixture.metadata).unwrap(),
            bytes,
            &canonical_bytes(&fixture.source_map).unwrap(),
            &budgets,
        )
    };
    assert_eq!(check(&fixture, &compact).unwrap_err().code, CheckerRejectionCode::V2410MetadataBindingMismatch);
    fixture.rebind_sidecars();
    check(&fixture, &compact).unwrap();

    let mut expanded: Value = serde_json::from_slice(&compact).unwrap();
    let block = &mut expanded["blocks"]["omit_empty_fields_v2"][without_binding];
    assert!(block.get("lowering_block_id").is_none());
    block["lowering_block_id"] = Value::Null;
    assert_eq!(
        parse_lowering_record(&serde_json::to_vec(&expanded).unwrap(), &budgets).unwrap_err().code,
        CheckerRejectionCode::V2402NonCanonicalJson,
    );

    let mut malformed: Value = serde_json::from_slice(&compact).unwrap();
    malformed["blocks"]["omit_empty_fields_v2"][without_binding].as_object_mut().unwrap().remove("reachable");
    assert_eq!(
        parse_lowering_record(&serde_json::to_vec(&malformed).unwrap(), &budgets).unwrap_err().code,
        CheckerRejectionCode::V2401MalformedJson,
    );

    fixture.record.blocks[0].byte_digest = "00".repeat(32);
    fixture.rebind_sidecars();
    assert_eq!(
        check(&fixture, &canonical_bytes(&fixture.record).unwrap()).unwrap_err().code,
        CheckerRejectionCode::V2415BlockDigestMismatch,
    );
}

#[test]
fn compact_block_table_preserves_checked_fields_and_canonical_wire_bytes() {
    use cellscript_artifact_checker::{canonical_bytes, check_bundle, parse_lowering_record};

    let mut fixture = Fixture::new();
    let original = fixture.record.blocks.to_vec();
    fixture.record.blocks.use_sparse_optional_encoding();
    let sparse = canonical_bytes(&fixture.record).unwrap();
    fixture.record.blocks.use_compact_encoding();
    let compact = canonical_bytes(&fixture.record).unwrap();
    let budgets = CheckerBudgets::default();
    assert!(compact.len() < sparse.len());
    assert_eq!(parse_lowering_record(&compact, &budgets).unwrap().blocks.as_slice(), original);

    let check = |fixture: &Fixture, bytes: &[u8]| {
        check_bundle(
            &fixture.artifact,
            &serde_json::to_vec(&fixture.metadata).unwrap(),
            bytes,
            &canonical_bytes(&fixture.source_map).unwrap(),
            &budgets,
        )
    };
    assert_eq!(check(&fixture, &compact).unwrap_err().code, CheckerRejectionCode::V2410MetadataBindingMismatch);
    fixture.rebind_sidecars();
    check(&fixture, &compact).unwrap();
    let mut smaller_budget = budgets.clone();
    smaller_budget.record_bytes = compact.len() as u64 - 1;
    assert_eq!(parse_lowering_record(&compact, &smaller_budget).unwrap_err().code, CheckerRejectionCode::V2400BudgetExceeded);

    let encoding: Value = serde_json::from_slice(&compact).unwrap();
    for (key, value) in [
        ("d", serde_json::json!("abc")),
        ("t", serde_json::json!("a".repeat(42) + "=")),
        ("x", serde_json::json!([65536, 65540, 65544])),
        ("unknown", serde_json::json!(0)),
    ] {
        let mut malformed = encoding.clone();
        malformed["blocks"]["compact_blocks_v1"][0][key] = value;
        assert_eq!(
            parse_lowering_record(&serde_json::to_vec(&malformed).unwrap(), &budgets).unwrap_err().code,
            CheckerRejectionCode::V2401MalformedJson,
        );
    }

    let mut changed = encoding;
    let block = changed["blocks"]["compact_blocks_v1"][0].as_object_mut().unwrap();
    assert!(block.get("p").is_none());
    block.insert("p".into(), serde_json::json!([]));
    assert_eq!(
        parse_lowering_record(&serde_json::to_vec(&changed).unwrap(), &budgets).unwrap_err().code,
        CheckerRejectionCode::V2402NonCanonicalJson,
    );

    fixture.record.blocks[0].byte_digest = "00".repeat(32);
    fixture.rebind_sidecars();
    assert_eq!(
        check(&fixture, &canonical_bytes(&fixture.record).unwrap()).unwrap_err().code,
        CheckerRejectionCode::V2415BlockDigestMismatch,
    );
}

#[test]
fn exact_handle_contract_cannot_be_reclassified_after_hash_rebinding() {
    let fixture = Fixture::from_result(
        compile(
            EXACT_HANDLE_SOURCE,
            CompileOptions {
                edition: CURRENT_EDITION,
                diagnostics: cellscript::CompilerDiagnostics::without_optimizations(),
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );

    let mut changed = fixture.clone();
    exact_handle_operation(&mut changed).call.as_mut().unwrap().target = "__foreign_exact_handle".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);

    let mut changed = fixture.clone();
    exact_handle_operation(&mut changed).call.as_mut().unwrap().contract = "typed-local".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);

    let mut changed = fixture.clone();
    let operation = exact_handle_operation(&mut changed);
    operation.operands[2].ty = "address".to_string();
    operation.operands[2].constant = Some(TypedSemanticConstant::Address("00".repeat(32)));
    operation.call.as_mut().unwrap().params[2] = "address".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);

    let mut changed = fixture;
    let operation = exact_handle_operation(&mut changed);
    let Some(TypedSemanticConstant::Hash(hash)) = operation.operands[2].constant.as_mut() else {
        panic!("expected exact-handle hash constant")
    };
    hash.replace_range(0..2, "ff");
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
}

#[test]
fn deployment_line_handle_contract_cannot_be_reclassified_after_hash_rebinding() {
    let fixture = Fixture::from_result(
        compile(
            DEPLOYMENT_LINE_HANDLE_SOURCE,
            CompileOptions {
                edition: CURRENT_EDITION,
                diagnostics: cellscript::CompilerDiagnostics::without_optimizations(),
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    assert!(check_bundle_values(
        &fixture.artifact,
        &fixture.metadata,
        &fixture.record,
        &fixture.source_map,
        &CheckerBudgets::default(),
    )
    .is_ok());

    let mut changed = fixture.clone();
    deployment_line_handle_operation(&mut changed).call.as_mut().unwrap().target = "__foreign_deployment_line".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);

    let mut changed = fixture.clone();
    deployment_line_handle_operation(&mut changed).call.as_mut().unwrap().contract = "typed-local".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);

    let mut changed = fixture.clone();
    let operation = deployment_line_handle_operation(&mut changed);
    operation.operands[2].ty = "ExactScriptHandle".to_string();
    operation.call.as_mut().unwrap().params[2] = "ExactScriptHandle".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);

    let mut changed = fixture;
    let operation = deployment_line_handle_operation(&mut changed);
    operation.operands[3].ty = "address".to_string();
    operation.operands[3].constant = Some(TypedSemanticConstant::Address("00".repeat(32)));
    operation.call.as_mut().unwrap().params[3] = "address".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);
}

#[test]
fn checker_accepts_an_explicit_versioned_dispatch_contract() {
    let mut fixture = Fixture::new();
    let foundation = &mut fixture.record.typed_semantics.foundation;
    let selector_node_id = foundation
        .provenance
        .nodes
        .iter()
        .find(|node| !matches!(node.provenance, cellscript_artifact_checker::ValueProvenance::Derived { .. }))
        .expect("fixture must have a provenance root")
        .id
        .clone();
    let exact_entry = foundation.entry_contract.exact_entry.clone();
    let previous_contract_node = foundation.entry_contract.semantic_node_id.clone();
    foundation.entry_contract.dispatch = cellscript_artifact_checker::EntryDispatchContract::ExplicitVersionedDispatch {
        selector_node_id,
        selector_type: "u32-le".to_string(),
        variants: vec![cellscript_artifact_checker::EntryDispatchVariant { tag: "0".to_string(), entry_id: exact_entry.clone() }],
        unknown_selector: "reject".to_string(),
    };
    foundation.entry_contract.semantic_node_id = canonical_hash(
        "cellscript-semantic-node-entry-contract-v1",
        &(
            foundation.entry_contract.script_role.as_str(),
            foundation.entry_contract.trigger.as_str(),
            exact_entry.as_str(),
            "explicit-versioned-dispatch",
            foundation.entry_contract.entry_payload_abi.as_str(),
            foundation.entry_contract.witness_placement_abi.as_str(),
            foundation.entry_contract.witness_placement_field.as_str(),
            foundation.entry_contract.witness_placement_source.as_str(),
        ),
    )
    .unwrap();
    let roots = foundation
        .provenance
        .nodes
        .iter()
        .filter(|node| !matches!(node.provenance, cellscript_artifact_checker::ValueProvenance::Derived { .. }))
        .map(|node| node.id.as_str())
        .collect::<Vec<_>>();
    foundation.identities.entry_contract_id = canonical_hash(
        "cellscript-entry-contract-id-v1",
        &(
            foundation.identities.core_semantic_id.as_str(),
            &foundation.entry_contract,
            roots,
            foundation.entry_contract.entry_payload_abi.as_str(),
            foundation.entry_contract.witness_placement_abi.as_str(),
        ),
    )
    .unwrap();
    foundation.identities.artifact_contract_id = canonical_hash(
        "cellscript-artifact-contract-id-v1",
        &(foundation.identities.entry_contract_id.as_str(), &foundation.artifact_contract),
    )
    .unwrap();
    let replacement_contract_node = foundation.entry_contract.semantic_node_id.clone();
    for mapping in &mut fixture.source_map.semantic_mappings {
        if mapping.semantic_node_id == previous_contract_node {
            mapping.semantic_node_id.clone_from(&replacement_contract_node);
        }
    }
    fixture.source_map.canonicalize();
    fixture.metadata["verified_artifact"]["entry_contract_id"] = Value::String(foundation.identities.entry_contract_id.clone());
    fixture.metadata["verified_artifact"]["artifact_contract_id"] = Value::String(foundation.identities.artifact_contract_id.clone());
    fixture.rebind_layered_identities();

    assert!(fixture.check().is_ok());
}

#[test]
fn stable_rejection_codes_cover_json_budget_graph_abi_proof_and_binding_mutations() {
    let valid = Fixture::new();
    let budgets = CheckerBudgets::default();
    let metadata_bytes = serde_json::to_vec(&valid.metadata).unwrap();
    let record_bytes = canonical_bytes(&valid.record).unwrap();
    let source_map_bytes = canonical_bytes(&valid.source_map).unwrap();

    let mut tiny = budgets.clone();
    tiny.artifact_bytes = 1;
    assert_eq!(
        check_bundle(&valid.artifact, &metadata_bytes, &record_bytes, &source_map_bytes, &tiny).unwrap_err().code,
        CheckerRejectionCode::V2400BudgetExceeded,
    );
    assert_eq!(
        check_bundle(&valid.artifact, &metadata_bytes, b"{", &source_map_bytes, &budgets).unwrap_err().code,
        CheckerRejectionCode::V2401MalformedJson,
    );
    assert_eq!(
        check_bundle(
            &valid.artifact,
            &metadata_bytes,
            &serde_json::to_vec_pretty(&valid.record).unwrap(),
            &source_map_bytes,
            &budgets,
        )
        .unwrap_err()
        .code,
        CheckerRejectionCode::V2402NonCanonicalJson,
    );

    let mut changed = valid.clone();
    changed.record.schema = "future-schema".to_string();
    assert_code(&changed, CheckerRejectionCode::V2403UnsupportedSchema);

    let mut changed = valid.clone();
    changed.record.entries[0].id = "zz-noncanonical".to_string();
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2404CanonicalOrder);

    let mut changed = valid.clone();
    changed.record.entries[0].entry_block = "missing:block".to_string();
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2405ReferentialIntegrity);

    let mut changed = valid.clone();
    let index = changed
        .record
        .blocks
        .iter()
        .position(|block| changed.record.edges.iter().any(|edge| edge.from == block.id && edge.kind != EdgeKind::Call))
        .expect("fixture must contain a non-return CFG edge");
    changed.record.blocks[index].terminator = cellscript_artifact_checker::MachineTerminator::Return;
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2406CfgInvalid);

    let mut changed = valid.clone();
    changed.record.runtime_error_exits.push(cellscript_artifact_checker::RuntimeErrorExit {
        block_id: changed.record.blocks[0].id.clone(),
        address: changed.record.blocks[0].range.end,
        code: 5,
        name: "assertion-failed".to_string(),
    });
    changed.record.canonicalize();
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2406CfgInvalid);

    let mut changed = valid.clone();
    changed.record.blocks[0].reachable = !changed.record.blocks[0].reachable;
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2406CfgInvalid);

    let mut changed = valid.clone();
    let param = changed.record.entries.iter_mut().find_map(|entry| entry.params.first_mut()).unwrap();
    param.alignment_bytes = 3;
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2407AbiOrStackInvalid);

    let mut changed = valid.clone();
    let framed_entry =
        changed.record.entries.iter().position(|entry| entry.frame_size_bytes > 0).expect("fixture must contain a stack-framed entry");
    let owner = changed.record.entries[framed_entry].id.clone();
    changed.record.entries[framed_entry].frame_size_bytes = 0;
    changed.record.entries[framed_entry].outgoing_argument_bytes = 0;
    for block in changed.record.blocks.iter_mut().filter(|block| block.owner_entry == owner) {
        block.frame_size_bytes = 0;
        block.outgoing_argument_bytes = 0;
        block.stack_slots.clear();
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2407AbiOrStackInvalid);

    let mut changed = valid.clone();
    changed.record.entries[0].proof_ids.push("zz-missing-proof".to_string());
    changed.record.entries[0].proof_ids.sort();
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2408ProofCoverageInvalid);

    let mut changed = valid.clone();
    changed.artifact[0] ^= 1;
    assert_code(&changed, CheckerRejectionCode::V2409ArtifactIdentityMismatch);

    let mut changed = valid.clone();
    changed.metadata["module"] = Value::String("tampered".to_string());
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    changed.record.typed_semantics.entries[0].effects = cellscript_artifact_checker::effect_facts::EffectFacts::process(
        cellscript_artifact_checker::effect_facts::ProcessOperation::Wait,
    );
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);

    let mut changed = valid.clone();
    let typed_param = changed
        .record
        .typed_semantics
        .entries
        .iter_mut()
        .find_map(|entry| entry.params.first_mut())
        .expect("fixture must contain a typed parameter");
    typed_param.ty = "u128".to_string();
    let binding_id = typed_param.binding_id;
    let typed_local = changed
        .record
        .typed_semantics
        .entries
        .iter_mut()
        .flat_map(|entry| entry.locals.iter_mut())
        .find(|local| local.id == binding_id)
        .expect("typed parameter must bind a local");
    typed_local.ty = "u128".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);

    let mut changed = valid.clone();
    if let Some(interval) = changed.source_map.intervals.first_mut() {
        interval.source_path = "../escape.cell".to_string();
    } else {
        changed.source_map.schema = "bad-map".to_string();
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2416SourceMapInvalid);

    let mut changed = valid.clone();
    if let Some(site) = changed.record.syscall_sites.first_mut() {
        site.contract.clear();
    } else {
        changed.record.syscall_sites.push(cellscript_artifact_checker::SyscallSite {
            block_id: changed.record.blocks[0].id.clone(),
            address: changed.record.blocks[0].range.start,
            syscall_number: None,
            contract: "declared-but-not-present".to_string(),
            source_domain: "test".to_string(),
            index_domain: "test".to_string(),
            return_code_checked: true,
            buffer_limit_bytes: 1,
        });
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2417SyscallContractInvalid);

    let mut changed = valid.clone();
    let distinct = changed
        .record
        .entries
        .iter()
        .enumerate()
        .find_map(|(left, a)| changed.record.entries.iter().enumerate().find(|(_, b)| b.id != a.id).map(|(right, _)| (left, right)))
        .unwrap();
    let left = changed.record.entries[distinct.0].entry_block.clone();
    let right = changed.record.entries[distinct.1].entry_block.clone();
    changed.record.edges.push(cellscript_artifact_checker::LoweringEdge {
        from: left.clone(),
        to: right.clone(),
        kind: EdgeKind::Call,
    });
    changed.record.edges.push(cellscript_artifact_checker::LoweringEdge { from: right, to: left, kind: EdgeKind::Call });
    changed.record.canonicalize();
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2418RecursionPolicyInvalid);
}

#[test]
fn stable_rejection_codes_cover_elf_sections_instructions_flow_and_digests() {
    let valid = Fixture::new();

    let mut changed = valid.clone();
    changed.artifact[0] = 0;
    changed.bind_artifact_identity();
    assert_code(&changed, CheckerRejectionCode::V2411ElfFormatInvalid);

    let mut changed = valid.clone();
    let section_table = u64::from_le_bytes(changed.artifact[40..48].try_into().unwrap()) as usize;
    let rodata_type = section_table + 2 * 64 + 4;
    changed.artifact[rodata_type..rodata_type + 4].copy_from_slice(&6_u32.to_le_bytes());
    changed.bind_artifact_identity();
    assert_code(&changed, CheckerRejectionCode::V2412ElfSectionInvalid);

    let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    let text_offset = elf.text.offset as usize;

    let mut changed = valid.clone();
    changed.artifact[text_offset..text_offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    changed.bind_artifact_identity();
    assert_code(&changed, CheckerRejectionCode::V2413InstructionInvalid);

    let mut changed = valid.clone();
    changed.artifact[text_offset..text_offset + 4].copy_from_slice(&encode_jal(1_048_574).to_le_bytes());
    changed.bind_artifact_identity();
    assert_code(&changed, CheckerRejectionCode::V2414ControlFlowInvalid);

    let mut changed = valid.clone();
    let candidate = elf
        .instructions
        .windows(2)
        .find(|pair| {
            let word = pair[0].word;
            let rd = (word >> 7) & 0x1f;
            let next = pair[1].word;
            let next_uses_rd_for_sp =
                next & 0x7f == 0x33 && (next >> 7) & 0x1f == 2 && (next >> 15) & 0x1f == 2 && (next >> 20) & 0x1f == rd;
            valid.record.text_range.contains(pair[0].address)
                && word & 0x7f == 0x13
                && rd != 2
                && !next_uses_rd_for_sp
                && valid
                    .record
                    .blocks
                    .iter()
                    .any(|block| block.range.contains(pair[0].address) && pair[0].address + 4 < block.range.end)
        })
        .map(|pair| pair[0])
        .expect("fixture must contain a non-terminating add-immediate instruction");
    let block_offset = elf.text.offset as usize + (candidate.address - elf.text.address) as usize;
    changed.artifact[block_offset..block_offset + 4].copy_from_slice(&(candidate.word ^ (1 << 20)).to_le_bytes());
    changed.bind_artifact_identity();
    assert_code(&changed, CheckerRejectionCode::V2415BlockDigestMismatch);
}

#[test]
fn named_data_shapes_retain_independent_codec_bounds_and_source_checks() {
    let unused = Fixture::from_source("module unused_nested_schema;\npub resource Batch has store { entries: NestedValues<Vec<u8>, 3, 8, 128>, }\npub action inspect() -> u64 {  return 0; }");
    assert!(
        unused.record.blocks.iter().all(|block| block.nested_cell_labels.is_empty() && block.nested_read_labels.is_empty()),
        "a declaration alone must not imply runtime nested decoding"
    );
    for source in [
        NESTED_CELL_CODEC_SOURCE,
        "module unused_nested_field;\npub resource Batch has store, consume, burn { entries: NestedValues<Vec<u8>, 2, 3, 32>, }\npub action remove(input before: Batch) {  destroy_singleton_type(before); }",
    ] {
        assert_bounded_admitted(&Fixture::from_source(source));
    }
    let source = include_str!("../syntax_combo/seeds/named-data-shapes.cell");
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let valid = Fixture::from_result(
            compile(
                source,
                CompileOptions {
                    edition: cellscript::CURRENT_EDITION,
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        for old in ["NestedValues<Vec<u8>, 3, 8, 128>", "NestedValues<Entry, 3, 8, 128>"] {
            for new in [old.replace(", 3,", ", 2,"), old.replace(", 8,", ", 7,"), old.replace("128", "127")] {
                let mut changed = valid.clone();
                let mut parameters_changed = 0;
                for entry in &mut changed.record.typed_semantics.entries {
                    for param in &mut entry.params {
                        if param.ty == old {
                            param.ty = new.clone();
                            parameters_changed += 1;
                        }
                    }
                    for local in &mut entry.locals {
                        if local.ty == old {
                            local.ty = new.clone();
                        }
                    }
                    for operation in entry.blocks.iter_mut().flat_map(|block| &mut block.operations) {
                        for operand in &mut operation.operands {
                            if operand.ty == old {
                                operand.ty = new.clone();
                            }
                        }
                    }
                }
                assert!(parameters_changed > 0, "the resolved parameter shape must be present: {old}");
                changed.rebind_layered_identities();
                assert!(changed.check().is_err(), "accepted changed resolved shape {new}");
            }
        }
        let start = valid
            .record
            .blocks
            .iter()
            .find(|block| block.machine_label.as_deref().is_some_and(|label| label.starts_with(".Lnested_param_codec_")))
            .unwrap()
            .range
            .start;
        let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
        let word = elf.instructions.iter().find(|instruction| instruction.address == start).unwrap().word;
        let mut changed = valid.clone();
        changed.replace_machine_word(start, word ^ (1 << 20));
        assert!(changed.check().is_err(), "named shape must not bypass the codec instruction proof");
        assert_bounded_admitted(&valid);
    }
}

#[test]
fn indexed_block_scopes_restore_exact_rows_and_reject_invalid_tables() {
    use cellscript_artifact_checker::{canonical_bytes, check_bundle, parse_lowering_record};

    let mut fixture = Fixture::new();
    let expected = fixture.record.blocks.to_vec();
    let budgets = CheckerBudgets::default();
    fixture.record.blocks.use_indexed_scope_encoding();
    fixture.rebind_sidecars();
    let indexed = canonical_bytes(&fixture.record).unwrap();
    assert_eq!(parse_lowering_record(&indexed, &budgets).unwrap().blocks.as_slice(), expected);
    check_bundle(
        &fixture.artifact,
        &serde_json::to_vec(&fixture.metadata).unwrap(),
        &indexed,
        &canonical_bytes(&fixture.source_map).unwrap(),
        &budgets,
    )
    .unwrap();

    let canonical: Value = serde_json::from_slice(&indexed).unwrap();
    let assert_bad_table = |edit: fn(&mut Value)| {
        let mut changed = canonical.clone();
        edit(&mut changed["blocks"]["indexed_scopes_v1"]);
        assert_eq!(
            parse_lowering_record(&serde_json::to_vec(&changed).unwrap(), &budgets).unwrap_err().code,
            CheckerRejectionCode::V2401MalformedJson,
        );
    };
    assert_bad_table(|table| table["rows"][0]["o"] = serde_json::json!(u64::MAX));
    assert_bad_table(|table| table["rows"][0]["f"] = serde_json::json!(0));
    assert_bad_table(|table| {
        let duplicate = table["scopes"][0].clone();
        table["scopes"].as_array_mut().unwrap().insert(0, duplicate);
    });
    assert_bad_table(|table| {
        let name = "x".repeat(1024 * 1024);
        table["scopes"] = serde_json::json!([[name, 0, 0]]);
        let mut row = table["rows"][0].clone();
        row["o"] = serde_json::json!(0);
        table["rows"] = serde_json::json!(vec![row; 5]);
    });

    let frame = fixture.record.blocks[0].frame_size_bytes;
    fixture.record.blocks[0].frame_size_bytes = frame + 16;
    fixture.rebind_sidecars();
    assert_eq!(
        check_bundle(
            &fixture.artifact,
            &serde_json::to_vec(&fixture.metadata).unwrap(),
            &canonical_bytes(&fixture.record).unwrap(),
            &canonical_bytes(&fixture.source_map).unwrap(),
            &budgets,
        )
        .unwrap_err()
        .code,
        CheckerRejectionCode::V2407AbiOrStackInvalid,
    );
    fixture.record.blocks[0].frame_size_bytes = frame;
    fixture.record.blocks[0].byte_digest = "00".repeat(32);
    fixture.rebind_sidecars();
    assert_eq!(
        check_bundle(
            &fixture.artifact,
            &serde_json::to_vec(&fixture.metadata).unwrap(),
            &canonical_bytes(&fixture.record).unwrap(),
            &canonical_bytes(&fixture.source_map).unwrap(),
            &budgets,
        )
        .unwrap_err()
        .code,
        CheckerRejectionCode::V2415BlockDigestMismatch,
    );
}

#[test]
fn indexed_block_layout_restores_the_machine_graph_and_binds_wire_bytes() {
    use cellscript_artifact_checker::{canonical_bytes, parse_lowering_record};

    let mut fixture = Fixture::new();
    let expected = fixture.record.blocks.to_vec();
    fixture.record.blocks.use_indexed_scope_encoding();
    let scopes = canonical_bytes(&fixture.record).unwrap();
    assert!(fixture.record.blocks.try_index_layout());
    fixture.rebind_sidecars();
    let indexed = canonical_bytes(&fixture.record).unwrap();
    let budgets = CheckerBudgets::default();
    assert!(indexed.len() < scopes.len());
    assert_eq!(parse_lowering_record(&indexed, &budgets).unwrap().blocks.as_slice(), expected);
    fixture.check().unwrap();

    let canonical: Value = serde_json::from_slice(&indexed).unwrap();
    for edit in [
        (|table: &mut Value| table["rows"][0]["x"] = serde_json::json!(0)) as fn(&mut Value),
        |table| table["layout"]["start"] = serde_json::json!(u64::MAX),
        |table| table["rows"][0]["d"] = serde_json::json!(u64::MAX),
        |table| table["rows"][0]["k"] = serde_json::json!(8),
        |table| table["rows"][0]["i"] = serde_json::json!("mb000000"),
    ] {
        let mut changed = canonical.clone();
        edit(&mut changed["blocks"]["indexed_layout_v1"]);
        assert_eq!(
            parse_lowering_record(&serde_json::to_vec(&changed).unwrap(), &budgets).unwrap_err().code,
            CheckerRejectionCode::V2401MalformedJson,
        );
    }

    fixture.record.blocks[0].byte_digest.clone_from(&expected[1].byte_digest);
    fixture.rebind_sidecars();
    let repeated_digest = canonical_bytes(&fixture.record).unwrap();
    let repeated_wire: Value = serde_json::from_slice(&repeated_digest).unwrap();
    assert!(repeated_wire["blocks"]["indexed_layout_v1"]["rows"][0]["d"].is_u64());
    assert_eq!(
        parse_lowering_record(&repeated_digest, &budgets).unwrap().blocks.as_slice(),
        fixture.record.blocks.as_slice()
    );
    assert_eq!(fixture.check().unwrap_err(), CheckerRejectionCode::V2415BlockDigestMismatch);
}

#[test]
fn compact_metadata_operations_preserve_the_typed_identity_and_checker_binding() {
    use cellscript_artifact_checker::{compact_metadata_operations, TypedSemanticRecord};

    let fixture = Fixture::new();
    let mut packed = fixture.metadata.clone();
    compact_metadata_operations(&mut packed).unwrap();
    assert!(serde_json::to_vec(&packed).unwrap().len() < serde_json::to_vec(&fixture.metadata).unwrap().len());

    let typed: TypedSemanticRecord = serde_json::from_value(packed["typed_semantics"].clone()).unwrap();
    assert_eq!(typed, fixture.record.typed_semantics);
    assert_eq!(canonical_hash(cellscript_artifact_checker::TYPED_SEMANTICS_SCHEMA, &typed).unwrap(), fixture.record.typed_semantics_hash);
    check_bundle(
        &fixture.artifact,
        &serde_json::to_vec(&packed).unwrap(),
        &canonical_bytes(&fixture.record).unwrap(),
        &canonical_bytes(&fixture.source_map).unwrap(),
        &CheckerBudgets::default(),
    )
    .unwrap();

    let entries = packed["typed_semantics"]["entries"].as_array_mut().unwrap();
    let operation = entries
        .iter_mut()
        .flat_map(|entry| entry["blocks"].as_array_mut().unwrap())
        .flat_map(|block| block["operations"].as_array_mut().unwrap())
        .find(|operation| !operation[3].as_array().unwrap().is_empty())
        .unwrap();
    operation[3][0].as_array_mut().unwrap().push(Value::Null);
    assert!(serde_json::from_value::<TypedSemanticRecord>(packed["typed_semantics"].clone()).is_err());
}
