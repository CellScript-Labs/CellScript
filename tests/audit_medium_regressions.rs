//! Regressions for the medium-severity audit findings in the type checker, the
//! metadata obligations and the scalar codegen.
use cellscript::{compile_metadata, runtime_errors::CellScriptRuntimeError, strip_vm_abi_trailer, CompileOptions, EntryWitnessArg};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

fn elf(source: &str, diagnostics: cellscript::CompilerDiagnostics) -> cellscript::CompileResult {
    cellscript::compile(
        source,
        CompileOptions { diagnostics, target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
    )
    .unwrap_or_else(|error| panic!("must compile: {error}\n{source}"))
}

fn run(compiled: &cellscript::CompileResult, args: &[EntryWitnessArg]) -> i64 {
    let payload = compiled.metadata.actions[0].entry_witness_args(args).expect("entry witness");
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
    ckb_script_runner::execute_cellscript_script(strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture).exit_code
}

/// [MED-02] A loop reads each range bound as a `u64` limit without a cast.
#[test]
fn range_bounds_are_unsigned_integers_of_at_most_64_bits() {
    let check = |body: &str| {
        compile_metadata(
            &format!("module ranges;\npub action run(witness n: u64, witness hash: Hash) -> u64 {{\n{body}\nreturn 0;\n}}"),
            cellscript::CURRENT_EDITION,
            None,
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
    };
    for (body, bound) in [
        ("let low = 0 as i32;\nlet high = 5 as i32;\nfor i in low..high { require i < 9; }", "i32"),
        ("let low = 0 as u128;\nlet high = 5 as u128;\nfor i in low..high { require i < 9; }", "u128"),
        ("let flag = true;\nfor i in flag..n { require i < 9; }", "bool"),
        ("for i in hash..n { require i < 9; }", "Hash"),
        ("for i in 0..hash { require i < 9; }", "Hash"),
    ] {
        let error = check(body).expect_err("a range bound of another type must not reach a u64 loop limit");
        assert!(error.contains("range bounds must be unsigned integers of at most 64 bits"), "{bound}: {error}");
        assert!(error.contains(&format!("got {bound}")), "{error}");
    }
    for body in [
        "for i in 0..n { require i < n + 1; }",
        "let low = 0 as u8;\nlet high = 10 as u8;\nfor i in low..high { require i < 11; }",
        "let low = 0 as u32;\nlet high = 10 as u32;\nfor i in low..high { require i < 11; }",
        "let low = 0 as u64;\nlet high = 10 as u64;\nfor i in low..high { require i < 11; }",
    ] {
        check(body).unwrap_or_else(|error| panic!("{body}: {error}"));
    }
}

/// [MED-04] A quantity burn emits no output-absence scan: its obligation
/// cannot be certified as checked by the runtime.
#[test]
fn a_quantity_burn_is_not_certified_as_a_checked_output_scan() {
    let source = "module quantity_boundary; pub resource Token has store,consume,burn { amount:u64, } pub action burn(input token:Token) { burn_amount(token,field=amount); }";
    let metadata = compile_metadata(source, cellscript::CURRENT_EDITION, None).unwrap();
    let scans: Vec<_> = metadata
        .runtime
        .verifier_obligations
        .iter()
        .filter(|obligation| obligation.feature.starts_with("destroy-output-scan:"))
        .collect();
    assert!(!scans.is_empty(), "{:?}", metadata.runtime.verifier_obligations);
    for scan in scans {
        assert_eq!(scan.status, "runtime-required", "{scan:?}");
        assert!(scan.detail.contains("quantity-burn=fail-closed"), "{scan:?}");
        assert!(!scan.detail.contains("checked-runtime"), "{scan:?}");
    }
    for obligation in &metadata.runtime.transaction_runtime_input_requirements {
        for (feature, status) in [("destroy-output-absence", "runtime-required"), ("destroy-output-scan", "runtime-required")] {
            if obligation.feature == feature {
                assert_eq!(obligation.status, status, "{obligation:?}");
            }
        }
    }

    // The object destruction keeps the scan the lowering really emits.
    let retired = compile_metadata(
        &source.replace("burn_amount(token,field=amount)", "destroy_singleton_type(token)"),
        cellscript::CURRENT_EDITION,
        None,
    )
    .unwrap();
    let scan = retired
        .runtime
        .verifier_obligations
        .iter()
        .find(|obligation| obligation.feature.starts_with("destroy-output-scan:"))
        .expect("the object destruction still scans");
    assert_eq!(scan.status, "checked-runtime", "{scan:?}");
}

/// [MED-03] An arm that tests the payload of a variant reads that payload only
/// once the runtime tag has selected the variant: an arm for `Large` must not
/// read a payload when the value is `Small`.
#[test]
fn a_match_arm_reads_a_variant_payload_only_after_its_tag_matched() {
    let source = "module match_guard;\npub enum Slot { Large(Hash, u64), Small(u64), Empty }\npub action run(witness choice: u64) -> u64 {\nlet slot: Slot = if choice == 0 { Slot::Large(Hash::zero(), 7) } else if choice == 1 { Slot::Small(7) } else if choice == 2 { Slot::Empty } else if choice == 3 { Slot::Small(8) } else { Slot::Large(Hash::zero(), 8) };\nreturn match slot {\nSlot::Large(_, 7) | Slot::Small(7) => 1,\nSlot::Empty => 3,\n_ => 4,\n};\n}";
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let compiled = elf(source, diagnostics);
        for (choice, expected) in [(0, 1), (1, 1), (2, 3), (3, 4), (4, 4)] {
            assert_eq!(run(&compiled, &[EntryWitnessArg::U64(choice)]), expected, "{diagnostics}: choice {choice}");
        }

        // Every payload projection lives in a block of its own that is entered
        // only from the tag test, so it is never evaluated before the tag.
        let record = compiled.verified_lowering_record.as_ref().expect("verified lowering record");
        let entry = record.typed_semantics.entries.iter().find(|entry| entry.name == "run").expect("the run entry");
        let mut projections = 0;
        for block in &entry.blocks {
            if !block.operations.iter().any(|operation| operation.opcode == "enum-payload") {
                continue;
            }
            projections += 1;
            let opcodes: Vec<_> = block.operations.iter().map(|operation| operation.opcode.as_str()).collect();
            assert!(!opcodes.contains(&"enum-tag"), "a payload is read together with its tag: {opcodes:?}");
            let predecessors: Vec<_> = entry.blocks.iter().filter(|candidate| candidate.successors.contains(&block.id)).collect();
            assert_eq!(predecessors.len(), 1, "a payload block has the one tag test as its predecessor");
            assert!(predecessors[0].operations.iter().any(|operation| operation.opcode == "enum-tag"), "{predecessors:?}");
        }
        assert!(projections >= 2, "both tested variants project their payload: {projections}");
    }
}

/// [MED-12] A checker report names the compile metadata it checked, and
/// metadata that names an object key twice is refused: two readers would not
/// agree on which value the key carries.
#[test]
fn a_checker_report_names_the_metadata_it_checked() {
    use cellscript_artifact_checker::{canonical_bytes, canonical_hash, check_bundle, check_bundle_values, CHECKED_METADATA_DOMAIN};
    let compiled = elf("module bound;\npub action run() -> u64 { return 0; }", cellscript::CompilerDiagnostics::default());
    let record = compiled.verified_lowering_record.as_ref().unwrap();
    let source_map = compiled.source_artifact_map.as_ref().unwrap();
    let budgets = cellscript_artifact_checker::CheckerBudgets::default();
    let from_values =
        |metadata: &serde_json::Value| check_bundle_values(&compiled.artifact_bytes, metadata, record, source_map, &budgets);
    let record_bytes = canonical_bytes(record).unwrap();
    let source_map_bytes = canonical_bytes(source_map).unwrap();
    let from_bytes = |metadata: &[u8]| check_bundle(&compiled.artifact_bytes, metadata, &record_bytes, &source_map_bytes, &budgets);

    let metadata = serde_json::to_value(&compiled.metadata).unwrap();
    let report = from_values(&metadata).unwrap();
    assert_eq!(report.metadata_hash, canonical_hash(CHECKED_METADATA_DOMAIN, &metadata).unwrap());
    // The same metadata read from its pretty-printed file is the same metadata.
    let pretty = serde_json::to_vec_pretty(&compiled.metadata).unwrap();
    assert_eq!(from_bytes(&pretty).unwrap(), report);
    let parsed: serde_json::Value = serde_json::from_slice(&pretty).unwrap();
    assert_eq!(from_values(&parsed).unwrap().metadata_hash, report.metadata_hash);

    // Content the checker does not inspect is bound as well: another file is
    // another metadata, whatever the checked fields say.
    let mut other = pretty.clone();
    other.splice(1..1, br#""not_inspected_by_the_checker": 1,"#.iter().copied());
    let other_report = from_bytes(&other).unwrap();
    assert_ne!(other_report.metadata_hash, report.metadata_hash);

    // A repeated key is refused before any of the metadata is checked.
    let text = String::from_utf8(pretty).unwrap();
    let first_member = text[2..].find('\n').map(|end| end + 3).unwrap();
    let mut repeated = text.clone();
    repeated.insert_str(first_member, &format!("\n{}", &text[2..first_member]));
    assert!(
        repeated.starts_with(&format!("{}\n{}", &text[..first_member], &text[2..first_member])),
        "the first member is named twice"
    );
    let error = from_bytes(repeated.as_bytes()).err().unwrap_or_else(|| panic!("accepted {repeated}"));
    assert_eq!(error.code, cellscript_artifact_checker::CheckerRejectionCode::V2402NonCanonicalJson);
    assert!(error.message.contains("repeats the key"), "{error:?}");
}

/// [MED-06] Negation of an unsigned value is checked on every width: zero is
/// the only value with a result, and nothing wraps into its complement.
#[test]
fn unsigned_negation_fails_closed_on_every_width() {
    let plain = "module negation;\npub action inspect(witness wide: u64, witness narrow: u32, witness byte: u8, witness constant: bool) -> u64 {\nlet a: u64 = -wide;\nlet b: u32 = -narrow;\nlet c: u8 = -byte;\nlet zero = 0 as u64;\nlet d: u64 = -zero;\nlet e: usize = -(0 as usize);\nrequire a == zero && b == 0 && c == 0 && d == zero && e == 0;\nif constant { let f: u64 = -(1 as u64); require f == zero; }\nreturn 0;\n}";
    // The same negation inside an entry whose body the independent checker
    // binds instruction by instruction.
    let view = "module negation_view;\npub action inspect(witness value: u64) -> u64 {\nlet input = source::input(0);\nrequire ckb::cell_capacity(input) > 0;\nlet negated: u64 = -value;\nrequire negated == 0;\nreturn 0;\n}";
    let failed = CellScriptRuntimeError::AggregateAmountMismatch.code() as i64;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let plain = elf(plain, diagnostics);
        let zero = [EntryWitnessArg::U64(0), EntryWitnessArg::U32(0), EntryWitnessArg::U8(0), EntryWitnessArg::Bool(false)];
        assert_eq!(run(&plain, &zero), 0, "{diagnostics}: zero negates to zero on every width");
        // A literal operand keeps its failure too: it is not folded to the complement.
        let literal = [EntryWitnessArg::U64(0), EntryWitnessArg::U32(0), EntryWitnessArg::U8(0), EntryWitnessArg::Bool(true)];
        assert_eq!(run(&plain, &literal), failed, "{diagnostics}: -(1 as u64)");
        for value in [1_u64, 0xffff_ffff, 0x1_0000_0000, u64::MAX] {
            let args = [EntryWitnessArg::U64(value), EntryWitnessArg::U32(0), EntryWitnessArg::U8(0), EntryWitnessArg::Bool(false)];
            assert_eq!(run(&plain, &args), failed, "{diagnostics}: -({value} as u64)");
        }
        for value in [1_u32, u32::MAX] {
            let args = [EntryWitnessArg::U64(0), EntryWitnessArg::U32(value), EntryWitnessArg::U8(0), EntryWitnessArg::Bool(false)];
            assert_eq!(run(&plain, &args), failed, "{diagnostics}: -({value} as u32)");
        }
        for value in [1_u8, u8::MAX] {
            let args = [EntryWitnessArg::U64(0), EntryWitnessArg::U32(0), EntryWitnessArg::U8(value), EntryWitnessArg::Bool(false)];
            assert_eq!(run(&plain, &args), failed, "{diagnostics}: -({value} as u8)");
        }

        let view = elf(view, diagnostics);
        assert_eq!(run(&view, &[EntryWitnessArg::U64(0)]), 0, "{diagnostics}: zero negates to zero inside a view entry");
        assert_eq!(run(&view, &[EntryWitnessArg::U64(7)]), failed, "{diagnostics}: 7 negated inside a view entry");
    }
}
