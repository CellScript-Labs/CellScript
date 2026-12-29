//! A Cell-backed value cannot be hidden inside an ordinary container: a tuple,
//! a Vec, a record, an enum, a bounded plan list, or witness bytes.
use cellscript::{compile_with_executable_surface_policy, CellScriptEdition, CompileOptions, ExecutableSurfacePolicy};

const TOKEN: &str = r#"
pub resource Token has store, create, consume {
    amount: u64,
}
pub enum Wrap { One(Token), }
pub struct Holder { token: Token, }
pub struct Payout { amount: u64, }
"#;

fn compile(body: &str) -> cellscript::error::Result<cellscript::CompileResult> {
    compile_with_executable_surface_policy(
        &format!("module cell_containment;\n{TOKEN}\n{body}"),
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            ..Default::default()
        },
        ExecutableSurfacePolicy::DenyFailClosed,
    )
}

fn rejected(body: &str, expected: &str) {
    let error = compile(body).err().unwrap_or_else(|| panic!("must be rejected: {body}"));
    assert!(error.to_string().contains(expected), "{body}\n=> {error}");
}

#[test]
fn a_vec_cannot_hold_a_cell_backed_value() {
    for (statement, expected) in [
        ("v.push(Wrap::One(t));", "cannot store a Cell-backed value"),
        ("v.push(new Holder { token: t });", "cannot store a Cell-backed value"),
        ("v.insert(0, Wrap::One(t));", "cannot store a Cell-backed value"),
        ("v.set(0, new Holder { token: t });", "cannot store a Cell-backed value"),
    ] {
        rejected(&format!("pub action launder(input t: Token) {{\n let mut v = Vec::new();\n {statement}\n}}"), expected);
    }
    rejected(
        "pub action launder(input t: Token, input u: Token) {
            let mut v = Vec::new();
            v.extend_from_slice([new Holder { token: t }, new Holder { token: u }]);
        }",
        "cannot store a Cell-backed value",
    );
}

#[test]
fn a_bounded_plan_or_witness_parameter_cannot_carry_a_cell_backed_value() {
    for element in ["Holder", "Wrap"] {
        rejected(
            &format!("pub action plans(witness plans: BoundedList<{element}, 4>) -> u64 {{ 0 }}"),
            "cannot store a cell-backed linear value",
        );
    }
    for (parameter, expected) in [
        ("Holder", "cannot carry Cell-backed type"),
        ("(Token, u64)", "cannot carry Cell-backed type"),
        ("Wrap", "linear payload enum"),
    ] {
        rejected(&format!("pub action forged(witness forged: {parameter}) -> u64 {{ 0 }}"), expected);
    }
}

#[test]
fn a_container_of_a_cell_backed_value_keeps_the_cell_ability() {
    for (declarations, argument) in
        [("", "plain((t, 1))"), ("", "plain(new Holder { token: t })"), ("let tokens: Vec<Token> = Vec::new();", "plain(tokens)")]
    {
        let body = format!(
            "pub fn plain<T: non_linear>(value: T) -> u64 {{ 0 }}
            pub action launder(input t: Token) -> u64 {{
                {declarations}
                let _ = {argument};
                0
            }}"
        );
        let error = compile(&body).err().unwrap_or_else(|| panic!("a `non_linear` bound must reject {argument}"));
        assert!(error.to_string().contains("Cell-backed") || error.to_string().contains("cell-backed"), "{argument}\n=> {error}");
    }
}

#[test]
fn ordinary_containers_are_unaffected() {
    compile(
        "pub action settle(witness plans: BoundedList<Payout, 4>) -> u64 {
            let mut payouts: Vec<Payout> = Vec::new();
            payouts.push(new Payout { amount: 1 });
            payouts.insert(0, new Payout { amount: 2 });
            payouts.set(0, new Payout { amount: 3 });
            payouts.extend_from_slice([new Payout { amount: 4 }]);
            let total: u64 = 0;
            total
        }",
    )
    .unwrap_or_else(|error| panic!("ordinary values must still compile: {error}"));
}
