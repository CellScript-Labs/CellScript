//! Differential first failure at each field. Only this fixture assigns
//! distinct signed exits. Finance keeps its original protocol errors.
use super::{
    compile_program, observe_path, sdk_rows, word, CompileResult, CompilerDiagnostics, Outcome, ProtocolFailureIdentity, WIRE,
};
use cellscript::runtime_errors::failure_candidates_for_exit;
use std::{fs, process::Command};

pub(super) const FIELDS: [(&str, usize, usize); 12] = [
    ("kind", 0, 8),
    ("owner", 8, 16),
    ("selector", 16, 24),
    ("recipient", 24, 32),
    ("amount", 32, 40),
    ("bound", 40, 48),
    ("price_limit", 48, 64),
    ("closing_tick", 64, 72),
    ("steps", 72, 80),
    ("gross", 80, 88),
    ("payout", 88, 96),
    ("pool", 96, 104),
];

fn failure(index: usize, short: bool) -> ProtocolFailureIdentity {
    let kind = if short { "Short" } else { "Wrong" };
    ProtocolFailureIdentity {
        module: "batch_fields".into(),
        declaration: "Row".into(),
        variant: format!("{kind}_{}", FIELDS[index].0),
        exit: -1 - 2 * index as i8 - if short { 0 } else { 1 },
    }
}

fn validator(row: &[u8], typed: bool, diagnostics: CompilerDiagnostics) -> CompileResult {
    let multi = row.len() == 104;
    let schema = if multi { "MultiBatchOperationWire" } else { "BatchOperationWire" };
    let mut errors = String::new();
    let mut checks = String::new();
    for (i, (field, start, end)) in FIELDS.into_iter().enumerate() {
        if end > row.len() {
            break;
        }
        let short = failure(i, true);
        let wrong = failure(i, false);
        for error in [&short, &wrong] {
            errors.push_str(&format!("{} = {},\n", error.variant, error.exit));
        }
        let path = if multi && field != "pool" { format!("operation.{field}") } else { field.into() };
        let fits = if typed { format!("wire::fits_at::<{schema}>(size, 3).{path}") } else { format!("size >= {}", 3 + end) };
        let at = 3 + start;
        let read = if typed {
            format!("witness::view_at::<{schema}>(tape, 3).{path}")
        } else if field == "price_limit" {
            "(witness::u64_le(tape, 51) as u128) + (witness::u64_le(tape, 59) as u128) * 18446744073709551616".into()
        } else {
            format!("witness::u64_le(tape, {at})")
        };
        let expected = if field == "price_limit" {
            u128::from_le_bytes(row[start..end].try_into().unwrap())
        } else {
            u128::from(word(row, start))
        };
        checks.push_str(&format!(
            "require {fits} else Row::{};\nrequire ({read}) == {expected} else Row::{};\n",
            short.variant, wrong.variant
        ));
    }
    compile_program(
        &format!(
            "module batch_fields;
         error Row {{ {errors} }}
         {WIRE}
         pub action verify() {{
             let tape = source::input(0);
             let size = witness::size(tape);
             {checks}
         }}"
        ),
        diagnostics,
    )
}

#[test]
fn projected_field_errors_match_the_executed_handwritten_failure_site() {
    for row in sdk_rows() {
        let offsets: Vec<_> = (3..3 + row.len() as u64).step_by(8).collect();
        for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let manual = validator(&row, false, diagnostics);
            let typed = validator(&row, true, diagnostics);
            let catalog = manual.metadata.typed_semantics.failure_abi.as_ref().unwrap();
            assert_eq!(typed.metadata.typed_semantics.failure_abi.as_ref(), Some(catalog));
            let compare = |bytes: &[u8], complete: usize, expected: Option<ProtocolFailureIdentity>| {
                let status = expected.as_ref().map_or(0, |error| error.exit);
                let run = |program| observe_path(program, bytes, &offsets[..complete / 8], Outcome::Returned(status));
                let before = run(&manual);
                let after = run(&typed);
                assert_eq!(before.reads.protocol_exit, expected);
                assert_eq!(after.reads, before.reads);
                super::compare_business(&before, &after, diagnostics);
            };
            compare(&row, row.len(), None);
            for (i, (_, start, end)) in FIELDS.into_iter().enumerate() {
                if end > row.len() {
                    break;
                }
                // Incomplete price must fail the explicit extent guard before
                // reading even its available low limb.
                compare(&row[..end - 1], start, Some(failure(i, true)));
                // The field is complete and wrong, but the following field
                // is absent. Its later short error must never take priority.
                let mut changed = row[..end].to_vec();
                changed[end - 1] ^= 0x80;
                compare(&changed, end, Some(failure(i, false)));
            }
        }
    }
}

#[test]
fn a_short_raw_read_and_a_protocol_failure_can_share_the_same_signed_exit() {
    let source = format!(
        "module batch_amount;
         error Amount {{ Zero = 1, TooSmall = -128, TooLarge = 127, }}
         {WIRE}
         pub action verify() {{
             let tape = source::input(0);
             let amount = witness::view_at::<MultiBatchOperationWire>(tape, 3).operation.amount;
             require amount != 0 else Amount::Zero;
             require amount >= 2 else Amount::TooSmall;
             require amount <= 100 else Amount::TooLarge;
         }}"
    );
    let program = compile_program(&source, CompilerDiagnostics::default());
    let candidates = |exit| failure_candidates_for_exit(&program.metadata, exit);
    let ambiguous = candidates(1).unwrap();
    assert_eq!(ambiguous.runtime.unwrap().name, "syscall-failed");
    assert_eq!(ambiguous.protocol.unwrap().variant, "Zero");
    assert_eq!(candidates(0), None);
    let unknown = candidates(-1).unwrap();
    assert_eq!((unknown.runtime, unknown.protocol), (None, None));
    let short = observe_path(&program, &[0; 39], &[], Outcome::ShortWord(35));
    assert_eq!(short.reads.termination, Some((1, Some(35))));
    assert_eq!(short.reads.protocol_exit, None);
    for (value, code, variant) in [(0u64, 1i8, "Zero"), (1, -128, "TooSmall"), (101, 127, "TooLarge"), (2, 0, "")] {
        let mut row = [0u8; 40];
        row[32..].copy_from_slice(&value.to_le_bytes());
        let path = observe_path(&program, &row, &[35], Outcome::Returned(code));
        assert_eq!(path.reads.termination, Some((code, None)));
        let expected = candidates(code).and_then(|item| item.protocol);
        assert_eq!(path.reads.protocol_exit.as_ref(), expected);
        assert_eq!(expected.map_or("", |item| item.variant.as_str()), variant);
    }

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    super::sdk::generate(root, "amount", &program);
    fs::write(root.join("amount.mjs"), include_str!("finance_batch_wire_failures.mjs")).unwrap();
    let output = Command::new("node").args(["--experimental-strip-types", "amount.mjs"]).current_dir(root).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
