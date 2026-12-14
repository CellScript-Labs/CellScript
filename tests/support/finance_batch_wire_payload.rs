//! Compare the same physical witness and amount projection in all three
//! consumers. The other fields are deliberately longer than a Multi row.
use super::{ckb_script_runner, compile_at, packed, sdk, Bytes, CellScriptRuntimeError, CompilerDiagnostics};
use cellscript::{
    fixed_cell_builder::fixed_struct_projection,
    witness_payload::{bounded_witness, WitnessBytesOwner, WitnessBytesViewType},
};
use ckb_testtool::ckb_types::prelude::*;
use serde_json::json;
use std::{fs, process::Command};

fn witness(owner: WitnessBytesOwner, payload: Option<Bytes>) -> Bytes {
    if owner == WitnessBytesOwner::Raw {
        return payload.unwrap();
    }
    let field = |kind| if owner == kind { payload.clone() } else { Some(Bytes::from(vec![0xa5; 112])) };
    packed::WitnessArgs::new_builder()
        .lock(field(WitnessBytesOwner::Lock).pack())
        .input_type(field(WitnessBytesOwner::Entry).pack())
        .output_type(field(WitnessBytesOwner::OutputType).pack())
        .build()
        .as_bytes()
}

#[test]
fn sdk_and_vm_keep_physical_witness_owners_separate_before_batch_field_access() {
    use CellScriptRuntimeError::{
        BoundsCheckFailed, WitnessBoundExceeded, WitnessFieldAbsent, WitnessFieldTruncated, WitnessMalformed,
    };
    use WitnessBytesOwner::{Entry, Lock, OutputType, Raw};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut cases = vec![];
    for (owner, offset) in [(Raw, 0usize), (Lock, 20), (Entry, 136), (OutputType, 252)] {
        let name = owner.as_str();
        let body = format!(
            "let field = witness::bounded_{name}(tape, EXTENDED);
             let amount = witness::view_at::<MultiBatchOperationWire>(field, 0).operation.amount;
             require amount == 23 else Decode::First;
             require wire::fits_at::<MultiBatchOperationWire>(field.size, 0) else Decode::Short;"
        );
        let programs = [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()]
            .map(|diagnostics| compile_at("", &body, diagnostics, 1, 0));
        sdk::generate(root, name, &programs[0]);
        let amount = fixed_struct_projection(&programs[0].metadata, "MultiBatchOperationWire", &["operation", "amount"]).unwrap();
        let view = WitnessBytesViewType { owner, maximum: 104 };
        let payload = |len: usize, value: u8| {
            let mut bytes = vec![0; len];
            if len > 32 {
                bytes[32] = value;
            }
            Bytes::from(bytes)
        };
        let decoy = witness(owner, Some(payload(104, 23)));
        let missing: &[Bytes] = &[];
        assert_eq!(bounded_witness(missing, 0, view).unwrap_err(), CellScriptRuntimeError::SyscallFailed);
        assert_eq!(bounded_witness(missing, 0, WitnessBytesViewType { owner, maximum: 65537 }).unwrap_err(), WitnessBoundExceeded);
        let empty = [witness(owner, Some(Bytes::new()))];
        let present = bounded_witness(&empty, 0, WitnessBytesViewType { owner, maximum: 0 }).unwrap();
        assert_eq!((present.offset, present.bytes.len()), (offset, 0));
        let mut compare = |bytes: Bytes, expected: Result<Bytes, CellScriptRuntimeError>| {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
            fixture.witnesses = vec![decoy.clone(), bytes.clone()];
            let selected = bounded_witness(&fixture.witnesses, 1, view);
            let (outcome, exit) = match expected {
                Err(error) => {
                    assert_eq!(selected.unwrap_err(), error);
                    (json!({"error":error.name()}), error.code() as i64)
                }
                Ok(expected) => {
                    let field = selected.unwrap();
                    assert_eq!((field.slot, field.view, field.offset), (1, view, offset));
                    assert_eq!(field.bytes, expected.as_ref());
                    assert_eq!(field.bytes.as_ptr(), fixture.witnesses[1][offset..].as_ptr());
                    let value = amount.read(field.bytes, 0).unwrap();
                    assert_eq!(value, expected.get(32..40));
                    let exit = match value {
                        None => BoundsCheckFailed.code() as i64,
                        Some(bytes) if bytes != 23u64.to_le_bytes() => 112,
                        Some(_) if field.bytes.len() < 104 => 111,
                        Some(_) => 0,
                    };
                    (json!({"offset":offset, "payload":field.bytes, "amount":value}), exit)
                }
            };
            for program in &programs {
                let actual = ckb_script_runner::execute_cellscript_script(&program.artifact_bytes, &fixture);
                assert_eq!(actual.exit_code, exit, "{name} {outcome}");
            }
            cases.push(json!({"owner":name, "witness":bytes.as_ref(), "outcome":outcome, "exit":exit}));
        };
        for (len, value) in [(0, 0), (39, 23), (40, 24), (40, 23), (96, 23), (103, 23), (104, 23), (105, 23)] {
            let field = payload(len, value);
            compare(witness(owner, Some(field.clone())), if len > 104 { Err(WitnessBoundExceeded) } else { Ok(field) });
        }
        if owner != Raw {
            compare(witness(owner, None), Err(WitnessFieldAbsent));
            compare(Bytes::from(vec![0; 15]), Err(WitnessMalformed));
            let mut table = decoy.to_vec();
            let past = (table.len() as u32 + 1).to_le_bytes();
            table[12..16].copy_from_slice(&past);
            compare(Bytes::from(table), Err(WitnessFieldTruncated));
            let mut invalid = witness(owner, Some(payload(105, 23))).to_vec();
            invalid[offset - 4] ^= 1;
            compare(Bytes::from(invalid), Err(WitnessMalformed));
            // Sibling length words do not participate in resolving this owner.
            let mut sibling = decoy.to_vec();
            let other = if owner == Lock { offset + 104 } else { 16 };
            sibling[other] ^= 1;
            compare(Bytes::from(sibling), Ok(payload(104, 23)));
        }
    }
    fs::write(root.join("cases.json"), serde_json::to_vec(&cases).unwrap()).unwrap();
    fs::write(root.join("payload.mjs"), include_str!("finance_batch_wire_payload.mjs")).unwrap();
    let result = Command::new("node").args(["--experimental-strip-types", "payload.mjs"]).current_dir(root).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}
