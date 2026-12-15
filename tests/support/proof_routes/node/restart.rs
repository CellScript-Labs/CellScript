// SPDX-License-Identifier: MIT
//! Reconstruct the extended wallet request in a different process. The
//! parent supplies trusted commitments separately from the files.
use super::*;
use cellscript_ckb_adapter::signing::{Checkpoint, Stage};

pub(super) const JOB: &str = "CELLSCRIPT_PROOF_WALLET_RESTART";
const ARTIFACT: [&str; 4] = ["app.elf", "checked.meta.json", "checked.lowering.json", "checked.sourcemap.json"];

pub(super) fn authorize(
    packet: Packet,
    rpc: &str,
    builder: &Path,
    unsigned: &TransactionView,
    prior: &Checkpoint,
    saved: &Checkpoint,
    request: Request,
) -> Response {
    let job = tempfile::tempdir().unwrap();
    let dir = job.path();
    let sdk = builder.file_name().unwrap().to_str().unwrap();
    let root = builder.parent().unwrap();
    // Retain the admitted source coordinates. Recompiling an identical
    // package elsewhere gives different metadata and a different request.
    for file in ARTIFACT {
        fs::copy(root.join(file), dir.join(file)).unwrap();
    }
    let mut child = Command::new(std::env::current_exe().unwrap());
    if sdk == "sdk" {
        child.env("PROOF_PACKAGE", root.join("app"));
        for file in ["app.meta.json", "bundle.json"] {
            fs::copy(root.join(file), dir.join(file)).unwrap();
        }
    } else {
        fs::copy(root.join("checked-bundle.json"), dir.join("checked-bundle.json")).unwrap();
        child.env_remove("PROOF_PACKAGE");
    }
    fs::create_dir(dir.join(sdk)).unwrap();
    let manifest = "cellscript-builder-manifest.json";
    fs::copy(builder.join(manifest), dir.join(sdk).join(manifest)).unwrap();
    fs::write(dir.join("unsigned"), unsigned.data().as_slice()).unwrap();
    fs::write(dir.join("prior"), &prior.bytes).unwrap();
    fs::write(dir.join("current"), &saved.bytes).unwrap();
    let test = match packet {
        Packet::Fixed => "proof_routes::node::fixed_proofs_on_a_pinned_node",
        Packet::Framed => "proof_routes::node::framed_proofs_on_a_pinned_node",
        Packet::SameKey => "proof_routes::node::same_key_proofs_on_a_pinned_node",
    };
    let output = child
        .args(["--exact", test, "--ignored", "--test-threads=1"])
        .env(JOB, dir)
        .env("PROOF_RPC", rpc)
        .env("PROOF_BUILDER", sdk)
        .env("PROOF_PRIOR", &prior.commitment)
        .env("PROOF_CURRENT", &saved.commitment)
        .env("PROOF_REQUEST", request.commitment().unwrap())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    let response: Response = serde_json::from_slice(&fs::read(dir.join("response")).unwrap()).unwrap();
    assert_eq!(response.request, request);
    eprintln!("resumed {packet:?} {sdk} approvals {} request {}", request.writer, request.commitment().unwrap());
    response
}

