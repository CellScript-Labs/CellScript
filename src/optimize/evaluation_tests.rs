use super::*;
use crate::CellScriptEdition;

fn action(module: &Module) -> &ActionDef {
    module.items.iter().find_map(|item| if let Item::Action(action) = item { Some(action) } else { None }).unwrap()
}

#[test]
fn literal_if_statements_preserve_branch_local_binding_scopes() {
    for condition in ["true", "false"] {
        let source = format!(
            "module scoped_constant_if;\npub action check() -> u64 {{\nif {condition} {{ let mut scratch = 1; }} else {{ let mut scratch = 3; }}\nlet mut scratch = 2;\nreturn scratch;\n}}"
        );
        let mut module = crate::frontend::parse(&source, CellScriptEdition::Edition2027).unwrap();
        crate::types::check(&module).unwrap();
        optimize_module(&mut module, CompilerDiagnostics::default()).unwrap();
        crate::types::check(&module).unwrap();
        assert!(matches!(action(&module).body.first(), Some(Stmt::If(_))));
    }
}

#[test]
fn checked_wide_negation_keeps_literal_and_compound_operand_widths() {
    for expression in ["-18446744073709551616", "-(18446744073709551617 - 18446744073709551616)", "-(1 as u128)"] {
        let source = format!("module checked_negation;\npub action check() {{\nlet _: u128 = {expression};\n}}");
        let mut module = crate::frontend::parse(&source, CellScriptEdition::Edition2027).unwrap();
        crate::types::check(&module).unwrap();
        optimize_module(&mut module, CompilerDiagnostics::default()).unwrap();
        crate::types::check(&module).unwrap();
        assert!(
            matches!(
                action(&module).body.as_slice(),
                [Stmt::Let(LetStmt { value: Expr::Unary(UnaryExpr { op: UnaryOp::Neg, .. }), .. })]
            ),
            "{expression} must retain its checked failure"
        );
    }
}

#[test]
fn negated_small_literal_does_not_gain_a_wider_initializer_type() {
    let source = "module negation_source_width;\npub action check() -> u64 {\nlet _: u128 = -1;\nreturn 0;\n}";
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let error = crate::compile(
            source,
            crate::CompileOptions { edition: CellScriptEdition::Edition2027, diagnostics, ..Default::default() },
        )
        .unwrap_err();
        assert!(error.message.contains("type mismatch"), "{diagnostics}: {error:?}");
    }
}

#[test]
fn unused_bindings_preserve_partial_evaluation_in_current_edition() {
    let source = r#"
module partial_evaluation;
pub struct Config { value: u64, }
pub action check(witness value: u128, witness divisor: u128, witness amount: u64, witness values: [u64; 2], witness config: Config) {

    let unused_add = value + divisor;
    let _ = value - divisor;
    let _ = value * divisor;
    let _ = value / divisor;
    let _ = value % divisor;
    let _ = value << amount;
    let _ = value >> amount;
    let _ = value as u8;
    let _ = values[amount];
    let _ = config.value;
}
"#;
    {
        let edition = CellScriptEdition::Edition2027;
        for level in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, edition).unwrap();
            optimize_module(&mut module, level).unwrap();
            assert_eq!(action(&module).body.len(), 10, "{edition:?} level {level} erased potentially failing evaluation");
        }
    }
}

