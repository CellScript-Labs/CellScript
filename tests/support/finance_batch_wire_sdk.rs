//! Join the finance encoders, both fixed struct SDKs and the actual reader.
//! Keep these exact-record codecs separate from lazy witness projections.
use super::{
    check_fields, compile_program, failures::FIELDS, observe, sdk_rows, swap_tapes, CompileResult, CompilerDiagnostics, WIRE,
};
use cellscript::fixed_cell_builder::{decode_fixed_struct_data, encode_fixed_struct_data, fixed_struct_projection};
use cellscript::witness_payload::{WitnessBytesOwner, WitnessBytesViewType};
use std::{fs, path::Path, process::Command};

const BASE: &str = "BatchOperationWire";
const MULTI: &str = "MultiBatchOperationWire";

fn project_swap(program: &CompileResult, tape: &[u8], base: usize, width: usize) {
    let ty = if width == 104 { MULTI } else { BASE };
    let check = |path: &[&str], start: usize, end: usize| {
        let projection = fixed_struct_projection(&program.metadata, ty, path).unwrap();
        assert_eq!((projection.offset(), projection.width()), (start, end - start));
        let expected = &tape[base + start..base + end];
        let view = WitnessBytesViewType { owner: WitnessBytesOwner::Raw, maximum: tape.len() as u64 };
        let witnesses = [&[][..], &[][..], tape];
        let field = projection.read_witness(&witnesses, 2, view, base).unwrap();
        assert_eq!((field.slot, field.offset), (2, base + start));
        assert_eq!((field.payload_offset, field.payload_length), (0, tape.len()));
        assert_eq!(field.bytes, expected);
        assert_eq!(field.bytes.as_ptr(), expected.as_ptr());
        for available in 0..=width {
            let prefix = &tape[..base + available];
            assert_eq!(projection.read(prefix, base).unwrap(), (available >= end).then_some(expected), "{ty} {path:?} {available}");
        }
        let selected = projection.read(tape, base).unwrap().unwrap();
        assert_eq!(selected, expected);
        assert_eq!(selected.as_ptr(), expected.as_ptr());
        assert_eq!(projection.read(tape, usize::MAX).unwrap(), None);
    };
    for (field, start, end) in FIELDS {
        if end > width {
            assert!(fixed_struct_projection(&program.metadata, ty, &[field]).is_err());
        } else if ty == MULTI && field != "pool" {
            check(&["operation", field], start, end);
        } else {
            check(&[field], start, end);
        }
    }
    if ty == MULTI {
        check(&["operation"], 0, 96);
    }
}

pub(super) fn generate(root: &Path, name: &str, program: &CompileResult) {
    let file = root.join(format!("{name}.meta.json"));
    fs::write(&file, serde_json::to_vec(&program.metadata).unwrap()).unwrap();
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--metadata"])
        .arg(file)
        .arg("--output")
        .arg(root.join(name))
        .output()
        .unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
}

#[test]
fn named_widths_and_literals_generate_identical_batch_codecs_and_machine_reads() {
    let [ordered, multi] = sdk_rows();
    let mut body = String::from(
        "require encoded_size::<BothRows>() == 200;
         let tape = source::input(0);
         let first = witness::decode_at::<BatchOperationWire>(tape, 3);
         let second = witness::decode_at::<MultiBatchOperationWire>(tape, 3 + BASE);
         require second.pool == 1;\n",
    );
    check_fields(&mut body, &ordered, "first");
    check_fields(&mut body, &multi, "second.operation");
    let source = format!(
        "module batch_codecs;
         {WIRE}
         struct BothRows has fixed, serializable {{ data: [u8; BASE + EXTENDED], }}
         pub action verify() {{ {body} }}"
    );
    let literal = source
        .replace("encoded_size::<BatchOperationWire>()", "96")
        .replace("encoded_size::<MultiBatchOperationWire>()", "104")
        .replace("[u8; BASE + EXTENDED]", "[u8; 200]");
    let derived = compile_program(&source, CompilerDiagnostics::default());
    let explicit = compile_program(&literal, CompilerDiagnostics::default());
    assert_eq!(derived.artifact_bytes, explicit.artifact_bytes);
    assert_eq!(derived.metadata.interface_hash, explicit.metadata.interface_hash);
    assert_eq!(
        serde_json::to_value(&derived.metadata.molecule_schema_manifest).unwrap(),
        serde_json::to_value(&explicit.metadata.molecule_schema_manifest).unwrap()
    );

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for ((tape, base, width), filename) in swap_tapes().into_iter().zip(["ordered.bin", "multi.bin"]) {
        for program in [&derived, &explicit] {
            project_swap(program, &tape, base, width);
        }
        fs::write(root.join(filename), tape).unwrap();
    }
    for (name, program) in [("derived", &derived), ("literal", &explicit)] {
        let metadata = &program.metadata;
        let base = decode_fixed_struct_data(metadata, BASE, &ordered).unwrap();
        assert_eq!(base["amount"], &ordered[32..40]);
        assert_eq!(base["price_limit"], &ordered[48..64]);
        assert_eq!(encode_fixed_struct_data(metadata, BASE, &base).unwrap(), ordered);
        let extended = decode_fixed_struct_data(metadata, MULTI, &multi).unwrap();
        assert_eq!(extended["operation"], ordered.as_slice());
        assert_eq!(extended["pool"], &1u64.to_le_bytes());
        assert_eq!(encode_fixed_struct_data(metadata, MULTI, &extended).unwrap(), multi);
        assert!(decode_fixed_struct_data(metadata, BASE, &multi).is_err());
        assert!(decode_fixed_struct_data(metadata, MULTI, &ordered).is_err());
        generate(root, name, program);
    }

    let expected = [ordered, multi].concat();
    fs::write(root.join("rows.bin"), &expected).unwrap();
    fs::write(root.join("compare.mjs"), include_str!("finance_batch_wire_sdk.mjs")).unwrap();
    let output = Command::new("node").args(["--experimental-strip-types", "compare.mjs"]).current_dir(root).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout, expected);
    let offsets: Vec<_> = (3..203).step_by(8).collect();
    observe(&derived, &output.stdout, &offsets);
}
