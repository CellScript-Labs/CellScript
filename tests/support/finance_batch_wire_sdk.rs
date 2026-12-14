//! Join the finance encoders, both fixed struct SDKs and the actual reader.
//! Keep these exact-record codecs separate from lazy witness projections.
use super::{check_fields, compile_program, observe, sdk_rows, CompileResult, CompilerDiagnostics, WIRE};
use cellscript::fixed_cell_builder::{decode_fixed_struct_data, encode_fixed_struct_data};
use std::{fs, path::Path, process::Command};

const BASE: &str = "BatchOperationWire";
const MULTI: &str = "MultiBatchOperationWire";

fn generate(root: &Path, name: &str, program: &CompileResult) {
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
