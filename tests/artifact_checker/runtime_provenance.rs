#[test]
fn checker_rejects_runtime_access_provenance_tampering_after_hash_rebinding() {
    let valid = Fixture::from_result(
        compile(
            RUNTIME_PROVENANCE_SOURCE,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    assert_eq!(valid.metadata["metadata_schema_version"], Value::from(cellscript::METADATA_SCHEMA_VERSION));
    assert_eq!(
        valid.metadata["runtime"]["ckb_runtime_access_provenance_contract"],
        Value::String("cellscript-ckb-runtime-access-provenance-v2".to_string())
    );

    let mut changed = valid.clone();
    changed.metadata["runtime"]["ckb_runtime_access_provenance_contract"] = Value::String("tampered".to_string());
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mutate_matching_accesses = |metadata: &mut Value, mutation: fn(&mut Value)| {
        for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
            let accesses = metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
            let access = accesses
                .iter_mut()
                .find(|access| access["operation"] == "cell-data-hash-field")
                .expect("dynamic CellDep data-hash access");
            mutation(access);
        }
    };

    // A current selector has one representation even when a legacy index
    // would have agreed with a literal or a dynamic placeholder.
    for pointer in ["/runtime/ckb_runtime_accesses/0", "/actions/0/ckb_runtime_accesses/0"] {
        assert!(valid.metadata.pointer(pointer).unwrap().get("index").is_none());
        let mut changed = valid.clone();
        changed.metadata.pointer_mut(pointer).unwrap()["index"] = Value::from(0);
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    }
    let mut previous = valid.clone();
    previous.metadata["metadata_schema_version"] = Value::from(79);
    previous.rebind_sidecars();
    assert_code(&previous, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    mutate_matching_accesses(&mut changed.metadata, |access| {
        access["provenance"]["index"]["max_inclusive"] = Value::from(u64::from(u32::MAX) - 1);
    });
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    mutate_matching_accesses(&mut changed.metadata, |access| {
        access["provenance"]["source"]["resolved_source"] = Value::String("HeaderDep".to_string());
    });
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    mutate_matching_accesses(&mut changed.metadata, |access| {
        access["provenance"]["range"]["length"]["value"] = Value::from(0);
    });
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    changed.metadata["actions"][0]["ckb_runtime_accesses"][0]["binding"] = Value::String("tampered".to_string());
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let set_transaction_hash_access_field = |metadata: &mut Value, field: &str, value: &Value| {
        for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
            let accesses = metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
            let access = accesses
                .iter_mut()
                .find(|access| access["operation"] == "transaction-hash")
                .expect("canonical transaction-hash access");
            access[field] = value.clone();
        }
    };

    for mutation in [
        ("operation", Value::String("transaction-hash-unbound".to_string())),
        ("syscall", Value::String("LOAD_TRANSACTION".to_string())),
        ("binding", Value::String("ckb::transaction_bytes".to_string())),
    ] {
        let mut changed = valid.clone();
        set_transaction_hash_access_field(&mut changed.metadata, mutation.0, &mutation.1);
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    }

    let mut changed = valid.clone();
    for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
        let access = changed
            .metadata
            .pointer_mut(pointer)
            .and_then(Value::as_array_mut)
            .unwrap()
            .iter_mut()
            .find(|access| access["operation"] == "transaction-hash")
            .expect("canonical transaction-hash access");
        access["provenance"]["range"]["length"]["value"] = Value::from(31);
        access["provenance"]["range"]["length"]["max_inclusive"] = Value::from(31);
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    let handle = changed.metadata["runtime"]["transaction_view_handles"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|handle| handle["handle_type"] == "InputView<Token>")
        .expect("typed Input view handle");
    handle["provenance"]["index"]["binding"] = Value::String(String::new());
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
}

#[test]
fn checker_binds_bounded_witness_read_metadata_to_its_typed_helper_operands() {
    let valid = Fixture::from_result(
        compile(
            "module bounded_witness_parameter;
             private fn read(view: WitnessBytesView<entry, 64>, offset: u64) -> u64 {
                 let alias = view; witness::u64_le(alias, offset)
             }
             action inspect(witness offset: u64) { let view = witness::bounded_entry(source::input(0), 64);
                 let _ = read(view, offset); }",
            CompileOptions {
                diagnostics: cellscript::CompilerDiagnostics::without_optimizations(),
                target: Some("riscv64-elf".into()),
                ..CompileOptions::default()
            },
        )
        .unwrap(),
    );

    for mutate in [
        |access: &mut Value| {
            access["provenance"]["source"]["binding"] = Value::from("absent");
            access["provenance"]["index"]["binding"] = Value::from("absent.index");
        },
        |access: &mut Value| access["provenance"]["range"]["offset"]["binding"] = Value::from("absent"),
        |access: &mut Value| access["provenance"]["range"]["offset"]["max_inclusive"] = Value::from(32),
        |access: &mut Value| {
            access["operation"] = Value::from("witness-bounded-output_type-u64-le");
            access["binding"] = Value::from("witness::bounded_output_type");
        },
    ] {
        let mut changed = valid.clone();
        for pointer in ["/runtime/ckb_runtime_accesses", "/functions/0/ckb_runtime_accesses"] {
            let access = changed
                .metadata
                .pointer_mut(pointer)
                .and_then(Value::as_array_mut)
                .unwrap()
                .iter_mut()
                .find(|access| access["operation"] == "witness-bounded-entry-u64-le")
                .unwrap();
            assert_eq!(access["provenance"]["source"]["resolved_source"], "SourceView");
            mutate(access);
        }
        changed.rebind_sidecars();
        let error = check_bundle_values(
            &changed.artifact,
            &changed.metadata,
            &changed.record,
            &changed.source_map,
            &CheckerBudgets::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, CheckerRejectionCode::V2410MetadataBindingMismatch);
        assert!(error.to_string().contains("differ from typed operations"), "{error}");
    }

    let mut changed = valid.clone();
    let access = changed.metadata["functions"][0]["ckb_runtime_accesses"].as_array_mut().unwrap().pop().unwrap();
    changed.metadata["actions"][0]["ckb_runtime_accesses"].as_array_mut().unwrap().push(access);
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
}

#[test]
fn checker_rejects_a_single_coordinate_claim_for_a_joined_witness_read() {
    let valid = Fixture::from_source(
        "module witness_join_evidence;
         action inspect(witness absolute: bool) {
             let input = witness::bounded_raw(source::input(0), 64);
             let grouped = witness::bounded_raw(source::group_input(0), 64);
             let selected = if absolute { input } else { grouped };
             require witness::byte(selected, 0) != 0;
         }",
    );
    let mut single_coordinate = valid.clone();
    let mut omitted = valid;
    for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
        let accesses = single_coordinate.metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
        let access = accesses.iter_mut().find(|access| access["operation"] == "witness-bounded-raw-u8").unwrap();
        assert_eq!(access["provenance"]["source"]["resolved_source"], "SourceView");
        access["provenance"]["source"]["resolved_source"] = Value::from("Input");
        access["provenance"]["index"] = serde_json::json!({"kind": "static", "value": 0, "max_inclusive": u32::MAX});

        let accesses = omitted.metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
        let count = accesses.len();
        accesses.retain(|access| access["operation"] != "witness-bounded-raw-u8");
        assert_eq!(accesses.len() + 1, count);
    }
    for mut changed in [single_coordinate, omitted] {
        changed.rebind_sidecars();
        let error = check_bundle_values(
            &changed.artifact,
            &changed.metadata,
            &changed.record,
            &changed.source_map,
            &CheckerBudgets::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, CheckerRejectionCode::V2410MetadataBindingMismatch);
        assert!(error.message.contains("differ from typed operations"), "{error}");
    }
}

