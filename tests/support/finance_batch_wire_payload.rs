//! Compare the same physical witness and amount projection in all three
//! consumers. The other fields are deliberately longer than a Multi row.
use super::{
    ckb_script_runner, compile_at, observe_witness, packed, sdk, swap_tapes, word, Bytes, CellScriptRuntimeError, CompilerDiagnostics,
    Coordinate, Outcome, WordReader,
};
use cellscript::{
    fixed_cell_builder::{fixed_struct_projection, WitnessProjectionError::Reader},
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

// Wrap the original second swap only for this coordinate comparison.
// The extra witness in the actual protocol remains a raw tape.
fn wrapped_swaps(owner: WitnessBytesOwner, start: usize) -> Vec<serde_json::Value> {
    let mut rows = Vec::new();
    for (tape, base, width) in swap_tapes() {
        let (schema, path): (_, &[&str]) =
            if width == 96 { ("BatchOperationWire", &["amount"]) } else { ("MultiBatchOperationWire", &["operation", "amount"]) };
        let maximum = tape.len() as u64;
        let view = WitnessBytesViewType { owner, maximum };
        let reader = WordReader::Bounded { view, start: start as u64 };
        let offset = base + 32;
        let expected = word(&tape, offset);
        let wrapped = |length| witness(owner, Some(Bytes::copy_from_slice(&tape[..length])));
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
        fixture.witnesses = vec![wrapped(tape.len()); 3];
        for (mode, diagnostics) in
            [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()].into_iter().enumerate()
        {
            let compile = |expression: String| {
                let body = format!(
                    "let field = witness::bounded_{}(tape, {maximum});
                     require {expression} == {expected} else Decode::First;",
                    owner.as_str()
                );
                compile_at("", &body, diagnostics, 2, base)
            };
            let control = compile(format!("witness::u64_le(field, {offset})"));
            let typed = compile(format!("witness::view_at::<{schema}>(field, {base}).{}", path.join(".")));
            let amount = fixed_struct_projection(&typed.metadata, schema, path).unwrap();
            assert_eq!(control.artifact_bytes.len(), typed.artifact_bytes.len());
            for length in [offset + 7, offset + 8, tape.len()] {
                fixture.witnesses[2] = wrapped(length);
                let selected = amount.read_witness(&fixture.witnesses, 2, view, base);
                let offsets = [offset as u64];
                let (words, outcome) = if length < offset + 8 {
                    assert!(matches!(selected, Err(Reader(CellScriptRuntimeError::BoundsCheckFailed))));
                    (&offsets[..0], Outcome::RejectedWord(offset as u64, CellScriptRuntimeError::BoundsCheckFailed))
                } else {
                    let field = selected.unwrap();
                    assert_eq!((field.slot, field.view, field.offset), (2, view, start + offset));
                    assert_eq!((field.payload_offset, field.payload_length), (start, length));
                    assert_eq!(field.bytes, expected.to_le_bytes());
                    assert_eq!(field.bytes.as_ptr(), fixture.witnesses[2][start + offset..].as_ptr());
                    (&offsets[..], Outcome::Returned(0))
                };
                let run = |program| {
                    let path = observe_witness(program, &fixture, Coordinate::Input(2), reader, words, outcome);
                    let loads = path.reads.windows.iter().filter(|w| reader.is_payload_load(w.start, w.requested));
                    assert!(loads.map(|w| w.start).eq(words.iter().map(|&word| start as u64 + word)));
                    path
                };
                assert_eq!(run(&control), run(&typed), "{owner:?} {base} {length} {diagnostics}");
                if mode == 0 {
                    rows.push(json!({
                        "owner":owner.as_str(), "schema":schema, "path":path, "start":start, "base":base,
                        "maximum":maximum, "length":length, "witness":fixture.witnesses[2].as_ref(), "amount":expected.to_le_bytes()
                    }));
                }
            }
        }
    }
    rows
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
    let mut wrapped = vec![];
    for (owner, offset) in [(Raw, 0usize), (Lock, 20), (Entry, 136), (OutputType, 252)] {
        let name = owner.as_str();
        wrapped.extend(wrapped_swaps(owner, offset));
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
        assert!(matches!(amount.read_witness(missing, 0, view, usize::MAX), Err(Reader(CellScriptRuntimeError::SyscallFailed))));
        let invalid_view = WitnessBytesViewType { owner, maximum: 65537 };
        assert!(matches!(amount.read_witness(missing, 0, invalid_view, 0), Err(Reader(WitnessBoundExceeded))));
        assert_eq!(bounded_witness(missing, 0, view).unwrap_err(), CellScriptRuntimeError::SyscallFailed);
        assert_eq!(bounded_witness(missing, 0, WitnessBytesViewType { owner, maximum: 65537 }).unwrap_err(), WitnessBoundExceeded);
        let empty = [witness(owner, Some(Bytes::new()))];
        let present = bounded_witness(&empty, 0, WitnessBytesViewType { owner, maximum: 0 }).unwrap();
        assert_eq!((present.offset, present.bytes.len()), (offset, 0));
        let mut compare = |bytes: Bytes, expected: Result<Bytes, CellScriptRuntimeError>| {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 1);
            fixture.witnesses = vec![decoy.clone(), bytes.clone()];
            let selected = bounded_witness(&fixture.witnesses, 1, view);
            let projected = amount.read_witness(&fixture.witnesses, 1, view, 0);
            let (outcome, exit) = match expected {
                Err(error) => {
                    assert_eq!(selected.unwrap_err(), error);
                    assert!(matches!(projected, Err(Reader(code)) if code == error));
                    assert!(
                        matches!(amount.read_witness(&fixture.witnesses, 1, view, usize::MAX), Err(Reader(code)) if code == error)
                    );
                    (json!({"error":error.name()}), error.code() as i64)
                }
                Ok(expected) => {
                    let field = selected.unwrap();
                    assert_eq!((field.slot, field.view, field.offset), (1, view, offset));
                    assert_eq!(field.bytes, expected.as_ref());
                    assert_eq!(field.bytes.as_ptr(), fixture.witnesses[1][offset..].as_ptr());
                    let value = amount.read(field.bytes, 0).unwrap();
                    assert_eq!(value, expected.get(32..40));
                    if let Some(bytes) = value {
                        let located = projected.unwrap();
                        assert_eq!((located.slot, located.view, located.offset), (1, view, offset + 32));
                        assert_eq!((located.payload_offset, located.payload_length), (offset, expected.len()));
                        assert_eq!(located.bytes, bytes);
                        assert_eq!(located.bytes.as_ptr(), fixture.witnesses[1][offset + 32..].as_ptr());
                    } else {
                        assert!(matches!(projected, Err(Reader(BoundsCheckFailed))));
                    }
                    assert!(matches!(amount.read_witness(&fixture.witnesses, 1, view, usize::MAX), Err(Reader(BoundsCheckFailed))));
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
    fs::write(root.join("wrapped.json"), serde_json::to_vec(&wrapped).unwrap()).unwrap();
    fs::write(root.join("cases.json"), serde_json::to_vec(&cases).unwrap()).unwrap();
    fs::write(root.join("payload.mjs"), include_str!("finance_batch_wire_payload.mjs")).unwrap();
    let result = Command::new("node").args(["--experimental-strip-types", "payload.mjs"]).current_dir(root).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}
