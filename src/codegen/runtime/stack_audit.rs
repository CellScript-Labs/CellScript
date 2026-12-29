//! Generate the complete runtime/stdlib surface, not only helpers reached by
//! today's source fixtures, and inspect actual decoded machine instructions.
use super::*;
mod return_registers;

#[cfg(feature = "vm-runner")]
mod spawn_vm;

fn runtime_inventory(diagnostics: crate::CompilerDiagnostics) -> (Vec<String>, MachineLayoutEvidence) {
    let names = cellscript_artifact_checker::runtime_contract::RuntimeHelper::ALL
        .iter()
        .map(|helper| helper.symbol().to_string())
        .collect::<BTreeSet<_>>();
    let ir = IrModule {
        name: "stack_inventory".into(),
        items: vec![],
        entry_selection: Default::default(),
        external_type_defs: vec![],
        external_callable_abis: vec![],
        enum_fixed_sizes: Default::default(),
        enum_layouts: Default::default(),
        generic_contracts: Default::default(),
        source_type_origins: Default::default(),
        nominal_identities: Default::default(),
        source_callable_targets: Default::default(),
    };
    let mut generator = CodeGenerator::new(CodegenOptions { diagnostics, ..Default::default() });
    generator.emit_section(".text");
    generator.emit_global("stack_inventory");
    generator.emit_label("stack_inventory");
    generator.emit("ret");
    generator.generate_runtime_support(&ir);
    generator.emit_runtime_table_layout_guard();
    generator.emit_runtime_cell_membership();
    generator.emit_runtime_u128_div_rem();
    generator.emit_runtime_helpers(&names);
    for (name, field) in [
        ("__env_current_timepoint", 1),
        ("__ckb_header_epoch_number", 1),
        ("__ckb_header_epoch_start_block_number", 2),
        ("__ckb_header_epoch_length", 3),
    ] {
        generator.emit_runtime_header_field_u64(name, "epoch", field, true, "");
    }
    for (name, field) in
        [("__ckb_header_dep_epoch_number", 1), ("__ckb_header_dep_epoch_start_block_number", 2), ("__ckb_header_dep_epoch_length", 3)]
    {
        generator.emit_runtime_header_dep_field_u64(name, "epoch", field, true, "");
    }
    for (name, offset) in [("__ckb_header_dep_block_number", 16), ("__ckb_header_dep_timestamp_millis", 8)] {
        generator.emit_runtime_header_dep_full_u64(name, "header", offset, true, "");
    }
    generator.emit_runtime_input_field_u64("__ckb_input_since", "since", CKB_INPUT_FIELD_SINCE, true, "");
    generator.emit_process_failure_helper();
    // Stdlib has an alternate __env_current_timepoint implementation. Rename
    // its complete internal namespace only in this inventory so both bodies
    // can be decoded together without silently dropping either implementation.
    generator.assembly.extend(crate::stdlib::StdLib::generate_assembly().replace("__", "__stdlib_").lines().map(str::to_string));
    generator
        .assembly
        .extend(crate::stdlib::collections::Collections::generate_assembly().replace("__", "__stdlib_").lines().map(str::to_string));
    assert!(generator.emission_error.is_none(), "{:?}", generator.emission_error);
    let evidence = assembler::machine_layout_evidence(&generator.assembly, &generator.entry_frame_sizes, &ir).unwrap();
    let missing = cellscript_artifact_checker::runtime_contract::RuntimeHelper::ALL
        .iter()
        .filter(|helper| helper.has_standalone_symbol() && !evidence.symbols.contains_key(helper.symbol()))
        .collect::<Vec<_>>();
    assert!(missing.is_empty(), "registered runtime helpers have no emitted implementation: {missing:?}");
    (generator.assembly, evidence)
}

