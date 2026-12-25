use super::*;

#[test]
fn nested_witness_bytes_remain_bound_across_checked_ipc() {
    let source = r#"
module nested_ipc;
pub action verify(
    witness values: NestedValues<Vec<u8>, 2, 3, 32>,
    witness message: Hash,
    witness pubkey: [u8; 32],
    witness signature: [u8; 64],
) -> bool {
    let bytes = values[0];
    verifier::btc::bip340::require_signature_from_cell_dep(3, VERIFIER_IDENTITY, message, pubkey, signature);
    require bytes.len() == 3;
    require bytes[2] == 204;
    true
}
"#;
    let source = source.replacen("VERIFIER_IDENTITY", &verifier_hash(), 1);
    let options = CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() };
    let ordinary =
        compile(&source, CompileOptions { artifact_assurance: cellscript::ArtifactAssurance::Compiled, ..options.clone() }).unwrap();
    let verified = Fixture::from_result(compile(&source, options).unwrap());
    assert_eq!(ordinary.artifact_bytes, verified.artifact);
    verified.check().unwrap();

    let elf = parse_elf(&verified.artifact, CheckerBudgets::default().instructions).unwrap();
    let spawn = verified.record.entries.iter().find(|entry| entry.id == "runtime:__ckb_spawn_with_fd1").unwrap();
    let owned = |address| verified.record.blocks.iter().any(|block| block.owner_entry == spawn.id && block.range.contains(address));
    let pid_address = elf.instructions.iter().find(|word| owned(word.address) && word.word == 0x01810293).unwrap();
    let mut wrong_output = verified.clone();
    wrong_output.replace_machine_word(pid_address.address, 0x04810293);
    rejects_spawn(&wrong_output);
}

fn fixture(diagnostics: cellscript::CompilerDiagnostics, explicit: bool) -> Fixture {
    let hash = verifier_hash();
    let invocation = if explicit {
        format!("verifier::btc::bip340::require_signature_from_cell_dep(3, {hash}, message, pubkey, signature)")
    } else {
        format!("verifier::btc::bip340::require_signature({hash}, message, pubkey, signature)")
    };
    let source = format!("module spawn_binding;\npub action verify(witness message: Hash, witness pubkey: [u8; 32], witness signature: [u8; 64]) -> bool {{  {invocation}; true }}");
    Fixture::from_result(
        compile(&source, CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() }).unwrap(),
    )
}

fn rejects_spawn(changed: &Fixture) {
    let error =
        check_bundle_values(&changed.artifact, &changed.metadata, &changed.record, &changed.source_map, &CheckerBudgets::default())
            .unwrap_err();
    assert_eq!(error.code, CheckerRejectionCode::V2420TypedMachineBindingInvalid, "{error:?}");
    assert!(error.message.contains("SPAWN machine contract"), "{error:?}");
}

