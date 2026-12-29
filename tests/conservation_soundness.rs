//! `resource-conservation = checked-runtime` is a claim that on-chain code
//! preserves a resource. It is made only for arithmetic that cannot wrap,
//! values that still are the consumed Input's, and checks that hold on every
//! path into the create.
use cellscript::{compile, CellScriptEdition, CompileOptions};

const PRELUDE: &str = "pub resource Token has consume { amount: u64 }\npub resource Coin has consume { amount: u64, symbol: [u8; 8] }";
const MAX_MINUS_RIGHT: &str = "require left_amount <= 18446744073709551615 - right_amount;";

fn compile_program(body: &str) -> cellscript::CompileResult {
    compile(
        &format!("module conservation_soundness;\n{PRELUDE}\n{body}"),
        CompileOptions {
            edition: CellScriptEdition::Edition2027,
            target: Some("riscv64-elf".into()),
            target_profile: Some("ckb".into()),
            ..Default::default()
        },
    )
    .unwrap_or_else(|error| panic!("program must compile: {error}\n{body}"))
}

/// Status and detail of the one resource-conservation claim of `body`.
fn conservation(body: &str) -> (String, String) {
    let result = compile_program(body);
    let action = &result.metadata.actions[0];
    let obligation = action
        .verifier_obligations
        .iter()
        .find(|obligation| obligation.feature.starts_with("resource-conservation:"))
        .expect("the action consumes and creates a resource");
    (obligation.status.clone(), obligation.detail.clone())
}

fn checked(body: &str, claim: &str) {
    let (status, detail) = conservation(body);
    assert_eq!(status, "checked-runtime", "{body}\n=> {detail}");
    assert!(detail.contains(claim), "{body}\n=> {detail}");
}

fn unproven(body: &str) {
    let (status, detail) = conservation(body);
    assert_eq!(status, "runtime-required", "{body}\n=> {detail}");
}

/// Two consumed Tokens become one whose amount is `sum`.
fn merge(sum: &str, guard: &str) -> String {
    format!(
        "pub action merge(input left: Token, input right: Token, witness tip: u64, witness ok: bool) -> Token {{
            let left_amount = left.amount;
            let right_amount = right.amount;
            {guard}
            let total = {sum};
            consume left;
            consume right;
            let out = create Token {{ amount: total }};
            return out;
        }}"
    )
}

/// One consumed Token becomes the remainder plus one Token per subtraction.
fn split(remainder: &str, guards: &[&str], outputs: &[&str]) -> String {
    let tokens = outputs.len() + 1;
    let created = outputs
        .iter()
        .enumerate()
        .map(|(index, operand)| format!("let part{index} = create Token {{ amount: {operand} }};"))
        .collect::<Vec<_>>()
        .join("\n        ");
    let returned = (0..outputs.len()).map(|index| format!("part{index}")).collect::<Vec<_>>().join(", ");
    format!(
        "pub action split(input token: Token, witness fee: u64, witness tip: u64) -> ({}) {{
            let amount = token.amount;
            {}
            let remaining = {remainder};
            consume token;
            let change = create Token {{ amount: remaining }};
            {created}
            return (change, {returned});
        }}",
        vec!["Token"; tokens].join(", "),
        guards.join("\n            "),
    )
}

/// One consumed Token becomes one whose amount is `amount`.
fn update(amount: &str) -> String {
    format!(
        "pub action update(input token: Token) -> Token {{
            consume token;
            let out = create Token {{ amount: {amount} }};
            return out;
        }}"
    )
}

#[test]
fn a_constant_addend_is_not_the_consumed_amount() {
    unproven(&merge("left_amount + right_amount + 1000000", MAX_MINUS_RIGHT));
    unproven(&split("(amount + 1000000) - fee", &["require amount >= fee;"], &["fee"]));
}

#[test]
fn wrapping_u64_arithmetic_needs_a_bound_that_every_path_proved() {
    // `u64` sums and differences wrap silently in RV64.
    for guard in [
        "",
        "require ok;",
        "if ok { require left_amount <= 18446744073709551615 - right_amount; }",
        "require left_amount <= 18446744073709551615 - right_amount || ok;",
        // Bounds a different value than the one that is added.
        "require left_amount <= 18446744073709551615 - tip;",
        "require tip <= 18446744073709551615 - right_amount;",
    ] {
        unproven(&merge("left_amount + right_amount", guard));
    }
    for guards in [
        vec![],
        vec!["require amount >= tip;"],
        vec!["if tip > 0 { require amount >= fee; }"],
        vec!["require amount >= fee || tip == 0;"],
        // The second difference can still underflow.
        vec!["require amount >= fee;"],
    ] {
        unproven(&split("amount - fee - tip", &guards, &["fee", "tip"]));
    }
}

