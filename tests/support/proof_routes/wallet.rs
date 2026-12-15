// SPDX-License-Identifier: MIT
//! Compare a stateless generated wallet with every prefix of a checked
//! session. The fixture verifies all signatures again during native replay.
use super::*;
use cellscript_ckb_adapter::signing::ProofPreflight;
use serde_json::json;
use std::{
    path::Path,
    process::{Command, Stdio},
};

pub(super) fn compare(
    sdk: &Path,
    policy: &Policy<'_>,
    input: &Cell,
    preflight: &ProofPreflight<'_>,
    signed: &ProofSession<'_, Policy<'_>>,
) {
    let tx = signed.unsigned();
    let mut session = ProofSession::new(policy, signed.preparation(), tx, std::slice::from_ref(input)).unwrap();
    let binding = session.wallet_binding(preflight).unwrap();
    assert!(signed.wallet_binding(preflight).is_err());
    let hex = |b: &[u8]| format!("0x{}", hex::encode(b));
    let routes = [SINGLE, JOINT].map(|id| {
        let calls = policy.route_calls(id).unwrap();
        calls
            .iter()
            .zip(policy.packet.members(id))
            .map(|(call, (_, domain))| {
                let member = &call.member;
                json!({
                    "site":call.site, "member":{"algorithm":member.algorithm,"key":hex(&member.key),
                        "verifier":hex(&member.verifier),"encoding":member.encoding},
                    "placeholder":96, "personalization":domain,"prefix":[], "suffix":[]
                })
            })
            .collect::<Vec<_>>()
    });
    let root = policy.packet.branch(&signed.responses()[0].seal).unwrap();
    let selected = usize::from(root == JOINT);
    let calls = policy.route_calls(root).unwrap();
    let mut stages = Vec::new();
    for (i, response) in signed.responses().iter().enumerate() {
        assert_eq!(session.ready().unwrap().as_slice(), std::slice::from_ref(&response.request));
        let before = session.progress().unwrap();
        session.submit(response.clone()).unwrap();
        let raw = if let Some(call) = calls.get(i) {
            call.member.encoding.decode(&response.seal).unwrap()
        } else {
            response.seal.as_slice()
        };
        stages.push(json!({
            "before":before, "request":response.request, "id":response.request.commitment().unwrap(),
            "seal":response.seal, "proof":raw
        }));
    }
    assert_eq!(session.candidate().data().as_slice(), signed.candidate().data().as_slice());
    let data = json!({
        "binding":binding, "routes":routes, "selected":selected, "stages":stages,
        "keys":[x(SINGLE), x(JOINT)], "sameKey":policy.packet == Packet::SameKey,
        "unsigned":hex(tx.data().as_slice()), "signed":hex(signed.candidate().data().as_slice()),
        "final":signed.progress().unwrap(),
        "cell":{"out_point":hex(input.out_point.as_slice()), "output":hex(input.output.as_slice()), "data":hex(&input.data)}
    });
    fs::write(sdk.join("proof-wallet.mjs"), include_str!("wallet.mjs")).unwrap();
    let mut child = Command::new("node")
        .current_dir(sdk)
        .args(["--experimental-strip-types", "proof-wallet.mjs"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), &data).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}
