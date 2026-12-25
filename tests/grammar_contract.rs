//! Issue #106: source rewriting must preserve checked semantics and failures.

#[path = "support/fixed_action.rs"]
mod fixed_action;
use fixed_action::compile_fixture as compile;

use cellscript::{compile_metadata, fmt, CompileOptions, CURRENT_EDITION};

#[allow(dead_code)]
#[path = "support/ckb_script_runner.rs"]
mod ckb_script_runner;
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};

fn formatted(source: &str) -> String {
    let result = fmt::format_source(source, CURRENT_EDITION, Default::default()).unwrap();
    assert_eq!(result, fmt::format_source(&result, CURRENT_EDITION, Default::default()).unwrap());
    result
}

#[test]
fn token_boundaries_preserve_whitespace_comments_and_formatting() {
    let marked = r#"module project::@nested@::example;
use project::library::@{fact,};
pub struct Pair { value: u64, }
pub fn id<T: fixed_value>(value: T) -> T { value }
pub action main() -> u64 {
    let pair = new@Pair { value: 7, };
    let tuple = (pair.@value,);
    return id::@<u64>(tuple.@0);
}
"#;
    let display = |source: &str| fmt::format_default(&cellscript::frontend::parse(source, CURRENT_EDITION).unwrap()).unwrap();
    let baseline = display(&marked.replace('@', " "));
    for (spacing, comment) in
        [("\n", ""), (" // continuation\n", "// continuation"), (" /* retained\ncomment */ ", "/* retained\ncomment */")]
    {
        let source = marked.replace('@', spacing);
        let output = formatted(&source);
        assert_eq!(baseline, display(&output));
        if !comment.is_empty() {
            assert_eq!(output.matches(comment).count(), marked.matches('@').count());
        }
    }
    for source in ["module project: :example;", "module example; pub action inspect() { let values = 1 . . 2; }"] {
        assert!(cellscript::frontend::parse(source, CURRENT_EDITION).is_err(), "{source}");
    }
}

#[test]
fn named_aggregates_accept_one_trailing_comma() {
    let source = r#"module checks;
pub invariant supply {
    trigger: type_group;
    scope: group;
    reads: group_inputs<Token>.amount, group_outputs<Token>.amount;
    assert_conserved(Token.amount,);
    assert_distinct(group_outputs<Token>.amount,);
    assert_singleton(type_id,);
    assert_delta(Token.amount, 1,);
    assert_sum(group_outputs<Token>.amount,) <= assert_sum(group_inputs<Token>.amount,);
}
"#;
    let actual = cellscript::frontend::parse(&formatted(source), CURRENT_EDITION).unwrap();
    let baseline = cellscript::frontend::parse(&source.replace(",)", ")"), CURRENT_EDITION).unwrap();
    assert_eq!(fmt::format_default(&actual).unwrap(), fmt::format_default(&baseline).unwrap());
    assert!(cellscript::frontend::parse(&source.replace("amount,)", "amount,,)"), CURRENT_EDITION).is_err());
}

#[test]
fn replace_diagnostics_point_to_the_edit_without_cascading() {
    for (clauses, expected_message, marker, highlighted) in [
        ("data = same; lock = same; capcity = same; type_script = same;", "unknown relation treatment", "capcity", "capcity"),
        ("data = same; lock = same; lock = same; type_script = same;", "duplicate `lock`", "lock = same;", "lock"),
        ("data = same; lock = same; type_script = same;", "missing capacity", "} require", ""),
        ("data = same; lock = same\n capacity = same; type_script = same;", "expected `;`", "\n capacity", ""),
    ] {
        let source = format!("module edits; pub action inspect() {{ replace a -> b {{ {clauses} }} require true; }}");
        let diagnostics = cellscript::frontend::parse_diagnostics(&source, CURRENT_EDITION).unwrap_err();
        assert_eq!(diagnostics.len(), 1, "{source}: {diagnostics:?}");
        let error = &diagnostics[0];
        assert!(error.message.contains(expected_message), "{error:?}");
        assert_eq!(error.span.start, source.rfind(marker).unwrap(), "{error:?}");
        assert_eq!(&source[error.span.start..error.span.end], highlighted);
    }
}

#[test]
fn declaration_derived_identity_keeps_omission_through_formatting_and_lsp() {
    let source = include_str!("syntax_combo/authoring/declared-identity.cell");
    let canonical = formatted(source);
    assert!(canonical.contains("// Identity is derived from Note"));
    assert!(!canonical.contains("identity ="));
    assert!(canonical.contains("replace_unique::<Note>()"));
    assert!(canonical.contains("create_unique::<Note>()"));
    let before = compile_metadata(source, CURRENT_EDITION, None).unwrap();
    let after = compile_metadata(&canonical, CURRENT_EDITION, None).unwrap();
    assert_eq!(before.typed_semantics, after.typed_semantics);
    let multiline = source.replace("::<Note>()", "::<Note>(\n        /* derive declared identity */\n    )");
    let formatted_multiline = formatted(&multiline);
    assert_eq!(formatted_multiline.matches("/* derive declared identity */").count(), 2);
    assert_eq!(before.typed_semantics, compile_metadata(&formatted_multiline, CURRENT_EDITION, None).unwrap().typed_semantics);
    let expanded = cellscript::semantic_expansion::render(&before).unwrap();
    assert!(expanded.contains("field:id"), "{expanded}");
    #[cfg(feature = "lsp")]
    {
        let mut server = cellscript::lsp::LspServer::new();
        server.open_document("file:///declared-identity.cell".into(), source.into());
        let diagnostics = server.get_diagnostics("file:///declared-identity.cell");
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let conflict = source.replace("lock = exact(owner);", "identity = none; lock = exact(owner);");
        let ast = cellscript::frontend::parse(&conflict, CURRENT_EDITION).unwrap();
        let diagnostics = cellscript::types::diagnostics(&ast);
        assert_eq!(diagnostics.iter().filter(|error| error.message.contains("fresh rejected")).count(), 1, "{diagnostics:?}");
        server.open_document("file:///identity-conflict.cell".into(), conflict);
        assert_eq!(
            server
                .get_diagnostics("file:///identity-conflict.cell")
                .iter()
                .filter(|error| error.message.contains("fresh rejected"))
                .count(),
            1
        );
    }
}

