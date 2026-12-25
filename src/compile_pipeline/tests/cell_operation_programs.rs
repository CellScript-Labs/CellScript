const CREATE_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
}

pub action mint(witness owner: Address) -> Token {

        let token = create Token {
            amount: 42,
        } with_lock(owner);
        return token;
}
"#;

const CREATE_VERIFY_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
}

pub action issue() -> Token {

        let token = create Token {
            amount: 42,
        };
        return token;
}
"#;

const CREATE_UNSUPPORTED_OUTPUT_EXPR_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
}

pub action issue(witness amount: u64) -> Token {

        let token = create Token {
            amount: amount * 2,
        };
        return token;
}
"#;

const CREATE_DUPLICATE_FIELD_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
}

pub action issue() -> Token {

        return create Token {
            amount: 1,
            amount: 2,
        };
}
"#;

const CREATE_MISSING_FIELD_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
    owner: Address,
}

pub action issue(witness owner: Address) -> Token {

        return create Token {
            amount: 1,
        };
}
"#;

const CREATE_UNKNOWN_FIELD_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
}

pub action issue() -> Token {

        return create Token {
            amount: 1,
            owner: Address::zero(),
        };
}
"#;

const CREATE_FIELD_TYPE_MISMATCH_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
}

pub action issue() -> Token {

        return create Token {
            amount: false,
        };
}
"#;

const CREATE_STRUCT_TARGET_PROGRAM: &str = r#"
module test;

pub struct Snapshot {
    amount: u64,
}

pub action bad() -> Snapshot {

        return create Snapshot {
            amount: 1,
        };
}
"#;

const CONSUME_NON_CELL_PROGRAM: &str = r#"
module test;

pub struct Snapshot {
    amount: u64,
}

pub action bad(witness snapshot: Snapshot) -> u64 {

        consume snapshot;
        return 0;
}
"#;

const CONSUME_NON_NAMED_CELL_PROGRAM: &str = r#"
module test;

pub resource Token {
    amount: u64,
}

pub action bad(token: Token) -> u64 {

        consume if true { token } else { token };
        return 0;
}
"#;

const IF_BOTH_BRANCHES_CONSUME_PROGRAM: &str = r#"
module test;

pub resource Token has consume, burn {
    amount: u64,
}

pub action burn(input token: Token, witness flag: bool) {

        if flag {
            consume token;
        } else {
            consume token;
        }
        create Token { amount: token.amount }
}
"#;

const IF_PARTIAL_BRANCH_CONSUME_PROGRAM: &str = r#"
module test;

pub resource Token has consume, burn {
    amount: u64,
}

pub action burn(input token: Token, witness flag: bool) {

        if flag {
            consume token;
        }
        consume token;
}
"#;

const IF_MISMATCHED_BRANCH_CONSUME_PROGRAM: &str = r#"
module test;

pub resource Token has consume, burn {
    amount: u64,
}

pub action burn(input token: Token, witness flag: bool) {

        if flag {
            consume token;
        } else {
            let amount = token.amount;
        }
        consume token;
}
"#;

const CONSUME_DESTROY_PROGRAM: &str = r#"
module test;

pub resource Token has consume, burn {
    amount: u64,
}

pub action burn(input a: Token, input b: Token) {

        consume a;
        destroy_singleton_type(b);
}
"#;

const PARAM_FIELD_PROGRAM: &str = r#"
module test;

pub struct Snapshot {
    amount: u64,
}

pub action inspect(witness snapshot: Snapshot) -> u64 {

        return snapshot.amount;
}
"#;

const FIXED_BYTE_FIELD_COMPARISON_PROGRAM: &str = r#"
module test;

pub resource Token has consume, burn {
    symbol: [u8; 8],
}

pub action same_symbol(input left: Token, input right: Token) -> bool {

        let same = left.symbol == right.symbol;
        destroy_singleton_type(left);
        destroy_singleton_type(right);
        return same;
}
"#;

const PACKED_SCALAR_FIELD_PROGRAM: &str = r#"
module test;

pub resource Flags {
    enabled: bool,
    nonce: u32,
}

pub action inspect() -> u32 {

        let flags = read_ref::<Flags>();
        let enabled = flags.enabled;
        return flags.nonce;
}
"#;

const CREATE_SCALAR_VERIFY_PROGRAM: &str = r#"
module test;

pub resource Flags {
    enabled: bool,
    nonce: u32,
}

pub action issue(witness nonce: u32) -> Flags {

        let enabled = true;
        let out = create Flags {
            enabled: enabled,
            nonce: nonce,
        };
        return out;
}
"#;

const CONSUME_CREATE_SCALAR_ALIAS_PROGRAM: &str = r#"
module test;

pub resource Flags has consume {
    enabled: bool,
    nonce: u32,
}

pub action pass(input flags: Flags) -> Flags {

        let enabled = flags.enabled;
        let nonce = flags.nonce;
        consume flags;
        let out = create Flags {
            enabled: enabled,
            nonce: nonce,
        };
        return out;
}
"#;

const READ_REF_FIELD_PROGRAM: &str = r#"
module test;

pub resource Config {
    threshold: u64,
}

pub action inspect() -> u64 {

        let cfg = read_ref::<Config>();
        return cfg.threshold;
}
"#;

const READ_REF_STRUCT_TARGET_PROGRAM: &str = r#"
module test;

pub struct Snapshot {
    amount: u64,
}

pub action bad() -> u64 {

        let snapshot = read_ref::<Snapshot>();
        return snapshot.amount;
}
"#;