#[test]
fn bounds_that_dominate_the_create_certify_the_arithmetic() {
    const SUM: &str = "left_amount + right_amount";
    for (sum, guard, claim) in [
        (SUM, MAX_MINUS_RIGHT, "merged into one created Output"),
        (SUM, "require 18446744073709551615 - right_amount >= left_amount;", "merged"),
        (SUM, "let bound = 18446744073709551615 - right_amount; require left_amount < bound;", "merged"),
        // The wrapped sum is below its addends.
        ("partial", "let partial = left_amount + right_amount; require partial >= left_amount;", "merged"),
        (SUM, "require ok && left_amount <= 18446744073709551615 - right_amount;", "merged"),
        // A bound checked after the add, and after another `require`, still
        // holds where the create runs.
        ("partial", "let partial = left_amount + right_amount; require ok; require partial >= left_amount;", "merged"),
        // Checked `u128`: the cast fails unless the sum fits `u64`.
        ("((left_amount as u128) + (right_amount as u128)) as u64", "", "merged"),
    ] {
        checked(&merge(sum, guard), claim);
    }
    checked(
        "pub action merge3(input a: Token, input b: Token, input c: Token) -> Token {
            let x = a.amount;
            let y = b.amount;
            require x <= 18446744073709551615 - y;
            let partial = x + y;
            require partial <= 18446744073709551615 - c.amount;
            let total = partial + c.amount;
            consume a;
            consume b;
            consume c;
            let out = create Token { amount: total };
            return out;
        }",
        "3 consumed 'Token' Inputs are merged",
    );
    for (remainder, guards, outputs, claim) in [
        ("amount - fee", vec!["require amount >= fee;"], vec!["fee"], "split across 2 created Outputs"),
        ("amount - fee", vec!["require fee <= amount;"], vec!["fee"], "split"),
        // A literal subtrahend is bounded by a literal comparison.
        ("amount - 5", vec!["require amount >= 5;"], vec!["5"], "split"),
        (
            "amount - fee - tip",
            vec!["require amount >= fee;", "require amount - fee >= tip;"],
            vec!["fee", "tip"],
            "split across 3 created Outputs",
        ),
    ] {
        checked(&split(remainder, &guards, &outputs), claim);
    }
    checked(
        "pub action split_u128(input token: Token, witness fee: u64) -> (Token, Token) {
            let amount = token.amount;
            let remaining = ((amount as u128) - (fee as u128)) as u64;
            consume token;
            let change = create Token { amount: remaining };
            let paid_fee = create Token { amount: fee };
            return (change, paid_fee);
        }",
        "split across 2 created Outputs",
    );
}

#[test]
fn an_updated_successor_cannot_invent_or_double_its_amount() {
    for amount in ["999999999", "1 + 1", "token.amount - 1", "token.amount + token.amount", "2 * token.amount"] {
        unproven(&update(amount));
    }
    // A literal read through a local is still a literal.
    unproven(&update("reset").replace("consume token;", "let reset = 0;\n        consume token;"));
    // A reviewed increment names the consumed Input's field once: the create's
    // field check verifies `out.amount == token.amount + 1` on chain.
    for amount in ["token.amount + 1", "1 + token.amount", "token.amount + 1 + 2"] {
        checked(&update(amount), "with verifier-checked field updates derived from the consumed Input");
    }
    // A `transition` assigns a constant to the flow-state field. The state
    // graph checks that assignment; it is not a quantity.
    let order = |assignment: &str, created: &str| {
        format!(
            "pub resource Order has consume {{ amount: u64, state: u8 }}
            flow Order.state {{ initial Open; terminal Closed; Open -> Closed; }}
            pub action {assignment}(input order: Order,  output next: Order) {{
                {created}
            }}"
        )
    };
    checked(
        &order(
            "close",
            "transition order.state: Open -> next.state: Closed;
            consume order;
            create next = Order { amount: order.amount, state: Closed }",
        ),
        "preserved into one created Output",
    );
    // The same constant on a field that carries no state graph is a reset.
    unproven(
        "pub resource Note has consume { amount: u64, flags: u8 }
        pub action reset(input note: Note,  output next: Note) {
            consume note;
            create next = Note { amount: note.amount, flags: 3 as u8 }
        }",
    );
    unproven(
        "pub resource Note has consume { amount: u64, flags: u8 }
        pub action reset(input note: Note,  output next: Note) {
            let flags: u8 = 3;
            consume note;
            create next = Note { amount: note.amount, flags: flags }
        }",
    );
    checked(
        "pub action transfer(input token: Token) -> Token {
            let amount = token.amount;
            let again = amount;
            consume token;
            let out = create Token { amount: again };
            return out;
        }",
        "preserved into one created Output",
    );
}

#[test]
fn a_local_that_was_reassigned_is_no_longer_the_consumed_amount() {
    for (initial, reassignment) in [
        ("token.amount", "amount = replacement;"),
        ("token.amount", "amount = 5;"),
        ("token.amount", "if ok { amount = replacement; }"),
        // The field read is the last write in block order, but not on the
        // path that skips the branch.
        ("replacement", "if ok { amount = token.amount; }"),
    ] {
        unproven(&format!(
            "pub action reassign(input token: Token, witness replacement: u64, witness ok: bool) -> Token {{
                let mut amount = {initial};
                {reassignment}
                consume token;
                let out = create Token {{ amount: amount }};
                return out;
            }}"
        ));
    }
}

#[test]
fn an_identity_check_must_hold_on_every_path_into_the_create() {
    let merge_coins = |guard: &str| {
        format!(
            "pub action merge(input left: Coin, input right: Coin, witness ok: bool) -> Coin {{
                let left_amount = left.amount;
                let right_amount = right.amount;
                {MAX_MINUS_RIGHT}
                {guard}
                let total = left_amount + right_amount;
                consume left;
                consume right;
                let out = create Coin {{ amount: total, symbol: left.symbol }};
                return out;
            }}"
        )
    };
    unproven(&merge_coins("if ok { require left.symbol == right.symbol; }"));
    for guard in [
        "require left.symbol == right.symbol;",
        "{ require left.symbol == right.symbol; }",
        "require ok && left.symbol == right.symbol;",
    ] {
        checked(&merge_coins(guard), "merged into one created Output");
    }
}