#[test]
fn match_arm_require_messages_ignore_newlines_and_comments() {
    let source = r#"module match_messages;
pub enum Limit { None, Some(u64), }
pub fn get_limit(enabled: bool) -> Limit {
    if enabled { Limit::Some(100) } else { Limit::None }
}
pub action spend(witness amount: u64, witness enabled: bool) {
    match get_limit(enabled) {
        Limit::Some(value) => { require amount <= value; true },
        Limit::None => { require false, "missing limit"; true },
    }
}
"#;
    let variants = [
        source.to_owned(),
        source.replace("false, \"missing limit\"", "false,\n            \"missing limit\""),
        source.replace(
            "false, \"missing limit\"",
            "false, /* failure text */\n            // retained message\n            \"missing limit\"",
        ),
    ];
    assert_ne!(variants[0], variants[1]);
    assert_ne!(variants[0], variants[2]);
    let mut baseline = None;
    for source in variants {
        let canonical = formatted(&source);
        for marker in ["/* failure text */", "// retained message"] {
            assert_eq!(source.matches(marker).count(), canonical.matches(marker).count());
        }
        for candidate in [&source, &canonical] {
            let result = compile(candidate, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
            result.validate().unwrap();
            if let Some((elf, typed)) = &baseline {
                assert_eq!(&result.artifact_bytes, elf);
                assert_eq!(&result.metadata.typed_semantics, typed);
            } else {
                baseline = Some((result.artifact_bytes.clone(), result.metadata.typed_semantics.clone()));
            }
            for (amount, enabled, success) in [(7, true, true), (101, true, false), (7, false, false), (0, false, false)] {
                let payload = result.metadata.actions[0]
                    .entry_witness_args(&[cellscript::EntryWitnessArg::U64(amount), cellscript::EntryWitnessArg::Bool(enabled)])
                    .unwrap();
                let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
                fixture.current_type_script_input_indices = vec![0];
                fixture.witnesses =
                    vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
                let execution =
                    ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&result.artifact_bytes), &fixture);
                assert_eq!(execution.exit_code == 0, success, "amount={amount}, enabled={enabled}: {execution:?}");
            }
        }
    }
}

#[test]
fn braced_validity_preserves_comments_predicates_and_contextual_field_names() {
    use cellscript::ast::Item;
    let source = r#"module delimited_validity;
pub resource Token has store, create {
    amount: u64,
    validity {
        // This rule belongs to Token.
        require amount > 0, "positive amount";
    }
    owner: u64,
}
pub struct Names {
    validity
        : u64,
}
pub action inspect(witness value: u64) -> u64 { value }
"#;
    let document = cellscript::frontend::parse_document(source, CURRENT_EDITION).unwrap();
    let Item::Resource(token) = &document.ast.items[0] else { panic!("resource") };
    assert_eq!(token.fields.iter().map(|field| field.name.as_str()).collect::<Vec<_>>(), ["amount", "owner"]);
    assert_eq!(token.validity.as_ref().unwrap().predicates.len(), 1);
    let Item::Struct(names) = &document.ast.items[1] else { panic!("struct") };
    assert_eq!(names.fields[0].name, "validity");
    assert!(names.validity.is_none());
    let canonical = formatted(source);
    assert!(canonical.contains("// This rule belongs to Token."));
    let before = compile_metadata(source, CURRENT_EDITION, None).unwrap();
    let after = compile_metadata(&canonical, CURRENT_EDITION, None).unwrap();
    assert_eq!(before.typed_semantics, after.typed_semantics);
    assert!(canonical.contains("validity {"));
}

#[test]
fn validity_delimiters_report_the_same_boundary_across_consumers() {
    let source = "module retired_validity;\npub struct Value { amount: u64, validity require amount > 0; }";
    let expected = cellscript::frontend::parse(source, CURRENT_EDITION).unwrap_err();
    assert_eq!(expected.code.unwrap().as_str(), "E1032");
    assert_eq!(&source[expected.span.start..expected.span.end], "validity");
    for error in [
        fmt::format_source(source, CURRENT_EDITION, Default::default()).unwrap_err(),
        compile_metadata(source, CURRENT_EDITION, None).unwrap_err(),
    ] {
        assert_eq!(error.code, expected.code);
        assert_eq!(error.message, expected.message);
        assert_eq!(error.span, expected.span);
    }
    #[cfg(feature = "lsp")]
    {
        let mut server = cellscript::lsp::LspServer::new();
        server.open_document("file:///retired-validity.cell".into(), source.into());
        assert!(server.get_diagnostics("file:///retired-validity.cell").iter().any(|error| error.message == expected.message));
    }
    for (body, message) in [
        ("validity {}", "at least one require"),
        ("validity { let value = 1; }", "only accepts pure require"),
        ("validity { require amount > 0; } validity { require amount < 9; }", "more than one validity"),
        ("validity { require amount > 0 }", "expected `;`"),
    ] {
        let error =
            cellscript::frontend::parse(&format!("module invalid; pub struct Value {{ amount: u64, {body} }}"), CURRENT_EDITION)
                .unwrap_err();
        assert!(error.message.contains(message), "{error}");
    }
}

