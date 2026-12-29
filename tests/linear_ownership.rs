//! A Cell-backed value is never dropped: every statement, branch, and exit path
//! must discharge its ownership, and a bare `consume` must be authorized and
//! answered for, on every path that succeeds, by a successor output, a
//! conversion into an output that path produces, or an explicit absence proof.
use cellscript::{compile_with_executable_surface_policy, CellScriptEdition, CompileOptions, ExecutableSurfacePolicy};

const TOKEN: &str = r#"
pub resource Token has store, create, consume, replace, burn {
    amount: u64,
}
pub resource LockedAsset has store, create, consume, burn {
    amount: u64,
}
pub resource Spare has store, create {
    amount: u64,
}
"#;

fn compile(body: &str) -> cellscript::error::Result<cellscript::CompileResult> {
    compile_with_executable_surface_policy(
        &format!("module linear_ownership;\n{TOKEN}\n{body}"),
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

fn accepted(body: &str) {
    compile(body).unwrap_or_else(|error| panic!("must compile: {body}\n=> {error}"));
}

#[test]
fn void_callables_cannot_tail_move_or_discard_a_cell_value() {
    for statement in ["t;", "{ t };", "if true { t } else { t }", "(t, 1);"] {
        rejected(&format!("pub action drop(input t: Token) {{ {statement} }}"), "cannot be discarded");
        rejected(&format!("pub action drop(input t: Token) -> u64 {{ {statement} return 0; }}"), "cannot be discarded");
    }
}

#[test]
fn creation_statements_remain_transfers() {
    accepted(
        "pub action mint(witness amount: u64) {
            create Token { amount: amount }
        }",
    );
    accepted(
        "pub action transfer(input t: Token, output next: Token) {
            consume t;
            create next = Token { amount: t.amount }
        }",
    );
    // The last expression of a value-returning action is its result.
    accepted(
        "pub action transfer(input t: Token, witness flag: bool) -> u64 {
            consume t;
            create Token { amount: t.amount };
            if flag { t.amount } else { 0 }
        }",
    );
}

#[test]
fn branch_local_bindings_must_be_discharged_before_the_branch_ends() {
    rejected(
        "pub action branch(input t: Token) {
            if t.amount > 0 {
                let spare = create Token { amount: 1 };
            }
            consume t;
            create Token { amount: t.amount }
        }",
        "linear resource 'spare' was not consumed",
    );
    rejected(
        "pub action expression(input t: Token) -> u64 {
            let choice = if t.amount > 0 {
                let spare = create Token { amount: 1 };
                1
            } else {
                2
            };
            consume t;
            create Token { amount: t.amount };
            return choice;
        }",
        "linear resource 'spare' was not consumed",
    );
}

#[test]
fn an_early_return_cannot_skip_an_undisposed_value() {
    rejected(
        "pub action early(witness flag: bool) -> u64 {
            let spare = create Token { amount: 1 };
            if flag {
                return 1;
            }
            consume spare;
            return 0;
        }",
        "linear resource 'spare' was not consumed",
    );
    accepted(
        "pub action disposed_before_return(input t: Token, output next: Token) {
            consume t;
            create next = Token { amount: t.amount };
            return;
        }",
    );
}

#[test]
fn loop_jumps_cannot_skip_a_loop_local_value() {
    let source = r#"
        pub action loop_jump(input t: Token, witness limit: u64) {
            let mut index: u64 = 0;
            while index < limit {
                let spare = create Token { amount: 1 };
                index += 1;
                if index == 2 {
                    JUMP
                }
                consume spare;
            }
            consume t;
            create Token { amount: t.amount }
        }
    "#;
    for jump in ["continue;", "break;"] {
        rejected(&source.replace("JUMP", jump), "before leaving the loop");
    }
}

#[test]
fn resource_values_cannot_be_destructured_by_a_struct_pattern() {
    for source in [
        r#"pub action destructure(input t: Token) -> u64 { match t { Token { amount } => amount } }"#,
        r#"
            pub resource Note has store, create, consume { id: u64, amount: u64 }
            pub action destructure(input note: Note) -> u64 { match note { Note { id, .. } => id } }
        "#,
        r#"
            pub resource Note has store, create, consume { id: u64, amount: u64 }
            pub action destructure(input note: Note) -> u64 { match note { Note { id, amount } => id } }
        "#,
    ] {
        rejected(source, "struct pattern cannot destructure Cell-backed resource");
    }
}

#[test]
fn a_record_literal_moves_each_cell_value_it_holds() {
    let pair = "pub struct Pair { left: Token, right: Token }";
    let error = compile(&format!(
        "{pair}
        pub action twice(input t: Token) {{
            let pair = new Pair {{ left: t, right: t }};
            let amount = pair.left.amount;
        }}"
    ))
    .expect_err("one Cell value cannot be placed twice");
    assert!(error.to_string().contains("already Consumed"), "{error}");
    rejected(
        &format!(
            "{pair}
            pub action dropped(input t: Token) {{
                new Pair {{ left: t, right: t }};
            }}"
        ),
        "cannot be discarded",
    );
}