#[test]
fn substitution_does_not_discard_or_duplicate_partial_arguments() {
    let source = r#"
module partial_arguments;
pub struct Config { value: u64, }
pub fn ignore(value: u64) -> u64 { return 7; }
pub fn ignore_small(value: u8) -> u64 { return 7; }
pub fn duplicate(value: u64) -> bool { return (value > 0) && (value < 10); }
pub action check(witness value: u64, witness divisor: u64, witness values: [u64; 2], witness config: Config) {

    let _ = ignore(value / divisor);
    let _ = ignore_small(value as u8);
    let _ = ignore(values[divisor]);
    let _ = ignore(config.value);
    let _ = duplicate(value / divisor);
}
"#;
    {
        let edition = CellScriptEdition::Edition2027;
        for level in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, edition).unwrap();
            optimize_module(&mut module, level).unwrap();
            let mut calls = Vec::new();
            collect_call_names_from_stmts(&action(&module).body, &mut calls);
            assert_eq!(action(&module).body.len(), 5, "{edition:?} level {level}");
            assert_eq!(calls.iter().filter(|name| *name == "ignore").count(), 3, "{edition:?} level {level}");
            assert_eq!(calls.iter().filter(|name| *name == "ignore_small").count(), 1, "{edition:?} level {level}");
            assert_eq!(calls.iter().filter(|name| *name == "duplicate").count(), 1, "{edition:?} level {level}");
        }
    }
}

#[test]
fn narrow_constant_bindings_retain_runtime_shift_width() {
    let source = r#"
module narrow_constants;
pub action check() {

    let value: u8 = 1;
    let amount: u8 = 8;
    let _ = value << amount;
}
"#;
    {
        let edition = CellScriptEdition::Edition2027;
        for level in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, edition).unwrap();
            crate::types::check(&module).unwrap();
            optimize_module(&mut module, level).unwrap();
            crate::types::check(&module).unwrap();
            assert!(
                matches!(action(&module).body.last(), Some(Stmt::Let(LetStmt {
                value: Expr::Binary(BinaryExpr { op: BinaryOp::Shl, left, right, .. }), ..
            })) if matches!(left.as_ref(), Expr::Identifier(name) if name == "value")
                && matches!(right.as_ref(), Expr::Identifier(name) if name == "amount")),
                "{edition:?} level {level}"
            );
        }
    }
}

#[test]
fn contextual_u128_overflow_cannot_be_hidden_by_host_u64_shift_wrapping() {
    let source = r#"
module contextual_shift;
pub action check() {

    let _: u128 = (18446744073709551615 << 63) * 4;
}
"#;
    {
        let edition = CellScriptEdition::Edition2027;
        for level in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, edition).unwrap();
            crate::types::check(&module).unwrap();
            optimize_module(&mut module, level).unwrap();
            crate::types::check(&module).unwrap();
            assert!(
                matches!(action(&module).body.first(), Some(Stmt::Let(LetStmt {
                value: Expr::Binary(BinaryExpr { op: BinaryOp::Mul, left, .. }), ..
            })) if matches!(left.as_ref(), Expr::Binary(BinaryExpr { op: BinaryOp::Shl, .. }))),
                "{edition:?} level {level}"
            );
        }
    }
}

#[test]
fn safe_constant_specialization_uses_definition_scope_and_keeps_failures() {
    let source = r#"
module safe_specialization;
pub const LIMIT: u64 = 10;
pub fn above(value: u64) -> bool { return value > LIMIT; }
pub fn divide(value: u64) -> u64 { return 84 / value; }
pub action check() -> bool {

    let _ = divide(2);
    let _ = divide(0);
    return above(11);
}
"#;
    {
        let edition = CellScriptEdition::Edition2027;
        {
            let level = crate::CompilerDiagnostics::default();
            let mut module = crate::frontend::parse(source, edition).unwrap();
            crate::types::check(&module).unwrap();
            optimize_module(&mut module, level).unwrap();
            crate::types::check(&module).unwrap();
            assert_eq!(action(&module).body.len(), 2, "{edition:?} level {level}");
            assert!(matches!(action(&module).body.last(), Some(Stmt::Return(ReturnStmt { value: Some(Expr::Bool(true)), .. }))));
            let mut calls = Vec::new();
            collect_call_names_from_stmts(&action(&module).body, &mut calls);
            assert_eq!(calls, ["divide"]);
            assert!(matches!(&action(&module).body[0], Stmt::Let(LetStmt { value: Expr::Call(call), .. })
                if matches!(call.args.as_slice(), [Expr::Integer(0)])));
        }
    }
}