#[test]
fn native_entry_and_successor_newlines_preserve_the_elf() {
    let cases = [
        (
            include_str!("syntax_combo/seeds/edition-2027-type-script.cell"),
            [
                ("action transfer(", "action\ntransfer\n("),
                ("input token: Token", "input\n/* bound Cell */ token\n:\nToken"),
                ("replace token -> next", "replace\ntoken\n->\nnext"),
            ],
        ),
        (
            include_str!("syntax_combo/seeds/edition-2027-lock-script.cell"),
            [
                ("lock unlock(", "lock\nunlock\n("),
                ("protected vault: Vault", "protected\n/* protected Cell */ vault\n:\nVault"),
                ("lock_args owner: Address", "lock_args\nowner:\nAddress"),
            ],
        ),
    ];
    let options = CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() };
    for (source, edits) in cases {
        let mut wrapped = source.to_string();
        for (before, after) in edits {
            assert!(wrapped.contains(before), "missing {before}");
            wrapped = wrapped.replace(before, after);
        }
        let baseline = compile(source, options.clone()).unwrap();
        let updated = compile(&formatted(&wrapped), options.clone()).unwrap();
        updated.validate().unwrap();
        assert_eq!(baseline.artifact_bytes, updated.artifact_bytes);
    }
}

#[test]
fn explicit_aggregate_views_match_the_enclosing_scope() {
    let source = r#"module scoped;
pub resource Token has store { amount: u128, }
pub invariant total {
    trigger: type_group;
    scope: group;
    reads: group_inputs<Token>.amount, group_outputs<Token>.amount;
    assert_conserved(Token.amount);
}
pub action verify() -> u64 { return 0; }
"#;
    compile_metadata(source, CURRENT_EDITION, None).unwrap();
    let scope_later = source
        .replace("    scope: group;\n", "")
        .replace("assert_conserved(Token.amount);", "assert_conserved(Token.amount);\n    scope: group;");
    compile_metadata(&scope_later, CURRENT_EDITION, None).unwrap();

    for assertion in [
        "assert_conserved(Token.amount);",
        "assert_conserved(group_inputs<Token>.amount);",
        "assert_sum(group_inputs<Token>.amount) == assert_sum(group_outputs<Token>.amount);",
    ] {
        let without_scope = source.replace("    scope: group;\n", "").replace("assert_conserved(Token.amount);", assertion);
        let error = compile_metadata(&without_scope, CURRENT_EDITION, None).unwrap_err();
        assert!(error.message.contains("requires a `scope` declaration"), "{assertion}: {error}");
    }

    for assertion in [
        "assert_conserved(outputs<Token>.amount);",
        "assert_delta(outputs<Token>.amount, 1);",
        "assert_distinct(outputs<Token>.amount);",
        "assert_singleton(outputs<Token>.amount);",
        "assert_distinct(selected_cells<Token>.amount);",
    ] {
        let source = source.replace("assert_conserved(Token.amount);", assertion);
        let error = compile_metadata(&source, CURRENT_EDITION, None).unwrap_err();
        assert!(error.message.contains("must match enclosing invariant scope 'group'"), "{assertion}: {error}");
    }
}

fn execute(source: &str) -> i64 {
    let result = compile(source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
    execute_result(&result)
}

fn execute_result(result: &cellscript::CompileResult) -> i64 {
    result.validate().unwrap();
    let payload = result.metadata.actions[0].entry_witness_args(&[]).unwrap();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    fixture.current_type_script_input_indices = vec![0];
    fixture.witnesses = vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
    ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&result.artifact_bytes), &fixture).exit_code
}

#[test]
fn formatting_preserves_checked_negation_and_its_success_control_in_vm() {
    for (operand, expected) in [
        ("1 as u128", 49),
        ("0 as u128", 0),
        ("(18446744073709551617 - 18446744073709551616)", 49),
        ("-(1 as u128)", 49),
        ("-(0 as u128)", 0),
        ("input", 49),
        ("input - input", 0),
    ] {
        let source = format!(
            "module checked_negation;\npub action main() -> u64 {{ let input: u128 = 1; let _: u128 = -({operand});\nreturn 0; }}"
        );
        let output = formatted(&source);
        assert_eq!(execute(&source), expected, "original {source}");
        assert_eq!(execute(&output), expected, "formatted {output}");
        let ast = cellscript::frontend::parse(&source, CURRENT_EDITION).unwrap();
        let display = fmt::format_default(&ast).unwrap();
        assert_eq!(execute(&display), expected, "AST rendering {display}");
    }
}

#[test]
fn formatting_preserves_reference_receivers_and_types() {
    let source =
        "module receivers;\npub action main() -> u64 { let pair = (7, 8);\nlet first = (&pair).0;\nrequire first == 7;\nreturn 0; }";
    let output = formatted(source);
    assert!(output.contains("(&pair).0"), "{output}");
    compile_metadata(source, CURRENT_EDITION, None).unwrap();
    compile_metadata(&output, CURRENT_EDITION, None).unwrap();
    assert_eq!(execute(source), 0);
    assert_eq!(execute(&output), 0);
    let display = fmt::format_default(&cellscript::frontend::parse(source, CURRENT_EDITION).unwrap()).unwrap();
    assert_eq!(execute(&display), 0);
}

#[test]
fn formatting_preserves_singleton_tuples_and_cast_receivers() {
    for source in [
        "module tuple;\npub action main() -> u64 { let pair = (7,);\nreturn pair.0; }",
        "module grouped_cast;\npub action main() -> u64 { let value = -(1 as u128);\nreturn 0; }",
    ] {
        let output = formatted(source);
        compile_metadata(&output, CURRENT_EDITION, None).unwrap();
    }
}

#[test]
fn text_literal_printer_uses_the_cellscript_escape_contract() {
    let source = r#"module strings; pub action main() -> u64 { require true, "bell:\u{7} nul:\0 quote:\""; return 0; }"#;
    let output = formatted(source);
    assert!(output.contains("\\u{7}"), "{output}");
    compile_metadata(&output, CURRENT_EDITION, None).unwrap();
    for escape in ["\\u{}", "\\u{d800}", "\\u{110000}", "\\u{0000000}", "\\u{7", "\\u7"] {
        let invalid = format!("module bad;\npub action main() {{ require true, \"{escape}\"; }}");
        assert!(cellscript::frontend::parse(&invalid, CURRENT_EDITION).is_err(), "{escape}");
    }
}