#[test]
fn checker_distinguishes_witness_coordinates_captured_before_and_after_index_reassignment() {
    let valid = Fixture::from_source_with_diagnostics(
        "module reassigned_witness_index;
         action inspect(witness first_index: u64, witness take_first: bool) {
             let mut index = first_index;
             let first = witness::bounded_raw(source::input(index), 64);
             index = first_index + 1;
             let last = witness::bounded_raw(source::input(index), 64);
             let view = if take_first { first } else { last };
             require view.size != 0;
         }",
        CompilerDiagnostics::without_optimizations(),
    );
    let concrete = valid.metadata["runtime"]["transaction_view_handles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|handle| handle["handle_type"] == "WitnessBytesView<raw,64>" && handle["provenance"]["index"]["kind"] == "dynamic")
        .expect("constructor retains a concrete source with a runtime index");
    let mut claimed = valid.clone();
    for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
        let access = claimed
            .metadata
            .pointer_mut(pointer)
            .and_then(Value::as_array_mut)
            .unwrap()
            .iter_mut()
            .find(|access| access["operation"] == "witness-bounded-raw-size")
            .unwrap();
        assert_eq!(access["provenance"]["source"]["resolved_source"], "SourceView");
        access["provenance"]["source"]["resolved_source"] = Value::from("Input");
        access["provenance"]["index"] = concrete["provenance"]["index"].clone();
    }
    claimed.rebind_sidecars();
    assert_code(&claimed, CheckerRejectionCode::V2410MetadataBindingMismatch);
}