#[test]
fn all_runtime_and_stdlib_machine_frames_are_aligned_and_restored() {
    for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
        let (assembly, evidence) = runtime_inventory(diagnostics);
        let artifact = assembler::assemble_generated_elf(&assembly).unwrap();
        let elf = cellscript_artifact_checker::parse_elf(&artifact, 1_000_000).unwrap();
        let mut problems = Vec::new();
        let mut owners = BTreeMap::new();
        for (name, address) in &evidence.symbols {
            if (evidence.globals.contains(name) || name.starts_with("__"))
                && (evidence.text_start..evidence.text_end).contains(address)
            {
                owners.insert(*address, name.as_str());
            }
        }
        for adjustment in &elf.stack_adjustments {
            if adjustment.delta % 16 != 0 {
                let owner = owners.range(..=adjustment.address).next_back().unwrap().1;
                problems.push(format!("{owner}: unaligned adjustment {} at {:#x}", adjustment.delta, adjustment.address));
            }
        }
        let by_start = evidence.blocks.iter().map(|block| (block.start, block.index)).collect::<BTreeMap<_, _>>();
        let mut incoming = BTreeMap::new();
        let mut pending = owners.keys().filter_map(|address| by_start.get(address).map(|index| (*index, 0i64))).collect::<Vec<_>>();
        let abort = evidence.symbols.get("__cellscript_abort").copied();
        while let Some((index, mut delta)) = pending.pop() {
            let block = &evidence.blocks[index];
            if abort == Some(block.start) {
                continue; // independently recognized nonreturning EXIT sink
            }
            if let Some(previous) = incoming.insert(index, delta) {
                if previous != delta {
                    problems.push(format!("{:?}: inconsistent incoming stack depths {previous}/{delta}", block.label));
                }
                continue;
            }
            for instruction in elf.instructions.iter().filter(|instruction| (block.start..block.end).contains(&instruction.address)) {
                if let Some(adjustment) = elf.stack_adjustments.iter().find(|site| site.address == instruction.address) {
                    delta += adjustment.delta;
                    if delta > 0 {
                        problems.push(format!("{:?}: stack restored beyond entry", block.label));
                    }
                }
                let word = instruction.word;
                let opcode = word & 0x7f;
                if matches!(opcode, 3 | 0x23) && word >> 15 & 31 == 2 {
                    let immediate = if opcode == 3 { word >> 20 } else { (word >> 7 & 31) | (word >> 25 << 5) };
                    let offset = i64::from((immediate as i32) << 20 >> 20);
                    let width = 1i64 << (word >> 12 & 3);
                    if offset < 0 || delta + offset + width > 0 {
                        problems.push(format!("{:?}: direct stack access {offset}+{width} exceeds frame {}", block.label, -delta));
                    }
                }
            }
            if block.terminator == MachineTerminatorEvidence::Return && delta != 0 {
                problems.push(format!("{:?}: returning with stack delta {delta}", block.label));
            }
            for edge in evidence.edges.iter().filter(|edge| edge.from == index && edge.kind != MachineEdgeKindEvidence::Call) {
                pending.push((edge.to, delta));
            }
        }
        for adjustment in &elf.stack_adjustments {
            if !evidence
                .blocks
                .iter()
                .any(|block| incoming.contains_key(&block.index) && (block.start..block.end).contains(&adjustment.address))
            {
                let owner = owners.range(..=adjustment.address).next_back().unwrap().1;
                let block = evidence.blocks.iter().find(|block| (block.start..block.end).contains(&adjustment.address)).unwrap();
                problems.push(format!(
                    "{owner}/{:?}: stack adjustment {} at {:#x} escaped the entry/CFG inventory",
                    block.label, adjustment.delta, adjustment.address
                ));
            }
        }
        eprintln!("{diagnostics}: {} runtime/stdlib entries, {} machine stack adjustments", owners.len(), elf.stack_adjustments.len());
        assert!(owners.len() > 150, "inventory unexpectedly lost helpers: {}", owners.len());
        assert!(problems.is_empty(), "{diagnostics} stack inventory:\n{}", problems.join("\n"));
    }
}