#[test]
fn source_formatting_retains_comments_and_the_complete_token_partition() {
    let source = "// audit: phase=accept\nmodule comments;\n/* outer /* nested */ comment */\npub action main() -> u64 {\n  let pair /* receiver */ = (7, 8); // end of line\n  require pair.0 == 7;\n  return 0;\n}\n// footer\n";
    let document = cellscript::frontend::parse_document(source, CURRENT_EDITION).unwrap();
    let restored = document.syntax.pieces().iter().map(|piece| &source[piece.span.start..piece.span.end]).collect::<String>();
    assert_eq!(restored, source);
    let result = formatted(source);
    for text in ["// audit: phase=accept", "/* outer /* nested */ comment */", "/* receiver */", "// end of line", "// footer"] {
        assert!(result.contains(text), "lost {text}: {result}");
    }
    assert_eq!(execute(source), execute(&result));
}

#[test]
fn scalar_cell_field_borrows_and_reborrows_reach_checked_elf_and_vm() {
    for body in [
        "borrow token.amount as view { require *view > 0; }",
        "borrow token.amount as view { borrow view as again { require *again > 0; } }",
    ] {
        let source = format!("module field_borrow;\npub resource Token has consume, burn {{ amount: u64 }}\npub action inspect(input token: Token) -> u64 {{ {body}\ndestroy_singleton_type(token);\nreturn 0; }}");
        for program in [source.clone(), formatted(&source)] {
            let compiled = compile(&program, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
            compiled.validate().unwrap();
            let payload = compiled.metadata.actions[0].entry_witness_args(&[]).unwrap();
            for (amount, expected) in [(1u64, 0), (0, 5)] {
                let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 0);
                fixture.current_type_script_input_indices = vec![0];
                fixture.inputs[0].data = Bytes::from(amount.to_le_bytes().to_vec());
                fixture.witnesses =
                    vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload.clone())).pack()).build().as_bytes()];
                let result =
                    ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture);
                assert_eq!(result.exit_code, expected, "{program}\namount {amount}: {result:?}");
            }
        }
    }
}

#[test]
fn syntax_ranges_come_from_the_shared_parser_including_native_bodies() {
    use cellscript::syntax::SyntaxKind;
    let source = "module ranges;\npub struct Pair { value: u64, }\npub fn id<T: fixed_value>(x: T) -> T { x }\npub action main() -> u64 { let p = new Pair { value: id::<u64>(7), };\nfor i in 0..1 { require i == 0; }\nreturn p.value; }";
    let document = cellscript::frontend::parse_document(source, CURRENT_EDITION).unwrap();
    for (kind, expected) in [
        (SyntaxKind::Constructor, "new Pair { value: id::<u64>(7), }"),
        (SyntaxKind::GenericArguments, "<u64>"),
        (SyntaxKind::LoopBody, "{ require i == 0; }"),
    ] {
        let node = document.syntax.nodes.iter().find(|node| node.kind == kind).unwrap();
        assert_eq!(&source[node.span.start..node.span.end], expected);
    }
    let source = include_str!("syntax_combo/seeds/edition-2027-type-script.cell");
    let native = cellscript::frontend::parse_document(source, CURRENT_EDITION).unwrap();
    assert!(native.syntax.nodes.iter().any(|node| matches!(node.kind, SyntaxKind::Statement { .. })));
    assert!(native.syntax.nodes.iter().any(|node| node.kind == SyntaxKind::ModuleHeader));
    for node in &native.syntax.nodes {
        assert!(source.get(node.span.start..node.span.end).is_some(), "{node:?}");
    }
}

#[test]
fn explicit_discard_is_not_an_implicit_return() {
    use cellscript::ast::{Item, Stmt};
    for (body, tail) in [("7", true), ("7;", false)] {
        let source = format!("module tail; pub fn value() -> u64 {{ {body} }} pub action main() -> u64 {{ value() }}");
        let parsed = cellscript::frontend::parse(&source, CURRENT_EDITION).unwrap();
        let Item::Function(function) = &parsed.items[0] else { panic!("function") };
        assert_eq!(matches!(function.body[0], Stmt::Expr(_)), tail);
        assert_eq!(matches!(function.body[0], Stmt::Discard(_)), !tail);
        assert_eq!(compile_metadata(&source, CURRENT_EDITION, None).is_ok(), tail, "{source}");
        let output = formatted(&source);
        assert_eq!(compile_metadata(&output, CURRENT_EDITION, None).is_ok(), tail);
        if tail {
            assert_eq!(execute(&source), 7);
            assert_eq!(execute(&output), 7);
        }
    }
    let source = "module return_line; pub fn value() -> u64 { return\n7; } pub action main() -> u64 { value() }";
    assert_eq!(execute(source), 7);
    assert_eq!(execute(&formatted(source)), 7);
}

#[test]
fn explicit_construction_and_binding_powers_execute() {
    let source = r#"module syntax;
private struct pair_value<T: fixed_value> { left: T, right: T, }
private fn id<T: fixed_value>(x: T) -> T { x }
pub action main() -> u64 {
    let Flag = true;
    let pair = new pair_value<u64> { left: id::<u64>(7), right: 8, };
    require pair.left == 7;
    require pair.right == 8;
    require 3 & 1 == 1;
    if Flag { return 0; }
    else { return 1; }
}"#;
    assert_eq!(execute(source), 0);
    assert_eq!(execute(&formatted(source)), 0);
    let display = fmt::format_default(&cellscript::frontend::parse(source, CURRENT_EDITION).unwrap()).unwrap();
    assert_eq!(execute(&display), 0, "{display}");
}