#[test]
fn transitive_partial_calls_retain_evaluation_and_typed_callee_context() {
    let source = r#"
module partial_closure;
pub fn divide(value: u64) -> u64 { return 7 / value; }
pub fn wrapper(value: u64) -> u64 { return divide(value); }
pub fn narrow(value: u128) -> u8 { return value as u8; }
pub action check(witness value: u64, witness wide: u128) {

    let _ = wrapper(value);
    let _ = wrapper(0);
    let _ = narrow(wide);
}
"#;
    {
        let edition = CellScriptEdition::Edition2027;
        for level in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, edition).unwrap();
            optimize_module(&mut module, level).unwrap();
            assert_eq!(action(&module).body.len(), 3, "{edition:?} level {level}");
            for name in ["divide", "wrapper", "narrow"] {
                assert!(
                    module.items.iter().any(|item| matches!(item, Item::Function(function) if function.name == name)),
                    "{edition:?} level {level} removed {name}"
                );
            }
        }
    }
}

#[test]
fn parameter_and_nonconstant_let_bindings_shadow_propagated_constants() {
    // Defensive AST-level coverage: normal compilation separately rejects
    // duplicate bindings, but this optimizer must not invent constants when
    // handed a module containing a shadowing binding.
    let source = r#"
module constant_shadowing;
pub const divisor: u64 = 1;
pub action check(witness divisor: u64, witness value: u64) {

    let _ = 7 / divisor;
    let divisor = 2;
    let divisor = value;
    let _ = 7 / divisor;
}
"#;
    {
        let edition = CellScriptEdition::Edition2027;
        {
            let level = crate::CompilerDiagnostics::default();
            let mut module = crate::frontend::parse(source, edition).unwrap();
            optimize_module(&mut module, level).unwrap();
            let divisions = action(&module)
                .body
                .iter()
                .filter(|stmt| matches!(stmt, Stmt::Let(LetStmt { value: Expr::Binary(BinaryExpr { op: BinaryOp::Div, .. }), .. })))
                .count();
            assert_eq!(divisions, 2, "{edition:?} level {level} replaced a shadowed runtime divisor");
        }
    }
}

#[test]
fn checked_byte_reductions_require_a_complete_literal_and_both_passes() {
    let source = r#"module packed;
fn pair(bytes: [u8; 2]) -> u64 {
    return (bytes[0] as u64) * 256 + bytes[1] as u64;
}
fn divide(bytes: [u8; 2]) -> u64 {
    return (bytes[0] as u64) / (bytes[1] as u64);
}
fn overflowing(bytes: [u8; 2]) -> u64 {
    return (bytes[0] as u64) + 18446744073709551615;
}
pub action run(witness value: [u8; 2]) -> u64 {
    let a = divide(b"\x80\x00");
    let b = overflowing(b"\xff\x00");
    let c = pair(value);
    return pair(b"\xff\x01");
}"#;
    let standard = CompilerDiagnostics::default();
    for policy in [standard, standard.without(OptimizationPass::Inlining), standard.without(OptimizationPass::ConstantFolding)] {
        let mut module = crate::frontend::parse(source, CellScriptEdition::Edition2027).unwrap();
        crate::types::check(&module).unwrap();
        optimize_module(&mut module, policy.without(OptimizationPass::DeadCode)).unwrap();
        crate::types::check(&module).unwrap();
        let body = &action(&module).body;
        for stmt in &body[..3] {
            assert!(matches!(stmt, Stmt::Let(LetStmt { value: Expr::Call(_), .. })));
        }
        let Stmt::Return(ReturnStmt { value: Some(value), .. }) = &body[3] else { panic!("missing return") };
        if policy == standard {
            assert!(matches!(value, Expr::Integer(0xff01)), "{value:?}");
        } else {
            assert!(matches!(value, Expr::Call(_)));
        }
    }
}