#[test]
fn bare_consume_needs_the_consume_capability() {
    rejected(
        "pub resource Sealed has store { amount: u64 }
        pub action retire(input sealed: Sealed) { consume sealed; }",
        "missing capability 'consume'",
    );
    rejected(
        "pub resource Sealed has store { amount: u64 }
        pub action sweep(input cells: BoundedCellSet<Sealed, 2>) -> u64 {
            consume_each sealed in cells { require sealed.amount > 0; }
            return 0;
        }",
        "missing capability 'consume'",
    );
}

#[test]
fn a_bare_consume_needs_a_successor_output_on_every_success_path() {
    let missing = "without a successor output";
    // `Token` declares `burn`. That authorizes converting or proving its
    // absence; it is neither.
    rejected("pub action retire(input t: Token) { consume t; }", missing);
    accepted("pub action retire(input t: Token) { destroy_singleton_type(t); }");
    rejected(
        "pub resource Locked has store, consume { amount: u64 }
        pub action retire(input locked: Locked) { consume locked; }",
        missing,
    );
    // Converting a value into an output of another type destroys it, which
    // only a type that declares `burn` may suffer.
    accepted(
        "pub action wrap(input t: Token, output locked: LockedAsset) {
            consume t;
            create locked = LockedAsset { amount: t.amount }
        }",
    );
    rejected(
        "pub resource Sealed has store, consume { amount: u64 }
        pub action wrap(input sealed: Sealed, output locked: LockedAsset) {
            consume sealed;
            create locked = LockedAsset { amount: sealed.amount }
        }",
        "which requires the `burn` capability",
    );
    // Naming the output without producing it is not a destination.
    rejected("pub action wrap(input t: Token, output locked: LockedAsset) { consume t; }", missing);
    rejected("pub action drop(input t: Token) { consume t; create Spare { amount: 42 }; }", missing);
    rejected(
        "pub action wrap(input t: Token, input other: Token) {
            consume t;
            consume other;
            create Spare { amount: t.amount };
        }",
        missing,
    );
    rejected(
        "pub action wrap(input t: Token, output locked: LockedAsset) {
            consume t;
            require locked.amount == 1;
        }",
        missing,
    );
    accepted(
        "pub action wrap(input t: Token, output locked: LockedAsset) {
            let amount = t.amount;
            consume t;
            require locked.amount == amount;
        }",
    );
    // A value that continues into an output of its type is a transfer.
    accepted(
        "pub resource Locked has store, consume { amount: u64 }
        pub action transfer(input locked: Locked, output next: Locked) {
            consume locked;
            create next = Locked { amount: locked.amount }
        }",
    );
    rejected(
        "pub resource NonBurnable has store, consume { amount: u64 }
        pub action retire(input t: NonBurnable) { destroy_singleton_type(t); }",
        "missing [burn]",
    );
    rejected(
        "fn discard() {
            let spare = create Token { amount: 1 };
            consume spare;
        }",
        "a function cannot own the disposition",
    );
}

#[test]
fn a_successor_on_one_path_does_not_account_for_a_consume_on_another() {
    let missing = "without a successor output";
    // The returning branch succeeds with nothing continuing `t`.
    rejected(
        "pub action route(input t: Token, witness retire: bool) -> u64 {
            consume t;
            if retire { return 0; } else { create Token { amount: t.amount }; }
            0
        }",
        missing,
    );
    // The fall-through path never creates the output.
    rejected(
        "pub action route(input t: Token, witness keep: bool) -> u64 {
            consume t;
            if keep { create Token { amount: t.amount }; }
            0
        }",
        missing,
    );
    // A path that cannot succeed owes nothing.
    accepted(
        "pub action route(input t: Token, witness retire: bool) -> u64 {
            consume t;
            if retire { require false; }
            create Token { amount: t.amount };
            0
        }",
    );
    // A short-circuited operand may never run.
    rejected(
        "pub action route(input t: Token, witness keep: bool) -> u64 {
            consume t;
            let kept = keep && { create Token { amount: t.amount }; true };
            0
        }",
        missing,
    );
    // An output that already exists makes a later consume a transfer.
    accepted(
        "pub action route(input a: Token) -> u64 {
            create Token { amount: a.amount };
            consume a;
            0
        }",
    );
    // The output the path converts into may precede the consume.
    accepted(
        "pub action wrap(input t: Token, output locked: LockedAsset) {
            let amount = t.amount;
            create locked = LockedAsset { amount: amount };
            consume t;
        }",
    );
    // A conversion on one branch leaves the other branch without one.
    rejected(
        "pub action wrap(input t: Token) {
            let amount = t.amount;
            consume t;
            if amount > 0 { create Spare { amount: amount }; }
        }",
        missing,
    );
    rejected(
        "pub action wrap(input t: Token) {
            let amount = t.amount;
            consume t;
            if amount > 0 { create Spare { amount: amount }; } else { create Spare { amount: 0 }; }
        }",
        missing,
    );
    accepted(
        "pub action wrap(input t: Token) {
            let amount = t.amount;
            consume t;
            if amount > 0 { create Spare { amount: amount }; } else { create Spare { amount: t.amount }; }
        }",
    );
}