#[test]
fn named_helper_arguments_preserve_order_and_machine_code() {
    let source = r#"module labelled;
private fn difference(left: u64, right: u64) -> u64 { left - right }
pub action verify() {
    let mut evaluation: u64 = 0;
    let difference_value = difference(
        left: { evaluation += 1; evaluation + 10 },
        right: { evaluation += 1; evaluation },
    );
    require difference_value == 9;
    require evaluation == 2;
}
"#;
    let positional = source.replace("left: {", "{").replace("right: {", "{");
    let canonical = formatted(source);
    assert!(canonical.contains("left: {"));
    let options = CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() };
    let labeled = compile(&canonical, options.clone()).unwrap();
    let positional = compile(&positional, options).unwrap();
    assert!(labeled.artifact_bytes == positional.artifact_bytes, "source labels changed the generated ELF");
    assert_eq!(execute_result(&labeled), 0);
    #[cfg(feature = "lsp")]
    {
        use cellscript::lsp::{LspServer, Position, Range};
        let uri = "file:///labelled.cell";
        let mut server = LspServer::new();
        server.open_document(uri.into(), source.into());
        let position = |needle: &str| {
            let before = &source[..source.find(needle).unwrap()];
            Position { line: before.matches('\n').count() as u32, character: before.rsplit('\n').next().unwrap().len() as u32 }
        };
        assert_eq!(server.goto_definition(uri, position("left: {")).unwrap().range.start, position("left: u64"));
        assert_eq!(server.rename(uri, position("left: {"), "received".into())[uri].len(), 3);
        assert!(server
            .parameter_inlay_hints(uri, Range { start: Position { line: 0, character: 0 }, end: Position { line: 11, character: 0 } })
            .is_empty());
        for (invocation, expected) in [
            ("difference(le|)", Some("left: ")),
            ("difference(\n        |\n    )", Some("left: ")),
            ("labelled::difference::<u64>(left: 7, ri|)", Some("right: ")),
            ("difference(7, ri|)", None),
            ("difference(ri|)", None),
        ] {
            let draft = format!(
                "module labelled;\nprivate fn difference<T: fixed_value>(left: u64, right: u64) -> u64 {{ left - right }}\npub action verify() {{ {invocation}; }}"
            );
            let before_cursor = &draft[..draft.find('|').unwrap()];
            let position = Position {
                line: before_cursor.matches('\n').count() as u32,
                character: before_cursor.rsplit('\n').next().unwrap().len() as u32,
            };
            server.open_document(uri.into(), draft.replace('|', ""));
            let completions = server.completion(uri, position);
            let label = completions.iter().find(|item| item.detail.as_deref() == Some("function argument label"));
            assert_eq!(label.and_then(|item| item.insert_text.as_deref()), expected, "{invocation}");
        }
    }
    let qualified = source.replace("difference(\n", "labelled::difference(\n");
    assert_eq!(execute(&qualified), 0);
    let generic = source
        .replace("private fn difference(", "private fn difference<T: fixed_value>(")
        .replace("difference(\n", "difference::<u64>(\n");
    assert_eq!(execute(&generic), 0);
    let public_generic = generic.replace("private fn difference", "pub fn difference");
    assert!(compile_metadata(&public_generic, CURRENT_EDITION, None).is_err());

    for (from, to) in [
        ("left: {", "right: {"),
        ("right: {", "unknown: {"),
        ("right: {", "{"),
        ("private fn", "#[named_args]\nprivate fn"),
        ("private fn", "pub fn"),
    ] {
        let invalid = source.replace(from, to);
        assert_ne!(source, invalid);
        assert!(compile_metadata(&invalid, CURRENT_EDITION, None).is_err(), "{invalid}");
    }
}

#[test]
fn imported_functions_keep_positional_calls() {
    for (imports, helper, type_parameters) in [
        ("", "math::difference", ""),
        ("use math::difference;", "difference::<u64>", "<T: fixed_value>"),
        ("", "math::difference::<u64>", "<T: fixed_value>"),
    ] {
        let library = format!(
            "module math;
            private fn subtract(left: u64, right: u64) -> u64 {{ left - right }}
            pub fn difference{type_parameters}(left: u64, right: u64) -> u64 {{
                subtract(left: left, right: right)
            }}"
        );
        let compile = |arguments: &str| {
            let sources = [
                cellscript::InMemorySource {
                    path: "main.cell".into(),
                    source: format!("module caller; {imports} pub action verify() -> u64 {{ return {helper}({arguments}); }}"),
                    role: None,
                },
                cellscript::InMemorySource { path: "math.cell".into(), source: library.clone(), role: None },
            ];
            cellscript::compile_sources_metadata_with_diagnostics(&sources, "main.cell", CURRENT_EDITION, None)
        };
        let positional = compile("7, 2");
        assert!(positional.metadata.is_some(), "{:?}", positional.diagnostics);
        let labelled = compile("left: 7, right: 2");
        assert!(labelled.metadata.is_none());
        assert!(
            labelled.diagnostics.iter().any(|error| error.message.contains("argument labels are available")),
            "{:?}",
            labelled.diagnostics
        );
    }
}

#[test]
fn record_rest_omits_fields_and_evaluates_the_value_once() {
    let source = r#"module record_rest;
pub struct Pair { left: u64, right: u64, }
pub action verify() {
    let mut evaluations: u64 = 0;
    let Pair { left: kept, /* omitted tail */ .., } = {
        evaluations += 1;
        new Pair { left: 7, right: 9, }
    };
    require evaluations == 1;
    require kept == 7;
    let projected = match new Pair { left: 8, right: 9, } { Pair { left, .. } => left, };
    require projected == 8;
}
"#;
    let canonical = formatted(source);
    assert!(canonical.contains("/* omitted tail */"));
    assert!(canonical.contains("..,"));
    assert_eq!(execute(&canonical), 0);
    let ast = cellscript::frontend::parse(source, CURRENT_EDITION).unwrap();
    cellscript::simulate::SimulateInterpreter::new(&ast, 1000).simulate_action("verify", &[]).unwrap();
    for pattern in
        ["Pair { left, left, .. }", "Pair { missing, .. }", "Pair { left, right, .. }", "Pair { left, .., right }", "Pair { .. }"]
    {
        let invalid = source.replace("Pair { left: kept, /* omitted tail */ .., }", pattern).replace("require kept == 7;", "");
        assert!(compile_metadata(&invalid, CURRENT_EDITION, None).is_err(), "{pattern}");
    }
}