#[test]
fn named_bip340_cell_dep_preserves_the_checked_machine_operand() {
    let source = r#"
module named_spawn;
private const VERIFIER_DEP: u64 = 3;
private const VERIFIER: Hash = Hash::from_bytes(b"VERIFIER_BYTES");
pub action verify(witness key: [u8; 32], witness message: Hash, witness signature: [u8; 64]) {
    verifier::btc::bip340::require_signature_from_cell_dep(VERIFIER_DEP, VERIFIER, message, key, signature);
}
"#;
    // The named dependency and module constant are the same call as the
    // inline literals.
    let source = source.replacen("VERIFIER_BYTES", &"\\x11".repeat(32), 1);
    let hash = verifier_hash();
    let literal = source
        .lines()
        .filter(|line| !line.contains("private const VERIFIER"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("from_cell_dep(VERIFIER_DEP, VERIFIER,", &format!("from_cell_dep(3, {hash},"));
    assert!(!literal.contains("VERIFIER"), "{literal}");
    let options = CompileOptions {
        diagnostics: CompilerDiagnostics::without_optimizations(),
        target: Some("riscv64-elf".into()),
        ..Default::default()
    };
    let named = compile(&source, options.clone()).unwrap();
    let literal = compile(&literal, options).unwrap();
    assert_eq!(named.artifact_bytes, literal.artifact_bytes);
    named.validate().unwrap();
    literal.validate().unwrap();
}

#[test]
fn spawn_private_buffers_child_id_and_status_reject_rebound_machine_changes() {
    for (diagnostics, explicit) in
        [(cellscript::CompilerDiagnostics::default(), false), (cellscript::CompilerDiagnostics::without_optimizations(), true)]
    {
        let valid = fixture(diagnostics, explicit);
        let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
        let entry = valid.record.entries.iter().find(|entry| entry.id == "runtime:__ckb_spawn_with_fd1").unwrap();
        let start = valid.record.blocks.iter().find(|block| block.id == entry.entry_block).unwrap().range.start;
        let owned = elf
            .instructions
            .iter()
            .filter(|instruction| {
                valid.record.blocks.iter().any(|block| block.owner_entry == entry.id && block.range.contains(instruction.address))
            })
            .collect::<Vec<_>>();
        let unique = |mask, expected| {
            let matches = owned.iter().filter(|instruction| instruction.word & mask == expected).collect::<Vec<_>>();
            assert_eq!(matches.len(), 1, "ambiguous SPAWN mutation {expected:#x}/{mask:#x}");
            matches[0].address
        };
        let word = |address| owned.iter().find(|instruction| instruction.address == address).unwrap().word;
        let store = |register: u32, offset: u32| {
            ((offset >> 5) << 25) | (register << 20) | (2 << 15) | (3 << 12) | ((offset & 31) << 7) | 0x23
        };
        let terminator = unique(u32::MAX, store(0, 16));
        let pid_pointer = unique(u32::MAX, (24 << 20) | (2 << 15) | (5 << 7) | 0x13);
        let inherited_pointer = unique(u32::MAX, (8 << 20) | (2 << 15) | (5 << 7) | 0x13);
        let pid = unique(u32::MAX, (24 << 20) | (2 << 15) | (3 << 12) | (11 << 7) | 3);
        let status = unique(u32::MAX, (10 << 7) | 0x13);
        let branch = unique(0x1fff07f, (10 << 15) | (1 << 12) | 0x63);
        for (address, replacement) in [
            (terminator, store(0, 24)),
            (terminator, word(terminator) & !(3 << 12)),
            (pid_pointer, (word(pid_pointer) & 0x000fffff) | (72 << 20)),
            (inherited_pointer, (word(inherited_pointer) & 0x000fffff) | (72 << 20)),
            (pid, (word(pid) & 0x000fffff) | (16 << 20)),
            (pid, (word(pid) & !(7 << 12)) | (4 << 12)),
            (status, word(status) | (1 << 20)),
            (branch, word(branch) ^ (1 << 12)),
        ] {
            let mut changed = valid.clone();
            changed.replace_machine_word(address, replacement);
            rejects_spawn(&changed);
        }
        let calls = elf.control_flow.iter().filter(|edge| edge.target == start).collect::<Vec<_>>();
        assert_eq!(calls.len(), 1);
        let guard = calls[0].address + 4;
        let guard_word = elf.instructions.iter().find(|instruction| instruction.address == guard).unwrap().word;
        for replacement in [guard_word & !(31 << 15), guard_word ^ (1 << 12)] {
            let mut changed = valid.clone();
            changed.replace_machine_word(guard, replacement);
            rejects_spawn(&changed);
        }
        let mut wrong_success = valid.clone();
        let abort = valid.record.blocks.iter().find(|block| block.owner_entry == "runtime:__cellscript_abort").unwrap().range.start;
        wrong_success.redirect_conditional_branch(guard, abort);
        rejects_spawn(&wrong_success);
    }
}

#[test]
fn every_spawn_call_requires_its_own_guard() {
    let hash = verifier_hash();
    let invocation = format!("verifier::btc::bip340::require_signature_from_cell_dep(3, {hash}, message, pubkey, signature)");
    let source = format!("module repeated_spawn;\npub action verify(witness message: Hash, witness pubkey: [u8; 32], witness signature: [u8; 64]) -> bool {{  {invocation}; {invocation}; true }}");
    let valid =
        Fixture::from_result(compile(&source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap());
    let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    let entry = valid.record.entries.iter().find(|entry| entry.id == "runtime:__ckb_spawn_with_fd1").unwrap();
    let start = valid.record.blocks.iter().find(|block| block.id == entry.entry_block).unwrap().range.start;
    let calls = elf.control_flow.iter().filter(|edge| edge.target == start).collect::<Vec<_>>();
    assert_eq!(calls.len(), 2);
    for call in calls {
        let address = call.address + 4;
        let original = elf.instructions.iter().find(|instruction| instruction.address == address).unwrap().word;
        let mut changed = valid.clone();
        changed.replace_machine_word(address, original & !(31 << 15));
        rejects_spawn(&changed);
    }
}

#[test]
fn detached_signature_and_typed_cell_reads_keep_wait_storage_private() {
    let source = r#"
module ipc_with_cell_values;
pub resource SigningState has store { key: Hash, marker: u64 }
private const VERIFIER: Hash = Hash::from_bytes(b"\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11\x11");

pub action verify(witness message: Hash, witness signature: [u8; 64]) -> bool {
    let state = ckb::input::<SigningState>(0).data;
    verifier::btc::bip340::require_signature_from_cell_dep(3, VERIFIER, message, state.key.0, signature);
    return state.marker == 9;
}
"#;
    let valid =
        Fixture::from_result(compile(source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap());
    let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
    let wait = "runtime:__ckb_wait";
    let pointer = elf
        .instructions
        .iter()
        .find(|instruction| {
            instruction.word == (2 << 15) | (11 << 7) | 0x13
                && valid.record.blocks.iter().any(|block| block.owner_entry == wait && block.range.contains(instruction.address))
        })
        .expect("wait supplies its private stack pointer as the exit-code buffer");
    for offset in [8, 16] {
        let mut changed = valid.clone();
        changed.replace_machine_word(pointer.address, pointer.word | (offset << 20));
        let error = check_bundle_values(
            &changed.artifact,
            &changed.metadata,
            &changed.record,
            &changed.source_map,
            &CheckerBudgets::default(),
        )
        .unwrap_err();
        assert_eq!(error.code, CheckerRejectionCode::V2420TypedMachineBindingInvalid, "{error:?}");
        assert!(error.message.contains("runtime:__ckb_wait private IPC frame"), "{error:?}");
    }
}

#[test]
fn exact_zk_spawn_calls_bind_each_profile_and_reject_guard_bypasses() {
    let hash = |byte: u8| format!("Hash::from_bytes(b\"{}\")", format!("\\x{byte:02x}").repeat(32));
    let source = format!(
        r#"module zk_spawn_binding;
pub action update(witness proof: ZkTransitionProof, witness verifier: ExactScriptHandle) -> u64 {{

    zk::require_valid("transition", proof, ckb::cell_dep(0), verifier, {}, {}, {}, {});
    return 0;
}}
"#,
        hash(1),
        hash(2).replace("Hash::", "VerificationKeyCommitment::"),
        hash(3),
        hash(4)
    );
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let valid = Fixture::from_result(
            compile(
                &source,
                CompileOptions {
                    diagnostics,
                    target: Some("riscv64-elf".into()),
                    target_profile: Some("ckb".into()),
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
        let entry = valid.record.entries.iter().find(|entry| entry.id == "runtime:__ckb_spawn_with_fd1").unwrap();
        let start = valid.record.blocks.iter().find(|block| block.id == entry.entry_block).unwrap().range.start;
        let calls = elf.control_flow.iter().filter(|edge| edge.target == start).collect::<Vec<_>>();
        assert_eq!(calls.len(), 1);
        let guard = calls[0].address + 4;
        let original = elf.instructions.iter().find(|instruction| instruction.address == guard).unwrap().word;
        for replacement in [original & !(31 << 15), original ^ (1 << 12)] {
            let mut changed = valid.clone();
            changed.replace_machine_word(guard, replacement);
            rejects_spawn(&changed);
        }
        let success = elf.control_flow.iter().find(|edge| edge.address == guard).unwrap().target;
        let later = valid.record.blocks.iter().map(|block| block.range.start).filter(|address| *address > success).min().unwrap();
        let mut changed = valid.clone();
        changed.redirect_conditional_branch(guard, later);
        rejects_spawn(&changed);
    }
}

#[test]
fn mixed_bip340_and_zk_spawn_calls_keep_distinct_failure_guards() {
    let hash = |byte: u8| format!("Hash::from_bytes(b\"{}\")", format!("\\x{byte:02x}").repeat(32));
    let verifier = verifier_hash();
    let bip = format!("verifier::btc::bip340::require_signature_from_cell_dep(3, {verifier}, message, pubkey, signature)");
    let zk = format!(
        "zk::require_valid(\"transition\", proof, ckb::cell_dep(0), verifier, {}, {}, {}, {})",
        hash(1),
        hash(2).replace("Hash::", "VerificationKeyCommitment::"),
        hash(3),
        hash(4)
    );
    for bip_first in [true, false] {
        let body = if bip_first { format!("{bip};\n{zk};") } else { format!("{zk};\n{bip};") };
        let source = format!(
            "module mixed_spawn_binding;\npub action update(witness proof: ZkTransitionProof, witness verifier: ExactScriptHandle, witness message: Hash, witness pubkey: [u8; 32], witness signature: [u8; 64]) -> u64 {{ \n{body}\nreturn 0; }}"
        );
        let valid = Fixture::from_result(
            compile(
                &source,
                CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
            )
            .unwrap(),
        );
        let elf = parse_elf(&valid.artifact, CheckerBudgets::default().instructions).unwrap();
        let entry = valid.record.entries.iter().find(|entry| entry.id == "runtime:__ckb_spawn_with_fd1").unwrap();
        let start = valid.record.blocks.iter().find(|block| block.id == entry.entry_block).unwrap().range.start;
        let calls = elf.control_flow.iter().filter(|edge| edge.target == start).collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        for call in calls {
            let guard = call.address + 4;
            let original = elf.instructions.iter().find(|instruction| instruction.address == guard).unwrap().word;
            let mut changed = valid.clone();
            changed.replace_machine_word(guard, original & !(31 << 15));
            rejects_spawn(&changed);
        }
    }
}

/// Positions of the CellDep source, the data-hash requirement and the
/// verifier call inside the single action block.
fn bip340_sequence(entry: &cellscript_artifact_checker::TypedSemanticEntry) -> (usize, usize, usize) {
    let operations = &entry.blocks[0].operations;
    let verifier = operations
        .iter()
        .position(|op| op.call.as_ref().is_some_and(|call| call.target.starts_with("__novaseal_bip340_require_signature")))
        .expect("verifier call");
    (verifier - 2, verifier - 1, verifier)
}

#[test]
fn bip340_verifier_calls_reject_unbound_or_retargeted_data_hash_requirements() {
    for explicit in [false, true] {
        let valid = fixture(cellscript::CompilerDiagnostics::default(), explicit);
        fn forge(valid: &Fixture, change: impl Fn(&mut cellscript_artifact_checker::TypedSemanticEntry)) -> Fixture {
            let mut changed = valid.clone();
            let entry = changed.record.typed_semantics.entries.iter_mut().find(|entry| entry.id == "action:verify").unwrap();
            change(entry);
            changed.rebind_layered_identities();
            changed
        }
        let hash_position = usize::from(explicit);
        let mut cases: Vec<(&str, Fixture)> = Vec::new();
        // The requirement pair is gone, so the verifier would spawn unbound.
        cases.push((
            "no source or requirement",
            forge(&valid, |entry| {
                let (source, _, verifier) = bip340_sequence(entry);
                entry.blocks[0].operations.drain(source..verifier);
            }),
        ));
        // The requirement compares a different hash than the call names.
        cases.push((
            "requirement compares another hash",
            forge(&valid, |entry| {
                let (_, requirement, _) = bip340_sequence(entry);
                entry.blocks[0].operations[requirement].operands[1].constant = Some(TypedSemanticConstant::Hash("22".repeat(32)));
            }),
        ));
        // The verifier names a hash the requirement never compared.
        cases.push((
            "call names another hash",
            forge(&valid, |entry| {
                let (_, _, verifier) = bip340_sequence(entry);
                entry.blocks[0].operations[verifier].operands[hash_position].constant =
                    Some(TypedSemanticConstant::Hash("22".repeat(32)));
            }),
        ));
        // The compared hash is a runtime value, not a program identity.
        cases.push((
            "requirement compares a runtime hash",
            forge(&valid, |entry| {
                let (_, requirement, _) = bip340_sequence(entry);
                entry.blocks[0].operations[requirement].operands[1] =
                    cellscript_artifact_checker::TypedSemanticOperand { local: Some(0), ty: "hash".into(), constant: None };
            }),
        ));
        // The requirement reads a view other than the sourced dependency.
        cases.push((
            "requirement reads another view",
            forge(&valid, |entry| {
                let (_, requirement, _) = bip340_sequence(entry);
                entry.blocks[0].operations[requirement].operands[0].local = Some(0);
            }),
        ));
        // The sourced dependency differs from the one the call spawns.
        cases.push((
            "source selects another dependency",
            forge(&valid, |entry| {
                let (source, _, _) = bip340_sequence(entry);
                entry.blocks[0].operations[source].operands[0].constant = Some(TypedSemanticConstant::U64("4".into()));
            }),
        ));
        if explicit {
            cases.push((
                "call spawns another dependency",
                forge(&valid, |entry| {
                    let (_, _, verifier) = bip340_sequence(entry);
                    entry.blocks[0].operations[verifier].operands[0].constant = Some(TypedSemanticConstant::U64("4".into()));
                }),
            ));
        }
        // A requirement on a view nobody sourced is rejected by the general
        // source-evidence rule before the verifier binding is examined.
        let source_evidence = "__ckb_require_cell_data_hash: runtime argument 0 has no resolved source evidence";
        for (what, changed) in cases {
            let error = check_bundle_values(
                &changed.artifact,
                &changed.metadata,
                &changed.record,
                &changed.source_map,
                &CheckerBudgets::default(),
            )
            .expect_err(&format!("{what}: explicit={explicit} must be rejected"));
            assert_eq!(error.code, CheckerRejectionCode::V2419TypedSemanticsInvalid, "{what}: explicit={explicit}: {error:?}");
            let expected = if what == "requirement reads another view" { source_evidence } else { "BIP340 verifier call" };
            assert!(error.message.contains(expected), "{what}: explicit={explicit}: {error:?}");
        }
    }
}
