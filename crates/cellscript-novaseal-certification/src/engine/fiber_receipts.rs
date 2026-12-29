//! Operator receipts on Fiber workflow executions.
//!
//! A report says its workflows passed. The only part of it a reader can check
//! without trusting the report is a signature: the operator's Ed25519 key over
//! the schema, the suite and the execution record.
use ring::signature::{UnparsedPublicKey, ED25519};
use serde_json::Value;
use std::fmt::Write as _;

pub(super) const RECEIPT_SCHEMA: &str = "cellscript-fiber-execution-receipt-v1";

/// The operator's Ed25519 public key, 32 bytes in hex.
const RECEIPT_TRUST_ROOT_VARIABLE: &str = "CELLSCRIPT_FIBER_RECEIPT_TRUST_ROOT";

/// The public half of the key pair `cellscript-tools` commits for its unit
/// tests. Its private half is published with it, so a root equal to it admits
/// forged receipts: it is refused wherever a receipt carries a claim.
pub(super) const FIXTURE_RECEIPT_TRUST_ROOT: [u8; 32] = [
    0xe0, 0x18, 0xa9, 0x8f, 0x10, 0x94, 0xa7, 0x6e, 0xb8, 0xe1, 0x12, 0x9a, 0x0f, 0x96, 0x1a, 0xcb, 0xb7, 0x9e, 0x77, 0x2e, 0x88,
    0x8b, 0x6f, 0x71, 0xa6, 0x53, 0xdf, 0x50, 0x7b, 0xb9, 0x7f, 0x99,
];

/// The operator key receipts are verified against. `None` when no operator
/// key is configured: then no receipt can be verified and no pass claim counts.
pub(super) fn receipt_trust_root() -> Option<Vec<u8>> {
    parse_receipt_trust_root(&std::env::var(RECEIPT_TRUST_ROOT_VARIABLE).ok()?)
}

pub(super) fn parse_receipt_trust_root(text: &str) -> Option<Vec<u8>> {
    let root = hex::decode(text.trim()).ok()?;
    (root.len() == 32 && root != FIXTURE_RECEIPT_TRUST_ROOT).then_some(root)
}

/// The bytes a receipt signature commits to, as `cellscript-tools` builds
/// them: the schema, the suite, and the execution record with any prior
/// receipt removed.
pub(super) fn receipt_message(suite: &str, execution: &Value) -> Option<Vec<u8>> {
    let mut unsigned = execution.clone();
    unsigned.as_object_mut()?.remove("receipt");
    unsigned.sort_all_objects();
    let json = serde_json::to_string(&unsigned).ok()?;
    let mut escaped = String::with_capacity(json.len());
    for character in json.chars() {
        if character.is_ascii() {
            escaped.push(character);
        } else {
            for unit in character.encode_utf16(&mut [0u16; 2]) {
                write!(escaped, "\\u{unit:04x}").ok();
            }
        }
    }
    Some(format!("{RECEIPT_SCHEMA}:{suite}:{escaped}").into_bytes())
}

/// Whether `execution` carries a receipt the operator signed for `suite`.
/// `false` covers a missing, malformed, foreign-key, cross-suite and
/// tampered-body receipt alike.
pub(super) fn receipt_signature_valid(root: &[u8], suite: &str, execution: &Value) -> bool {
    if execution.pointer("/receipt/schema").and_then(Value::as_str) != Some(RECEIPT_SCHEMA) {
        return false;
    }
    let Some(signature) = execution.pointer("/receipt/signature").and_then(Value::as_str).and_then(|text| hex::decode(text).ok())
    else {
        return false;
    };
    let Some(message) = receipt_message(suite, execution) else { return false };
    UnparsedPublicKey::new(&ED25519, root).verify(&message, &signature).is_ok()
}

#[test]
fn receipt_wire_bytes_match_workflow_runner() {
    let execution = serde_json::json!({"z": [{"b": "中", "a": 1}], "receipt": null, "a": "🍎"});
    assert_eq!(
        receipt_message("test", &execution).unwrap(),
        br#"cellscript-fiber-execution-receipt-v1:test:{"a":"\ud83c\udf4e","z":[{"a":1,"b":"\u4e2d"}]}"#
    );
}