#[test]
fn bool_blocks_check_each_term_and_short_circuit_in_both_backends() {
    let source = r#"module short_circuit;
private fn over_limit(total_out: u128, total_in: u128, maximum_fee: u128) -> bool {
    or { total_out > total_in, total_in - total_out > maximum_fee, }
}
pub action verify() {
    let mut evaluations: u64 = 0;
    let valid = and {
        { evaluations += 1; true },
        { evaluations += 1; false },
        { evaluations += 100; true },
    };
    require !valid;
    require evaluations == 2;
    require false || true && true;
    require and { true, or { false, true, }, };
    let infix = true || { evaluations += 100; false };
    let conjunction = false && { evaluations += 100; true };
    require infix;
    require !conjunction;
    if false && { evaluations += 100; true } { require false; }
    while false && { evaluations += 100; true } { require false; }
    require evaluations == 2;
    let excess = over_limit(2 as u128, 1 as u128, 1 as u128);
    require excess;
    if or { false, true, } { require true; } else { require false; }
}
"#;
    let canonical = formatted(source);
    assert!(canonical.contains("or {"));
    assert!(canonical.contains("and {"));
    assert_eq!(execute(&canonical), 0);
    let ast = cellscript::frontend::parse(source, CURRENT_EDITION).unwrap();
    cellscript::simulate::SimulateInterpreter::new(&ast, 1000).simulate_action("verify", &[]).unwrap();
    for invalid in ["or {}", "or { true }", "or { true false }", "or { true, 7 }", "and { 7, true }"] {
        let source = source.replace("or { false, true, }", invalid);
        assert!(compile_metadata(&source, CURRENT_EDITION, None).is_err(), "{invalid}");
    }
}

#[test]
fn record_bindings_and_updates_execute_once_and_check_each_field() {
    let source = r#"module records;
pub struct Pair { left: u64, right: u64, }
pub enum Decision { Accepted(u64), Rejected, }
pub fn classify(enabled: bool, value: u64) -> Decision {
    if enabled { Decision::Accepted(value) } else { Decision::Rejected }
}
pub action verify(witness enabled: bool, witness carried: u64, witness changed: u64) {
    let mut calls: u64 = 0;
    let Pair { right, left } = {
        calls += 1;
        new Pair { left: 7, right: 9, }
    };
    require calls == 1;
    require let Decision::Accepted(value) = classify(enabled, left + right);
    let expected = new Pair { ..{ calls += 1; new Pair { left, right } }, right: value, };
    require calls == 2;
    let after = new Pair { right: changed, left: carried, };
    require after == expected;
}
"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        for source in [source.to_owned(), formatted(source)] {
            let result =
                compile(&source, CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
            result.validate().unwrap();
            let action = &result.metadata.actions[0];
            assert!(action.proof_plan.iter().any(|plan| plan.category == "record-field-preservation"
                && plan.preserved_fields == ["left"]
                && plan.on_chain_checked));
            for (enabled, carried, changed, exit) in [(true, 7, 16, 0), (false, 7, 16, 5), (true, 8, 16, 5), (true, 7, 15, 5)] {
                use cellscript::EntryWitnessArg::{Bool, U64};
                let payload = action.entry_witness_args(&[Bool(enabled), U64(carried), U64(changed)]).unwrap();
                let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
                fixture.current_type_script_input_indices = vec![0];
                fixture.witnesses =
                    vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
                let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
                assert_eq!(execution.exit_code, exit, "{enabled}/{carried}/{changed}: {execution:?}");
            }
        }
    }
}

#[test]
fn record_selected_by_if_projects_both_wide_fields_in_vm() {
    let source = r#"module records;
pub struct Quote { amount: u128, minimum: u128, }
pub action verify(witness choose_first: bool, witness amount: u128) -> u64 {
    let first = new Quote { amount: 18446744073709551627, minimum: 11, };
    let second = new Quote { amount, minimum: 18446744073709551625, };
    let selected = if choose_first { first } else { second };
    if selected.amount >= selected.minimum { return 0; }
    return 9;
}
"#;
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let result =
            compile(source, CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
        result.validate().unwrap();
        let features = &result.metadata.runtime.fail_closed_runtime_features;
        assert!(features.is_empty(), "{features:?}");
        let action = &result.metadata.actions[0];
        for (choose_first, amount, exit) in [(true, 11, 0), (false, 11, 9), (false, (1 << 64) + 11, 0)] {
            use cellscript::EntryWitnessArg::{Bool, U128};
            let payload = action.entry_witness_args(&[Bool(choose_first), U128(amount)]).unwrap();
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
            fixture.current_type_script_input_indices = vec![0];
            fixture.witnesses =
                vec![packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build().as_bytes()];
            let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
            assert_eq!(execution.exit_code, exit, "{choose_first}/{amount}: {execution:?}");
        }
    }
}