pub(super) fn resume(packet: Packet, dir: &Path) {
    let rpc = std::env::var("PROOF_RPC").unwrap();
    let sdk = std::env::var("PROOF_BUILDER").unwrap();
    let port = rpc.strip_prefix("http://127.0.0.1:").unwrap().parse::<u16>().unwrap();
    let client = CkbRpcClient::new(&format!("http://127.0.0.1:{port}"));
    let unsigned = fs::read(dir.join("unsigned")).unwrap();
    let raw = packed::Transaction::from_slice(&unsigned).unwrap().raw();
    let dep = |i| live(&client, raw.cell_deps().get(i).unwrap().out_point());
    let cells = WalletDeployment {
        app: dep(0),
        child: dep(1),
        sighash: dep(2),
        secp: dep(3),
        input: live(&client, raw.inputs().get(0).unwrap().previous_output()),
    };
    let verifier = hash(&cells.child.data);
    assert_eq!(hex::encode(verifier), CHILD);
    let mut context = Context::new_with_deterministic_rng();
    for cell in [&cells.app, &cells.child, &cells.sighash, &cells.secp, &cells.input] {
        context.create_cell_with_out_point(cell.out_point.clone(), cell.output.clone(), cell.data.clone());
    }
    let source = std::env::var("PROOF_PACKAGE").ok().map(|path| {
        crate::compile_ordinary_module(
            camino::Utf8Path::new(&path),
            "dev",
            Default::default(),
            crate::EntrySelection::Action("verify".into()),
        )
        .unwrap()
    });
    assert_eq!(source.is_some(), sdk == "sdk");
    let prepare =
        |tag| extension::Prepared::load(dir, &sdk, tag, source.as_ref(), |tx, evidence| live_preparation(&client, tx, evidence));
    let before = prepare(b"left");
    let after = prepare(b"next");
    assert_eq!(after.tx.data().as_slice(), unsigned);
    assert_eq!(before.tx.hash(), after.tx.hash());
    let files = ARTIFACT.map(|name| fs::read(dir.join(name)).unwrap());
    assert_eq!(files[0], cells.app.data);
    let program = admit(files.each_ref().map(Vec::as_slice));
    let script = cells.input.output.type_().to_opt().unwrap();
    let policy = Policy {
        packet,
        context: &context,
        deployment: ProofDeployment { sites: &after.sites, program: &program, loaded: &cells.app.data, script: &script },
        child: verifier,
        lock: cells.input.output.lock(),
    };
    let inputs = std::slice::from_ref(&cells.input);
    let start = || ProofSession::new(&policy, &after.prep, &after.tx, inputs).unwrap();
    let prior = fs::read(dir.join("prior")).unwrap();
    let prior_id = std::env::var("PROOF_PRIOR").unwrap();
    let saved = fs::read(dir.join("current")).unwrap();
    let id = std::env::var("PROOF_CURRENT").unwrap();
    // The old checkpoint is genuine and complete for the same raw hash.
    // It cannot supply the wallet approval for the revised group head.
    let old_policy = before.bind(&policy);
    let old = ProofSession::new(&old_policy, &before.prep, &before.tx, inputs).unwrap().resume(&prior, &prior_id).unwrap();
    assert!(old.ready().unwrap().is_empty());
    for (bytes, expected, reason) in [
        (&prior, &prior_id, "unknown checkpoint route"),
        (&prior, &id, "stale signing checkpoint"),
        (&saved, &prior_id, "stale signing checkpoint"),
    ] {
        let error = start().resume(bytes, expected).err().expect("accepted another checkpoint");
        assert_eq!(error.to_string(), reason);
    }

    let fresh = start();
    let first = fresh.ready().unwrap().remove(0);
    let preflight = fresh
        .review_first(
            &policy.deployment,
            &first,
            |tx| policy.controls(tx),
            |tx, script, trace| policy.observe(tx, script, trace, Observation::Actual),
        )
        .unwrap();
    let mut session = start().resume(&saved, &id).unwrap();
    assert_eq!(session.progress().unwrap().stage, Stage::PartiallyAuthorized);
    assert_eq!(session.checkpoint().unwrap().bytes, saved);
    assert_eq!(extra_lock(session.candidate()), extra_lock(old.candidate()));
    let [wallet]: [Request; 1] = session.ready().unwrap().try_into().unwrap();
    assert_eq!(wallet.writer, session.responses().len());
    assert_eq!(wallet.commitment().unwrap(), std::env::var("PROOF_REQUEST").unwrap());
    assert_eq!(wallet.message.digest().unwrap(), wallet_digest(session.candidate()));
    assert_ne!(wallet.message, old.responses().last().unwrap().request.message);
    session
        .review_type(
            &preflight,
            ProofStage::Wallet(&wallet),
            |tx, proof| policy.calls(tx, proof),
            |tx, script, trace| policy.observe(tx, script, trace, Observation::Actual),
        )
        .unwrap();
    let response = sign(packet, wallet, WALLET);
    session.submit(response.clone()).unwrap();
    let finalized = session.finish().unwrap();
    assert_eq!(finalized.receipt().artifact_assurance, after.prep.artifact_assurance);
    fs::write(dir.join("response"), serde_json::to_vec(&response).unwrap()).unwrap();
}