#[test]
fn checker_binds_header_dep_fields_widths_syscalls_and_terminal_errors_to_machine_code() {
    let valid = Fixture::from_result(
        compile(
            HEADER_DEP_SOURCE,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );

    let mutate_access = |metadata: &mut Value, operation: &str, mutation: &dyn Fn(&mut Value)| {
        for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
            let access = metadata
                .pointer_mut(pointer)
                .and_then(Value::as_array_mut)
                .unwrap()
                .iter_mut()
                .find(|access| access["operation"] == operation)
                .unwrap_or_else(|| panic!("missing HeaderDep access {operation}"));
            mutation(access);
        }
    };
    for (operation, mutation) in [
        ("header-dep-epoch-number", ("syscall", Value::String("LOAD_HEADER".to_string()))),
        ("header-dep-epoch-start-block-number", ("binding", Value::String("HeaderDepView.timestamp".to_string()))),
        ("header-dep-epoch-length", ("source", Value::String("Input".to_string()))),
    ] {
        let mut changed = valid.clone();
        mutate_access(&mut changed.metadata, operation, &|access| access[mutation.0] = mutation.1.clone());
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    }

    let mut changed = valid.clone();
    mutate_access(&mut changed.metadata, "header-dep-block-number", &|access| {
        access["provenance"]["range"]["length"]["value"] = Value::from(207);
        access["provenance"]["range"]["length"]["max_inclusive"] = Value::from(207);
    });
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    let timestamp_call = changed
        .record
        .typed_semantics
        .entries
        .iter_mut()
        .flat_map(|entry| &mut entry.blocks)
        .flat_map(|block| &mut block.operations)
        .find(|operation| operation.call.as_ref().is_some_and(|call| call.target == "__ckb_header_dep_timestamp_millis"))
        .expect("timestamp typed helper call");
    timestamp_call.call.as_mut().unwrap().return_type = "BlockNumber".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let scalar_site = valid
        .record
        .syscall_sites
        .iter()
        .find(|site| site.contract == "ckb-header-dep-epoch-number-v1")
        .expect("epoch-number syscall site")
        .clone();
    let full_site = valid
        .record
        .syscall_sites
        .iter()
        .find(|site| site.contract == "ckb-header-dep-block-number-v1")
        .expect("block-number syscall site")
        .clone();

    for mutate in [
        |site: &mut cellscript_artifact_checker::SyscallSite| site.syscall_number = Some(2081),
        |site: &mut cellscript_artifact_checker::SyscallSite| site.source_domain = "HeaderDep".to_string(),
        |site: &mut cellscript_artifact_checker::SyscallSite| site.index_domain = "unbounded".to_string(),
        |site: &mut cellscript_artifact_checker::SyscallSite| site.return_code_checked = false,
        |site: &mut cellscript_artifact_checker::SyscallSite| site.buffer_limit_bytes = 7,
    ] {
        let mut changed = valid.clone();
        let site = changed.record.syscall_sites.iter_mut().find(|site| site.address == scalar_site.address).unwrap();
        mutate(site);
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2417SyscallContractInvalid);
    }

    for delta in [-48_i64, -40, -12, -4, 4, 20] {
        let mut changed = valid.clone();
        let address = scalar_site.address.checked_add_signed(delta).unwrap();
        let word = parse_elf(&changed.artifact, CheckerBudgets::default().instructions)
            .unwrap()
            .instructions
            .iter()
            .find(|instruction| instruction.address == address)
            .unwrap()
            .word;
        changed.replace_machine_word(address, word ^ (1 << 20));
        assert_eq!(changed.check(), Err(CheckerRejectionCode::V2417SyscallContractInvalid), "scalar delta {delta}");
    }

    for delta in [-44_i64, -36, -4, 4, 20, 28] {
        let mut changed = valid.clone();
        let address = full_site.address.checked_add_signed(delta).unwrap();
        let word = parse_elf(&changed.artifact, CheckerBudgets::default().instructions)
            .unwrap()
            .instructions
            .iter()
            .find(|instruction| instruction.address == address)
            .unwrap()
            .word;
        changed.replace_machine_word(address, word ^ (1 << 20));
        assert_eq!(changed.check(), Err(CheckerRejectionCode::V2417SyscallContractInvalid), "full delta {delta}");
    }

    for (site, delta) in [(&scalar_site, 8_i64), (&full_site, 8), (&full_site, 40)] {
        let mut changed = valid.clone();
        let address = site.address.checked_add_signed(delta).unwrap();
        let word = parse_elf(&changed.artifact, CheckerBudgets::default().instructions)
            .unwrap()
            .instructions
            .iter()
            .find(|instruction| instruction.address == address)
            .unwrap()
            .word;
        changed.replace_machine_word(address, word ^ (1 << 20));
        assert_eq!(changed.check(), Err(CheckerRejectionCode::V2414ControlFlowInvalid), "terminal error delta {delta}");
    }

    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let fixture = Fixture::from_result(
            compile(
                HEADER_DEP_SOURCE,
                CompileOptions {
                    edition: CURRENT_EDITION,
                    target: Some("riscv64-elf".to_string()),
                    target_profile: Some("ckb".to_string()),
                    diagnostics,
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        assert_eq!(
            fixture.record.syscall_sites.iter().filter(|site| site.contract.starts_with("ckb-header-dep-")).count(),
            5,
            "strategy {diagnostics} must retain every specialized HeaderDep syscall site"
        );
    }

    let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    let invalid_source_error = valid
        .record
        .blocks
        .iter()
        .filter(|block| block.owner_entry == "runtime:__ckb_header_dep_epoch_number")
        .flat_map(|block| elf.instructions.iter().filter(move |instruction| block.range.contains(instruction.address)))
        .find(|instruction| {
            instruction.word & 0x7f == 0x13
                && (instruction.word >> 7) & 0x1f == 10
                && (instruction.word >> 15) & 0x1f == 0
                && (instruction.word as i32) >> 20 == 44
        })
        .expect("invalid HeaderDep source error")
        .address;
    let mut changed = valid;
    let word = elf.instructions.iter().find(|instruction| instruction.address == invalid_source_error).unwrap().word;
    changed.replace_machine_word(invalid_source_error, word ^ (1 << 20));
    assert_code(&changed, CheckerRejectionCode::V2414ControlFlowInvalid);
}

#[test]
fn checker_binds_canonical_script_hash_metadata_types_and_machine_serialization() {
    let valid = Fixture::from_result(
        compile(
            SCRIPT_HASH_SOURCE,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    assert_eq!(valid.record.version, cellscript_artifact_checker::LOWERING_RECORD_VERSION);

    let mutate_access = |metadata: &mut Value, mutation: fn(&mut Value)| {
        for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
            let access = metadata
                .pointer_mut(pointer)
                .and_then(Value::as_array_mut)
                .unwrap()
                .iter_mut()
                .find(|access| access["operation"] == "script-hash-v1")
                .expect("canonical Script hash access");
            mutation(access);
        }
    };
    for mutation in [
        |access: &mut Value| access["syscall"] = Value::String("SHA256".to_string()),
        |access: &mut Value| access["source"] = Value::String("Expression".to_string()),
        |access: &mut Value| access["provenance"]["source"]["origin"] = Value::String("implicit-lowering".to_string()),
        |access: &mut Value| {
            access["provenance"]["range"]["length"]["value"] = Value::from(56);
            access["provenance"]["range"]["length"]["max_inclusive"] = Value::from(56);
        },
    ] {
        let mut changed = valid.clone();
        mutate_access(&mut changed.metadata, mutation);
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    }

    let mut changed = valid.clone();
    let call = changed
        .record
        .typed_semantics
        .entries
        .iter_mut()
        .flat_map(|entry| &mut entry.blocks)
        .flat_map(|block| &mut block.operations)
        .find_map(|operation| operation.call.as_mut().filter(|call| call.target == "__ckb_script_hash"))
        .expect("typed Script hash call");
    call.return_type = "ScriptHash".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let script_entry =
        valid.record.entries.iter().find(|entry| entry.id == "runtime:__ckb_script_hash").expect("Script hash runtime entry");
    let base =
        valid.record.blocks.iter().find(|block| block.id == script_entry.entry_block).expect("Script hash entry block").range.start;
    let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    for delta in [36_u64, 108, 144, 188, 200, 252, 280, 300] {
        let mut changed = valid.clone();
        let address = base + delta;
        let word = elf.instructions.iter().find(|instruction| instruction.address == address).unwrap().word;
        changed.replace_machine_word(address, word ^ (1 << 20));
        assert_eq!(changed.check(), Err(CheckerRejectionCode::V2417SyscallContractInvalid), "machine delta {delta}");
    }

    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let fixture = Fixture::from_result(
            compile(
                SCRIPT_HASH_SOURCE,
                CompileOptions {
                    edition: CURRENT_EDITION,
                    target: Some("riscv64-elf".to_string()),
                    target_profile: Some("ckb".to_string()),
                    diagnostics,
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        assert_eq!(fixture.check(), Ok(()), "strategy {diagnostics} must preserve the Script hash machine contract");
    }
}

#[test]
fn checker_binds_bounded_witness_owner_limit_range_and_typed_retyping() {
    let valid = Fixture::from_result(
        compile(
            BOUNDED_WITNESS_SOURCE,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    assert_eq!(valid.metadata["metadata_schema_version"], Value::from(cellscript::METADATA_SCHEMA_VERSION));

    let mutate_bounded_accesses = |metadata: &mut Value, mutation: fn(&mut Value)| {
        for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
            let accesses = metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
            for access in accesses
                .iter_mut()
                .filter(|access| access["operation"].as_str().is_some_and(|operation| operation.starts_with("witness-bounded-lock-")))
            {
                mutation(access);
            }
        }
    };

    let mut changed = valid.clone();
    bounded_lock_handle(&mut changed.metadata)["witness_owner"] = Value::String("entry".to_string());
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    bounded_lock_handle(&mut changed.metadata)["max_bytes"] = Value::from(63);
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    bounded_lock_handle(&mut changed.metadata)["provenance"]["range"]["length"]["max_inclusive"] = Value::from(63);
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid.clone();
    mutate_bounded_accesses(&mut changed.metadata, |access| {
        access["provenance"]["range"]["offset"]["max_inclusive"] = Value::from(63);
    });
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid;
    let local = changed
        .record
        .typed_semantics
        .entries
        .iter_mut()
        .flat_map(|entry| &mut entry.locals)
        .find(|local| local.ty == "WitnessBytesView<lock,64>")
        .expect("typed bounded witness local");
    local.ty = "WitnessBytesView<signer,64>".to_string();
    changed.rebind_layered_identities();
    assert_code(&changed, CheckerRejectionCode::V2419TypedSemanticsInvalid);
}

#[test]
fn checker_binds_zero_lock_signing_domain_to_runtime_access_and_typed_call() {
    let valid = Fixture::from_result(
        compile(
            SIGHASH_ZERO_LOCK_SOURCE,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    assert_eq!(valid.metadata["metadata_schema_version"], Value::from(cellscript::METADATA_SCHEMA_VERSION));
    assert_eq!(valid.metadata["runtime"]["signing_message_domains"].as_array().unwrap().len(), 1);

    for (field, tampered) in [
        ("contract", "tampered-signing-domain"),
        ("digest_type", "Hash"),
        ("first_witness_lock_transform", "preserve-prefix-and-zero-signatures"),
        ("runtime_helper", "__tampered_sighash"),
    ] {
        let mut changed = valid.clone();
        changed.metadata["runtime"]["signing_message_domains"][0][field] = Value::String(tampered.to_string());
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    }

    let mut changed = valid.clone();
    changed.metadata["runtime"]["signing_message_domains"] = serde_json::json!([]);
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);

    let mut changed = valid;
    changed.metadata["runtime"]["signing_message_domains"][0]["max_group_inputs"] = Value::from(5);
    for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
        let access = changed
            .metadata
            .pointer_mut(pointer)
            .and_then(Value::as_array_mut)
            .unwrap()
            .iter_mut()
            .find(|access| access["operation"] == "sighash-all-zero-lock-v1")
            .expect("bounded sighash runtime access");
        access["provenance"]["index"]["max_inclusive"] = Value::from(4);
    }
    changed.rebind_sidecars();
    let error =
        check_bundle_values(&changed.artifact, &changed.metadata, &changed.record, &changed.source_map, &CheckerBudgets::default())
            .expect_err("metadata and access bounds cannot diverge from the typed call");
    assert_eq!(error.code, CheckerRejectionCode::V2410MetadataBindingMismatch);
    assert!(error.message.contains("typed bounded sighash call"), "{error}");
}

#[test]
fn checker_binds_the_complete_header_hash_read_and_digest() {
    let fixture = Fixture::from_result(
        compile(
            r#"
module header_hash_machine;
pub action inspect(witness index: u64, witness expected: Hash) -> u64 {
    require ckb::header_dep(index).hash == expected;
    return 0;
}

"#,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    fixture.check().unwrap();
    let site = fixture
        .record
        .syscall_sites
        .iter()
        .find(|site| site.contract == "ckb-header-dep-hash-v1")
        .expect("typed HeaderDep hash LOAD_HEADER");
    let decoded = parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap();

    for (delta, mutation) in [
        (-32_i64, "syscall input length"),
        (-16, "syscall offset"),
        (-12, "syscall source"),
        (4, "syscall status guard"),
        (20, "digest input length"),
        (28, "digest input address"),
        (32, "digest output address"),
    ] {
        let address = site.address.checked_add_signed(delta).unwrap();
        let instruction = decoded.instructions.iter().find(|instruction| instruction.address == address).unwrap();
        let mut changed = fixture.clone();
        changed.replace_machine_word(address, instruction.word ^ (1 << 20));
        assert!(changed.check().is_err(), "rebound mutation passed: {mutation}");
    }
}

#[test]
fn checker_binds_optional_dao_rate_offset_status_and_tagged_result() {
    let fixture = Fixture::from_result(compile(
        r#"
module optional_rate;
error History { Missing = 2, }
pub action inspect() {
    require let Option::Some(rate) = dao::try_input_accumulated_rate(source::group_input(0)) else History::Missing;
    require rate != 0;
}
"#,
        CompileOptions {
            edition: CURRENT_EDITION,
            target: Some("riscv64-elf".to_string()),
            target_profile: Some("ckb".to_string()),
            ..Default::default()
        },
    ).unwrap());
    fixture.check().unwrap();
    let contract = "dao-try-input-accumulated-rate-v1";
    let site = fixture.record.syscall_sites.iter().find(|s| s.contract == contract).unwrap();
    let decoded = parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap();
    // Byte capacity, absolute offset, both coordinates, missing/invalid,
    // exact suffix length, the payload split, Some tag and both None limbs.
    for delta in [-36_i64, -20, -16, -12, 4, 12, 36, 44, 48, 52, 56, 64, 68] {
        let address = site.address.checked_add_signed(delta).unwrap();
        let instruction = decoded.instructions.iter().find(|i| i.address == address).unwrap();
        let mut changed = fixture.clone();
        changed.replace_machine_word(address, instruction.word ^ (1 << 20));
        assert!(changed.check().is_err(), "rebound optional rate mutation at {delta}");
    }
    let mut changed = fixture.clone();
    for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
        let accesses = changed.metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
        let access = accesses.iter_mut().find(|a| a["operation"] == "dao-try-input-accumulated-rate").unwrap();
        access["binding"] = Value::String("dao::input_accumulated_rate".into());
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    let mut wrong = fixture.clone();
    let site = wrong.record.syscall_sites.iter_mut().find(|s| s.contract == contract).unwrap();
    site.contract = "ckb-input-has-header-v1".into();
    wrong.rebind_sidecars();
    assert_code(&wrong, CheckerRejectionCode::V2417SyscallContractInvalid);
}

#[test]
fn checker_binds_input_header_presence_to_item_missing_and_exact_length() {
    let fixture = Fixture::from_result(
        compile(
            r#"
module input_headers;
pub action inspect() { require ckb::input_has_header(source::group_input(0)); }
"#,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    fixture.check().unwrap();
    let site = fixture.record.syscall_sites.iter().find(|s| s.contract == "ckb-input-has-header-v1").unwrap();
    let decoded = parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap();
    // Capacity, index, source, status discriminants, exact length and both results.
    for delta in [-32_i64, -16, -12, 4, 12, 36, 44, 52] {
        let address = site.address.checked_add_signed(delta).unwrap();
        let instruction = decoded.instructions.iter().find(|i| i.address == address).unwrap();
        let mut changed = fixture.clone();
        changed.replace_machine_word(address, instruction.word ^ (1 << 20));
        assert!(changed.check().is_err(), "rebound input header mutation at {delta}");
    }
    let mut changed = fixture.clone();
    for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
        let accesses = changed.metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
        let access = accesses.iter_mut().find(|a| a["operation"] == "input-has-header").unwrap();
        access["source"] = Value::String("HeaderDep".into());
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    let mut wrong_site = fixture.clone();
    let site = wrong_site.record.syscall_sites.iter_mut().find(|s| s.contract == "ckb-input-has-header-v1").unwrap();
    site.buffer_limit_bytes = 208;
    wrong_site.rebind_sidecars();
    assert_code(&wrong_site, CheckerRejectionCode::V2417SyscallContractInvalid);
}

#[test]
fn checker_binds_cell_creation_header_sources_and_exact_hash_extent() {
    let fixture = Fixture::from_result(
        compile(
            r#"
module creation_header_hash_machine;
pub resource Token has store { amount: u64, }
pub action inspect(witness input_index: u64, witness dep_index: u64, witness header_index: u64) -> u64 {
    let input = ckb::input::<Token>(input_index);
    let dep = ckb::cell_dep(dep_index);
    let header = ckb::header_dep(header_index);
    require input.creation_header_hash == header.hash;
    require dep.creation_header_hash == header.hash;
    return 0;
}
"#,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    fixture.check().unwrap();
    let site = fixture
        .record
        .syscall_sites
        .iter()
        .find(|site| site.contract == "ckb-cell-creation-header-hash-v1")
        .expect("cell creation header LOAD_HEADER");
    let decoded = parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap();
    for delta in [-32_i64, -12, 4, 20, 28, 32] {
        let address = site.address.checked_add_signed(delta).unwrap();
        let instruction = decoded.instructions.iter().find(|instruction| instruction.address == address).unwrap();
        let mut changed = fixture.clone();
        changed.replace_machine_word(address, instruction.word ^ (1 << 20));
        assert!(changed.check().is_err(), "rebound creation header mutation passed at {delta}");
    }

    let mut changed = fixture;
    for pointer in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
        let accesses = changed.metadata.pointer_mut(pointer).and_then(Value::as_array_mut).unwrap();
        let access = accesses
            .iter_mut()
            .find(|access| {
                access["operation"] == "cell-creation-header-hash" && access["provenance"]["source"]["resolved_source"] == "Input"
            })
            .unwrap();
        access["provenance"]["source"]["resolved_source"] = Value::String("CellDep".into());
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
}

#[test]
fn checker_binds_fixed_cell_dep_view_source_and_extent() {
    let fixture = Fixture::from_result(
        compile(
            r#"
module fixed_cell_dep_data;
pub resource Snapshot has store { revision: u64, owner: Hash, }
pub action inspect(witness index: u64) -> u64 {
    let data = ckb::cell_dep_data::<Snapshot>(index);
    require data.revision == 9;
    return 0;
}
"#,
            CompileOptions {
                edition: CURRENT_EDITION,
                target: Some("riscv64-elf".to_string()),
                target_profile: Some("ckb".to_string()),
                ..Default::default()
            },
        )
        .unwrap(),
    );
    fixture.check().unwrap();
    for (path, value) in
        [("/provenance/source/resolved_source", Value::from("Input")), ("/provenance/range/length/value", Value::from(39))]
    {
        let mut changed = fixture.clone();
        for list in ["/runtime/ckb_runtime_accesses", "/actions/0/ckb_runtime_accesses"] {
            let record = changed.metadata.pointer_mut(list).and_then(Value::as_array_mut).unwrap();
            let read = record.iter_mut().find(|entry| entry["operation"] == "typed-cell-dep-data").unwrap();
            *read.pointer_mut(path).unwrap() = value.clone();
        }
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    }
    let mut changed = fixture.clone();
    let read = fixture
        .record
        .blocks
        .iter()
        .find(|block| block.exact_role_labels.iter().any(|label| label.starts_with(".Lexact_role_data_") && !label.ends_with("_done")))
        .expect("fixed CellDep data load boundary");
    let decoded = parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap();
    let site =
        decoded.instructions.iter().find(|instruction| instruction.address >= read.range.start && instruction.word == 0x73).unwrap();
    let status = decoded.instructions.iter().find(|instruction| instruction.address == site.address + 4).unwrap();
    changed.replace_machine_word(status.address, status.word ^ (1 << 12));
    assert!(changed.check().is_err(), "a rebound artifact with a changed load-status branch was admitted");
}

#[test]
fn checked_record_kinds_survive_sidecar_rebinding() {
    let valid = Fixture::from_source(
        "module records;
         pub resource Pool has store, consume, burn { value: u64, }
         pub action spend(input pool: Pool) { destroy_singleton_type(pool); }",
    );
    let definition = "/types/0";
    let manifest = "/molecule_schema_manifest/entries/0";
    for path in [definition, manifest] {
        assert_eq!(valid.metadata.pointer(path).unwrap()["kind"], "Resource");
        for (key, value) in [
            ("kind", Value::from("Shared")),
            ("kind", Value::from("Receipt")),
            ("kind", Value::from("Struct")),
            ("shared_contention", Value::Bool(false)),
            ("shared_contention", Value::Bool(true)),
        ] {
            let mut changed = valid.clone();
            changed.metadata.pointer_mut(path).unwrap()[key] = value;
            changed.rebind_sidecars();
            assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
        }
    }
    let mut changed = valid.clone();
    for path in [definition, manifest] {
        changed.metadata.pointer_mut(path).unwrap()["kind"] = Value::from("Struct");
    }
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
}

#[test]
fn checker_binds_scheduler_template_after_sidecar_rebinding() {
    let source = r#"
module schedule;
pub resource Pool has store, consume, burn { value: u64, }
pub action spend(input pool: Pool) { destroy_singleton_type(pool); }
"#;
    let valid = Fixture::from_result(compile(source, CompileOptions {target: Some("riscv64-elf".into()),target_profile:Some("ckb".into()),..Default::default()}).unwrap());
    assert_eq!(valid.metadata["actions"][0]["serial_required"],false);
    for (key, value) in [
        ("parallelizable",Value::Bool(false)),
        ("touches_shared",serde_json::json!([])),
        ("serial_required",Value::Bool(true)),
        ("estimated_cycles",Value::from(0)),
        ("scheduler_witness_abi",Value::from("cellscript-scheduler-facts-molecule-v2")),
    ] {
        let mut changed = valid.clone();
        changed.metadata["actions"][0][key]=value;
        changed.rebind_sidecars();
        assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
    }
    let mut changed = valid.clone();
    let hex = changed.metadata["actions"][0]["scheduler_witness_hex"].as_str().unwrap();
    let last = if hex.ends_with('0') { "1" } else { "0" };
    changed.metadata["actions"][0]["scheduler_witness_hex"]=format!("{}{last}",&hex[..hex.len()-1]).into();
    changed.rebind_sidecars();
    assert_code(&changed, CheckerRejectionCode::V2410MetadataBindingMismatch);
}