#[test]
fn record_update_reads_only_the_validated_cell_data_layout() {
    let source = r#"module records;
pub struct Pair { left: u64, right: u64, }
pub resource CellPair has store { left: u64, right: u64, }
pub action verify() {
    let before = ckb::input::<CellPair>(0).data;
    let after = ckb::output::<CellPair>(0).data;
    let expected = new Pair { ..before, right: 9, };
    require after == expected;
}
"#;
    let result = compile(source, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
    result.validate().unwrap();
    let pack = |left: u64, right: u64| Bytes::from([left.to_le_bytes(), right.to_le_bytes()].concat());
    for (left, right, width, accepts) in [(7, 9, 16, true), (8, 9, 16, false), (7, 8, 16, false), (7, 9, 15, false)] {
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
        fixture.inputs[0].data = pack(7, 4);
        fixture.outputs[0].data = pack(left, right).slice(..width);
        let execution = ckb_script_runner::execute_cellscript_script(&result.artifact_bytes, &fixture);
        assert_eq!(execution.exit_code == 0, accepts, "{left}/{right}/{width}: {execution:?}");
    }
}

#[test]
fn record_patterns_and_updates_reject_invalid_fields_and_ownership() {
    for (statement, message) in [
        ("let Pair { left, left: other } = before;", "duplicate struct pattern field"),
        ("let Pair { left, missing } = before;", "unknown field"),
        ("let Pair { left, right: left } = before;", "duplicate match binding"),
        ("let wrong::Pair { left, right } = before;", "does not match type"),
        ("let mut Pair { left, right } = before;", "immutable binding"),
        ("let next = new Pair { ..before, left: 2, left: 3 };", "duplicate field"),
        ("let next = new Pair { ..before, missing: 2 };", "unknown field"),
        ("let next = new Pair { ..4, left: 2 };", "non-linear fixed-layout value"),
        ("let next = new Pair { ..before };", "explicit field override"),
        ("require let Result::Accepted((value,)) = Result::Accepted(1);", "named or wildcard payload slots"),
    ] {
        let source = format!("module records; pub struct Pair {{ left: u64, right: u64 }} pub enum Result {{ Accepted(u64), Rejected }} pub action verify() {{ let before = new Pair {{ left: 1, right: 2 }}; {statement} }}");
        let error = compile_metadata(&source, CURRENT_EDITION, None).unwrap_err();
        assert!(error.message.contains(message), "{statement}: {error}");
    }
}

#[test]
fn retired_and_ambiguous_syntax_is_rejected_at_the_source_boundary() {
    for source in [
        "module old\npub action main() { return; }",
        "module old; pub action main() { verification return; }",
        "module old; pub action main() { let x = 1 }",
        "module old; pub struct Pair { x: u64 } pub action main() { let p = Pair { x: 1 }; }",
        "module old; pub fn id<T>(x: T) -> T { x } pub action main() { id<u64>(1); }",
        "module old; pub action main() { require { true\nfalse }; }",
        "module old; pub resource Config has store { limit: u64, } pub action main(read config: &Config) { require config.limit > 0; }",
        "module old; pub struct Pair { x: u64\ny: u64 }",
        "module old; pub action main() { require 1 < 2 < 3; }",
        "module old; pub action main() { require 1 < 2 == true; }",
        "module old; pub action main() { require true == 1 < 2; }",
        "module old; pub action main() { let x = 1 < < 2; }",
        "module old; #[capability(store)] pub resource Token { value: u64, }",
        "module old; #[scheduler_hint(parallel)] pub struct Pair { value: u64, }",
        "module old; private #[type_id(\"pair\")] pub struct Pair { value: u64, }",
        "module old; #[scheduler_hint(parallel, sequential)] pub action main() { return; }",
        "module old; pub lock owner() -> bool { true }",
        "module old; pub resource Note identity none { tag: u64, }",
        "module old; pub action main() { transition a -> b, c -> d; }",
        "module old; pub action main() { match true { _ => require true else No }; }",
    ] {
        assert!(cellscript::frontend::parse(source, CURRENT_EDITION).is_err(), "accepted {source}");
    }
    for arms in ["Choice::One => 1 _ => 0", "Choice::One => { 1 } _ => { 0 }"] {
        let source = format!(
            "module old; pub enum Choice {{ One, Two, }} pub action main(witness value: Choice) {{ match value {{ {arms} }}; }}"
        );
        let error = cellscript::frontend::parse(&source, CURRENT_EDITION).unwrap_err();
        assert!(error.message.contains("expected `,` between list entries"), "{error:?}");
    }
    for helper in ["preserve_lock", "preserve_type"] {
        let source = format!("module old; pub resource Coin has store {{ value: u64 }} pub action main(input before: Coin, output after: Coin) {{ std::cell::{helper}(after, before); }}");
        let error = compile_metadata(&source, CURRENT_EDITION, None).unwrap_err();
        assert!(error.message.contains("unknown stdlib pattern"), "{error:?}");
    }
    compile_metadata("module grouped; pub action main() -> u64 { require (1 < 2) == true; return 0; }", CURRENT_EDITION, None)
        .unwrap();
}

#[test]
fn consume_is_statement_only_and_destruction_uses_declared_input_slots() {
    let prefix = "module disposal; pub resource Token has store, consume, burn { amount: u64, }";
    for body in ["let result = consume a; return result;", "return consume a;"] {
        let source = format!("{prefix} action inspect(input a: Token) -> u64 {{ {body} }}");
        let error = cellscript::frontend::parse(&source, CURRENT_EDITION).unwrap_err();
        assert!(error.message.contains("`consume` is a statement"), "{error}");
    }
    let mut previous = None;
    for statements in [
        "destroy_singleton_type(a); destroy_singleton_type(b);",
        "destroy_singleton_type(b); destroy_singleton_type(\n/* input */ a);",
    ] {
        let source = format!(
            "{prefix} action inspect(input a: Token, witness limit: u64, input b: Token) {{\
                require a.amount == limit; require b.amount == 20; {statements} }}"
        );
        let compiled =
            cellscript::compile(&formatted(&source), CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() })
                .unwrap();
        compiled.validate().unwrap();
        let payload = compiled.metadata.actions[0].entry_witness_args(&[cellscript::EntryWitnessArg::U64(10)]).unwrap();
        let plan = &compiled.metadata.typed_semantics.entries[0].cell_bindings;
        assert_eq!(
            plan.iter().map(|binding| (binding.binding.as_str(), binding.selector())).collect::<Vec<_>>(),
            [("a", "input[0]".into()), ("b", "input[1]".into())]
        );
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload.clone())).pack()).build();
        for (amounts, expected) in [([10u64, 20], 0), ([20, 10], 5)] {
            let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 0);
            fixture.current_type_script_input_indices = vec![0, 1];
            for (input, amount) in fixture.inputs.iter_mut().zip(amounts) {
                input.data = Bytes::from(amount.to_le_bytes().to_vec());
            }
            fixture.witnesses = vec![witness.as_bytes()];
            let result =
                ckb_script_runner::execute_cellscript_script(cellscript::strip_vm_abi_trailer(&compiled.artifact_bytes), &fixture);
            assert_eq!(result.exit_code, expected, "{statements}: {result:?}");
        }
        if let Some(witness) = previous {
            // Both orders read the same declared input slots. The absence
            // scans are emitted in statement order, so the machine code is
            // not required to match.
            assert_eq!(payload, witness);
        }
        previous = Some(payload);
    }
}