#[test]
fn compacted_instance_profiles_only_change_owned_frame_extents() {
    // Independently retain the previously admitted complete-body identities.
    // Restoring only the two SP immediates must reproduce each old identity;
    // updating a profile pin cannot silently bless another instruction change.
    let (assembly, evidence) = runtime_inventory(crate::CompilerDiagnostics::without_optimizations());
    let artifact = assembler::assemble_generated_elf(&assembly).unwrap();
    let elf = cellscript_artifact_checker::parse_elf(&artifact, 1_000_000).unwrap();
    let owners = evidence
        .symbols
        .iter()
        .filter(|(name, address)| name.starts_with("__") && (evidence.text_start..evidence.text_end).contains(address))
        .map(|(name, address)| (*address, name.as_str()))
        .collect::<BTreeMap<_, _>>();
    for (name, old_frame, new_frame, old_hash) in [
        (
            "__ckb_require_instance_script_participant_from_args",
            1808i32,
            1792i32,
            "3ff70996e363e4e171ea23c25f278159fa69a4ef922c4521f4732d5c62a20983",
        ),
        ("__ckb_require_cell_dep_open_script_handle", 992, 976, "d21189ae305942f8153d8198cda764685c29ca352eb0af8ac73c01637c4d4ee4"),
    ] {
        let start = evidence.symbols[name];
        let end = owners.range(start + 1..).next().map_or(evidence.text_end, |(address, _)| *address);
        let instructions =
            elf.instructions.iter().filter(|instruction| (start..end).contains(&instruction.address)).collect::<Vec<_>>();
        let mut current = b"cellscript-instance-runtime-shape-v1\0".to_vec();
        current.extend_from_slice(name.as_bytes());
        current.push(0);
        let mut original = current.clone();
        let mut changes = 0;
        let mut index = 0;
        while index < instructions.len() {
            let instruction = instructions[index];
            let word = instruction.word;
            if word & 0x7f == 0x17 {
                let next = instructions[index + 1];
                assert_eq!(word & 0xfff, (1 << 7) | 0x17);
                assert_eq!(next.word & 0xfffff, (1 << 15) | (1 << 7) | 0x67);
                let displacement = i64::from((word & 0xfffff000) as i32) + i64::from((next.word as i32) >> 20);
                let target = instruction.address.checked_add_signed(displacement).unwrap() & !1;
                let callee = owners[&target];
                for bytes in [&mut original, &mut current] {
                    bytes.push(1);
                    bytes.extend_from_slice(&(callee.len() as u16).to_le_bytes());
                    bytes.extend_from_slice(callee.as_bytes());
                }
                index += 2;
                continue;
            }
            let mut previous = word;
            if word & 0xfffff == (2 << 15) | (2 << 7) | 0x13 {
                let delta = (word as i32) >> 20;
                assert_eq!(delta.abs(), new_frame);
                previous = (word & 0xfffff) | (((delta.signum() * old_frame) as u32 & 0xfff) << 20);
                changes += 1;
            }
            current.push(0);
            current.extend_from_slice(&word.to_le_bytes());
            original.push(0);
            original.extend_from_slice(&previous.to_le_bytes());
            index += 1;
        }
        assert_eq!(changes, 2, "{name}: allocation and restoration only");
        let hash = |bytes: &[u8]| cellscript_artifact_checker::hex_encode(&cellscript_artifact_checker::ckb_blake2b256(bytes));
        assert_eq!(hash(&original), old_hash, "{name}: another machine instruction changed");
        eprintln!("{name}={}", hash(&current));
    }
}

#[test]
fn all_runtime_entries_have_explicit_return_conventions() {
    let (_, evidence) = runtime_inventory(crate::CompilerDiagnostics::without_optimizations());
    let missing = evidence
        .globals
        .iter()
        .filter(|name| name.starts_with("__") && !name.starts_with("__stdlib_") && runtime_contract::return_abi(name).is_none())
        .collect::<Vec<_>>();
    assert!(missing.is_empty(), "missing runtime return contracts: {missing:?}");
}