#[test]
fn a_conversion_requires_a_value_source_on_every_successful_field_path() {
    let wrap = |value: &str| {
        format!(
            "pub action wrap(input t: Token, witness choice: u64) {{
            let amount = t.amount;
            consume t;
            create Spare {{ amount: {value} }};
        }}"
        )
    };
    let missing = "without a successor output";
    for field in [
        "if choice > 0 { amount } else { 0 }",
        "if amount > 0 { 1 } else { 0 }",
        "match choice { 0 => 0, _ => amount, }",
        "1 + (if choice > 0 { 0 } else { amount })",
        "{ let unused = amount; 0 }",
        "{ let x = if choice > 0 { amount } else { 0 }; x }",
    ] {
        rejected(&wrap(field), missing);
    }
    rejected(
        "pub action wrap(input t: Token, witness choice: bool, output next: LockedAsset) {
            let picked = if choice { t.amount } else { 0 };
            consume t;
            require next.amount == picked;
        }",
        missing,
    );
    for field in [
        "if choice > 0 { amount } else { t.amount }",
        "match choice { 0 => amount, _ => t.amount, }",
        "if choice > 0 { require false; 0 } else { amount }",
        "{ let x = amount; x }",
    ] {
        accepted(&wrap(field));
    }
}

#[test]
fn only_an_explicit_absence_proof_retires_a_consumed_value() {
    let missing = "without a successor output";
    // The type-wide proof covers values consumed earlier on the path.
    accepted(
        "pub action retire(input t: Token, input spare: Token) {
            consume t;
            destroy_singleton_type(spare);
        }",
    );
    accepted(
        "pub action retire(input t: Token, input spare: Token) {
            consume t;
            retire spare {
                absence = singleton_type;
            }
        }",
    );
    // An identity policy speaks for its own operand alone.
    rejected(
        "pub action retire(input t: Token, input spare: Token) {
            consume t;
            destroy_instance(spare, identity_field = amount);
        }",
        missing,
    );
    // A proof on one path leaves the other path unanswered.
    rejected(
        "pub action retire(input t: Token, input spare: Token, witness retire: bool) -> u64 {
            consume t;
            if retire { destroy_singleton_type(spare); } else { consume spare; }
            0
        }",
        missing,
    );
}

/// The absence proof is a statement about the outputs of the path: a path
/// that also has an output of that type, declared or created, contradicts it,
/// and the runtime scan would refuse every such transaction.
#[test]
fn an_absence_proof_contradicts_an_output_of_the_same_type() {
    let declared = "proves that no output of type 'Token' exists on a path that already has one";
    rejected(
        "pub action roll(input before: Token, output after: Token) {
            let amount = before.amount;
            destroy_singleton_type(before);
            create after = Token { amount }
        }",
        declared,
    );
    rejected(
        "pub action roll(input before: Token) -> Token {
            let amount = before.amount;
            destroy_singleton_type(before);
            create Token { amount }
        }",
        declared,
    );
    rejected(
        "pub action roll(input before: Token) {
            let amount = before.amount;
            destroy_singleton_type(before);
            create Token { amount }
        }",
        "proves that no output of type 'Token' exists and then produces one on the same path",
    );
    // A proof on every branch is still a statement of the path that follows.
    rejected(
        "pub action roll(input before: Token, witness retire: bool) {
            if retire { destroy_singleton_type(before); } else { destroy_singleton_type(before); }
            create Token { amount: before.amount }
        }",
        "and then produces one on the same path",
    );
    // An output of another type does not contradict the proof.
    accepted(
        "pub action wrap(input t: Token, output locked: LockedAsset) {
            let amount = t.amount;
            destroy_singleton_type(t);
            create locked = LockedAsset { amount }
        }",
    );
}

#[test]
fn destruction_policies_must_name_the_identity_and_fields_of_their_value() {
    for (statement, expected) in [
        ("destroy_unique(t, identity = script_args);", "identity must be ckb_type_id"),
        ("destroy_instance(t, identity_field = missing);", "does not exist on type 'Token'"),
        ("burn_amount(t, field = missing);", "does not exist on type 'Token'"),
    ] {
        rejected(&format!("pub action retire(input t: Token) {{ {statement} }}"), expected);
    }
    rejected(
        "pub resource Sealed has store, consume, burn { amount: u64, owner: Address }
        pub action retire(input sealed: Sealed) { burn_amount(sealed, field = owner); }",
        "must be a numeric amount",
    );
    rejected(
        "pub resource Note has store, consume, burn identity(field(id)) { id: u64, amount: u64 }
        pub action retire(input note: Note) { destroy_instance(note, identity_field = amount); }",
        "declares identity by field 'id'",
    );
}