#[test]
fn type_grouping_and_singleton_source_rendering_keep_separate_domains() {
    use cellscript::ast::{Item, Type};
    let source = "module tuples; private fn f(a: (u64), b: (u64,), c: ()) {} pub action main() { return; }";
    let parsed = cellscript::frontend::parse(source, CURRENT_EDITION).unwrap();
    let Item::Function(function) = &parsed.items[0] else { panic!("function") };
    assert!(matches!(function.params[0].ty, Type::U64));
    assert!(matches!(&function.params[1].ty, Type::Tuple(items) if items.len() == 1));
    assert!(matches!(function.params[2].ty, Type::Unit));
    let singleton = Type::Tuple(vec![Type::U64]);
    assert_eq!(singleton.source_syntax(), "(u64,)");
    assert_eq!(singleton.source_text(), "(u64)", "established packed-domain spelling must remain stable");
    let rendered = fmt::format_default(&parsed).unwrap();
    assert!(rendered.contains("b: (u64,)"), "{rendered}");
    cellscript::frontend::parse(&rendered, CURRENT_EDITION).unwrap();
}

#[test]
fn qualified_and_aliased_generic_constructors_reach_checked_package_elf() {
    let package = tempfile::tempdir().unwrap();
    let directory = package.path();
    std::fs::create_dir(directory.join("src")).unwrap();
    std::fs::write(directory.join("Cell.toml"), "[package]\nname = \"constructor_aliases\"\nversion = \"0.1.0\"\nedition = \"2027\"\ncellscript_version = \">=0.40.0-alpha.1\"\nentry = \"src/main.cell\"\n").unwrap();
    let library = "module shapes; pub struct lower_pair<T: fixed_value> { left: T, right: T, } pub fn identity<T: fixed_value>(value: T) -> T { value }";
    let source = "module constructors; use shapes::{lower_pair as Alias, identity as ident}; pub action main() -> u64 { let a = new Alias<u64> { left: 7, right: 8, }; let b = new shapes::lower_pair<u64> { left: 7, right: 9, }; require shapes::identity::<u64>(a.left) == ident::<u64>(b.left); return 0; }";
    for (main, shapes) in [(source.to_owned(), library.to_owned()), (formatted(source), formatted(library))] {
        std::fs::write(directory.join("src/main.cell"), main).unwrap();
        std::fs::write(directory.join("src/shapes.cell"), shapes).unwrap();
        let lock =
            std::process::Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(directory).args(["lock", "--json"]).output().unwrap();
        assert!(lock.status.success(), "{}", String::from_utf8_lossy(&lock.stdout));
        let path = camino::Utf8Path::from_path(directory).unwrap();
        let result =
            cellscript::compile_path(path, CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() }).unwrap();
        assert_eq!(execute_result(&result), 0);
    }
}

#[test]
fn representative_sources_reach_metadata_assembly_and_checked_elf_before_and_after_formatting() {
    for (name, source) in [
        ("native_group", include_str!("syntax_combo/seeds/edition-2027-type-script.cell")),
        ("patterns", include_str!("syntax_combo/seeds/complete-patterns.cell")),
        ("borrow", include_str!("../examples/language/ownership/borrow.cell")),
        ("lifecycle", include_str!("../examples/language/core/canonical_style.cell")),
    ] {
        for program in [source.to_owned(), formatted(source)] {
            let metadata = if name == "native_group" {
                let declaration = cellscript::artifact::ArtifactDeclaration::single_type_group("transfer", "transfer", "Token");
                cellscript::artifact::compile_artifact_metadata(&program, CompileOptions::default(), declaration)
            } else {
                compile_metadata(&program, CURRENT_EDITION, None)
            };
            metadata.unwrap_or_else(|error| panic!("{name} metadata: {error}"));
            for target in ["riscv64", "riscv64-elf"] {
                let result = compile(&program, CompileOptions { target: Some(target.into()), ..Default::default() })
                    .unwrap_or_else(|error| panic!("{name} {target}: {error}"));
                if target == "riscv64-elf" {
                    result.validate().unwrap_or_else(|error| panic!("{name} checked ELF: {error}"));
                } else {
                    assert!(!result.artifact_bytes.is_empty(), "{name} assembly");
                }
            }
        }
    }
    let source = include_str!("../examples/language/collections/bounded_lifecycle.cell");
    for program in [source.to_owned(), formatted(source)] {
        compile_metadata(&program, CURRENT_EDITION, None).unwrap();
        assert!(
            cellscript::compile_with_executable_surface_policy(
                &program,
                CompileOptions { target: Some("riscv64-elf".into()), ..Default::default() },
                cellscript::ExecutableSurfacePolicy::DenyFailClosed,
            )
            .is_err(),
            "frontend-only lifecycle iteration must retain its executable rejection"
        );
    }
}

#[test]
fn source_tooling_keeps_the_existing_input_and_layout_limits() {
    let source =
        format!("// {}\nmodule bounded; pub action main() -> u64 {{ return 0; }}", "x".repeat(cellscript::MAX_SOURCE_BYTES - 64));
    assert!(source.len() <= cellscript::MAX_SOURCE_BYTES);
    let output = formatted(&source);
    assert!(output.starts_with(&source[..source.find('\n').unwrap()]));
    let oversized = " ".repeat(cellscript::MAX_SOURCE_BYTES + 1);
    assert!(cellscript::frontend::parse_document(&oversized, CURRENT_EDITION).is_err());
    assert!(fmt::format_source(&oversized, CURRENT_EDITION, Default::default()).is_err());
    let source = "module bounded; pub action main() { return; }";
    for config in [
        fmt::FormatConfig { indent_width: 17, ..Default::default() },
        fmt::FormatConfig { max_line_width: 4097, ..Default::default() },
    ] {
        assert!(fmt::format_source(source, CURRENT_EDITION, config).is_err());
    }
}
