// SPDX-License-Identifier: MIT
//! Exercise proof-selected signers on a fresh pinned node. The genesis
//! wallet dependencies and every deployed output are read back before use.
use super::*;
use crate::{devnet::CkbDevnet, package_on, wallet_bundles_from, wallet_module, wallet_script, WalletDeployment};
use cellscript_ckb_adapter::CkbSdkAcceptance;
use ckb_sdk::CkbRpcClient;
use ckb_types::H256;
use serde_json::{json, Value};
use std::{path::Path, process::Command};

#[path = "node/restart.rs"]
mod restart;

fn pinned_node() -> CkbDevnet {
    let pin: Value = serde_json::from_str(include_str!("../../../scripts/ckb_acceptance_pin.json")).unwrap();
    let repo = CkbDevnet::find_ckb_repo();
    let checked = |cmd: &mut Command| {
        let result = cmd.output().unwrap();
        assert!(result.status.success(), "failed {cmd:?}: {}", String::from_utf8_lossy(&result.stderr));
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    let revision = checked(Command::new("git").current_dir(&repo).args(["rev-parse", "HEAD"]));
    assert_eq!(revision, pin["revision"]);
    assert!(checked(Command::new("git").current_dir(&repo).args([
        "status",
        "--porcelain",
        "--untracked-files=all",
        "--",
        "test/template"
    ]))
    .is_empty());
    let version = checked(Command::new(CkbDevnet::resolve_ckb_bin(&repo)).arg("--version"));
    assert!(version.starts_with(&format!("ckb {} ({} ", pin["version"].as_str().unwrap(), &revision[..7])), "{version}");
    CkbDevnet::launch()
}

fn live(client: &CkbRpcClient, out_point: packed::OutPoint) -> Cell {
    let observed = client.get_live_cell(out_point.clone().into(), true).unwrap();
    assert_eq!(observed.status, "live");
    let cell = observed.cell.unwrap();
    let data = cell.data.unwrap();
    let content = data.content.into_bytes();
    assert_eq!(data.hash.as_bytes(), packed::CellOutput::calc_data_hash(&content).as_slice());
    Cell { out_point, output: cell.output.into(), data: content }
}

fn deploy(node: &CkbDevnet, client: &CkbRpcClient, app: &[u8], child: &[u8]) -> WalletDeployment {
    let genesis = client.get_block_by_number(0u64.into()).unwrap().unwrap();
    let system = &genesis.transactions[0].hash;
    let system_cell = |index| live(client, packed::OutPoint::new(system.pack(), index));
    let sighash = system_cell(1);
    let secp = system_cell(3);
    let (tx_hash, index, capacity) = node.collect_capacity(app.len() + child.len() + 256);
    let capacity = u64::from_str_radix(capacity.trim_start_matches("0x"), 16).unwrap();
    let lock = serde_json::to_value(ckb_testtool::ckb_jsonrpc_types::Script::from(wallet_script())).unwrap();
    let code_capacity = |bytes: &[u8]| (bytes.len() as u64 + 100) * 100_000_000;
    let funding_lock = node.get_live_cell(&tx_hash, index)["cell"]["output"]["lock"].clone();
    let outputs = [app, child].map(|bytes| json!({"lock":funding_lock,"capacity": format!("0x{:x}",code_capacity(bytes))}));
    let change = capacity - code_capacity(app) - code_capacity(child) - 100_000_000_000 - 1_000_000;
    let deploy = json!({
        "version":"0x0","cell_deps":[node.always_success_dep()],"header_deps":[],
        "inputs":[{"previous_output":{"tx_hash":tx_hash,"index":format!("0x{index:x}")},"since":"0x0"}],
        "outputs":[outputs[0],outputs[1],{"lock":lock,"capacity":format!("0x{:x}",100_000_000_000u64)},
            {"lock":funding_lock,"capacity":format!("0x{change:x}")}],
        "outputs_data":[format!("0x{}",hex::encode(app)),format!("0x{}",hex::encode(child)),"0x","0x"],"witnesses":["0x"]
    });
    let id = node.submit_and_commit(&deploy, "conditional Type, pinned CPC child and wallet");
    let tx: H256 = serde_json::from_value(json!(id)).unwrap();
    let output = |i| live(client, packed::OutPoint::new(tx.pack(), i));
    WalletDeployment { app: output(0), child: output(1), input: output(2), sighash, secp }
}

#[test]
#[ignore = "requires the pinned integration node, Co-Build CPC verifier ELF and Node.js"]
fn fixed_proofs_on_a_pinned_node() {
    conditional_signing(Packet::Fixed);
}

#[test]
#[ignore = "requires the pinned integration node, Co-Build CPC verifier ELF and Node.js"]
fn framed_proofs_on_a_pinned_node() {
    conditional_signing(Packet::Framed);
}

#[test]
#[ignore = "requires the pinned integration node, Co-Build CPC verifier ELF and Node.js"]
fn same_key_proofs_on_a_pinned_node() {
    conditional_signing(Packet::SameKey);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Create,
    Spend,
    Extend,
}

fn conditional_signing(packet: Packet) {
    if let Some(dir) = std::env::var_os(restart::JOB) {
        return restart::resume(packet, Path::new(&dir));
    }
    let child = fs::read(std::env::var_os("CELLSCRIPT_CPC_VERIFIER_ELF").unwrap()).unwrap();
    let verifier = hash(&child);
    assert_eq!(hex::encode(verifier), CHILD);
    let node = pinned_node();
    let client = CkbRpcClient::new(&node.rpc_url);
    let network = client.get_consensus().unwrap();
    let genesis = format!("0x{}", hex::encode(network.genesis_hash.as_bytes()));
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    package_on(&root.join("app"), "app", &policy_source(verifier, packet), &verifier_bindings(packet), &network.id, &genesis);
    let mut source = wallet_module(root);
    eprintln!("deploy {packet:?} at height {} on {} {genesis}", node.tip_block_number(), network.id);
    let mut cells = deploy(&node, &client, source.artifact(), &child);
    for step in [Step::Create, Step::Spend, Step::Extend] {
        assert_eq!(cells.input.output.type_().is_none(), step == Step::Create);
        let bundle = wallet_bundles_from(root, source, Some(&child), Some(&cells));
        let [compiled, independent] = sign_routes(root, &node.rpc_url, &client, &bundle, &cells.input, packet, step);
        assert_eq!(compiled.len(), if step == Step::Extend { 2 } else { 1 });
        assert_eq!(compiled.len(), independent.len());
        for (a, b) in compiled.iter().zip(&independent) {
            assert_ne!(a.evidence.artifact_assurance, b.evidence.artifact_assurance);
            for (left, right) in a.signed.iter().zip(&b.signed) {
                assert_eq!(left.transaction().data().as_slice(), right.transaction().data().as_slice());
            }
        }
        negative_controls(&client, &compiled, step, packet);
        let (routes, index) = match step {
            Step::Create | Step::Spend => (&compiled[0], 0),
            Step::Extend => (&independent[1], 1),
        };
        cells.input = commit(&node, &client, &routes.signed[index], &routes.evidence, root);
        source = bundle.source;
    }
}

fn live_preparation(client: &CkbRpcClient, tx: &TransactionView, evidence: &Materialization) -> Preparation {
    let acceptance = CkbSdkAcceptance::new(client);
    let live = acceptance.verify_protocol_bundle_live_inputs(tx, evidence).unwrap();
    let deps = acceptance.verify_protocol_bundle_live_dependencies(tx, evidence, &live).unwrap();
    cellscript_ckb_adapter::protocol_bundle_ready_to_sign_evidence(tx, evidence, &live, &deps).unwrap()
}

fn sign_routes(
    root: &Path,
    rpc: &str,
    client: &CkbRpcClient,
    bundle: &crate::WalletBundles,
    input: &Cell,
    packet: Packet,
    step: Step,
) -> [Vec<Routes>; 2] {
    let program = admit(bundle.checked.bundle());
    let script = bundle.tx.output(0).unwrap().type_().to_opt().unwrap();
    let acceptance = CkbSdkAcceptance::new(client);
    [("sdk", &bundle.tx, &bundle.evidence), ("checked-sdk", &bundle.independent_tx, &bundle.independent_evidence)].map(
        |(sdk, tx, evidence)| {
            let prep = live_preparation(client, tx, evidence);
            assert_eq!(prep, bundle.ready(tx, evidence));
            let manifest = fs::read(root.join(sdk).join("cellscript-builder-manifest.json")).unwrap();
            let sites = prep.signing_sites(&evidence.bundle_hash, "app", &manifest).unwrap();
            let policy = Policy {
                packet,
                context: &bundle.context,
                deployment: ProofDeployment { sites: &sites, program: &program, loaded: bundle.source.artifact(), script: &script },
                child: hash(&bundle.context.get_cell(&tx.cell_deps().get(1).unwrap().out_point()).unwrap().1),
                lock: input.output.lock(),
            };
            let proposals = if step == Step::Extend {
                extension::both_routes(root, bundle, sdk, &policy, input, |tx, old, saved, request| {
                    restart::authorize(packet, rpc, &root.join(sdk), tx, old, saved, request)
                })
                .into()
            } else {
                let signed = [SINGLE, JOINT].map(|route| exercise(&policy, &prep, tx, input, route, &root.join(sdk), Controls::Node));
                vec![Routes { signed, evidence: evidence.clone() }]
            };
            for (revision, proposal) in proposals.iter().enumerate() {
                for (route, signed) in [SINGLE, JOINT].into_iter().zip(&proposal.signed) {
                    let accepted =
                        acceptance.dry_run_signing_session(signed, &proposal.evidence).unwrap().test_tx_pool_accept().unwrap();
                    let receipt = accepted.evidence();
                    assert!(receipt.tx_pool_accepted && receipt.tx_pool_cycles > 0 && receipt.aggregate_dry_run_cycles > 0);
                    assert_eq!(receipt.tx_pool_cycles, receipt.aggregate_dry_run_cycles);
                    assert_eq!(receipt.signed_serialized_transaction_hash, signed.receipt().signed_serialized_transaction_hash);
                    eprintln!(
                        "accepted {packet:?} {step:?} {revision} {sdk} route {route} {} {} cycles {} {}",
                        receipt.raw_transaction_hash,
                        receipt.signed_serialized_transaction_hash,
                        receipt.aggregate_dry_run_cycles,
                        receipt.tx_pool_cycles
                    );
                }
            }
            proposals
        },
    )
}

fn with_wallet(tx: &TransactionView, seal: packed::BytesOpt) -> TransactionView {
    let head = packed::WitnessArgs::from_slice(&tx.witnesses().get(0).unwrap().raw_data()).unwrap();
    let replacement = head.as_builder().lock(seal).build();
    tx.as_advanced_builder().set_witnesses(vec![replacement.as_bytes().pack(), tx.witnesses().get(1).unwrap()]).build()
}

fn negative_controls(client: &CkbRpcClient, proposals: &[Routes], step: Step, packet: Packet) {
    let signed = &proposals.last().unwrap().signed;
    let short = signed[0].transaction();
    let joint = signed[1].transaction();
    assert_eq!(short.hash(), joint.hash());
    let reject = |tx: &TransactionView, group: &str, code: i8, script: packed::Script| {
        let err = CkbSdkAcceptance::new(client).estimate_cycles(tx).unwrap_err();
        let ckb_sdk::RpcError::Rpc(rpc) = err else { panic!("{err:?}") };
        let reason = serde_json::to_string(&rpc).unwrap();
        assert!(
            reason.contains(group)
                && reason.contains(&format!("error code {code} on page"))
                && reason.contains(&hex::encode(script.code_hash().as_slice())),
            "{reason}"
        );
        eprintln!("rejected {packet:?} {group} {code} 0x{}", hex::encode(hash(tx.data().as_slice())));
    };
    let stale =
        short.as_advanced_builder().set_witnesses(vec![short.witnesses().get(0).unwrap(), joint.witnesses().get(1).unwrap()]).build();
    reject(&stale, "Inputs[0].Lock", -31, wallet_script());
    if step == Step::Extend {
        for (old, new) in proposals[0].signed.iter().zip(signed) {
            let old = old.transaction();
            let new = new.transaction();
            assert_eq!(old.hash(), new.hash());
            assert_eq!(extra_lock(old), extra_lock(new));
            let head = packed::WitnessArgs::from_slice(&old.witnesses().get(0).unwrap().raw_data()).unwrap();
            reject(&with_wallet(new, head.lock()), "Inputs[0].Lock", -31, wallet_script());
        }
    }
    // Re-sign the standard wallet over each invalid Type proof. Otherwise a
    // failing wallet can mask a broken Type validation path.
    let group = if step == Step::Create { "Outputs[0].Type" } else { "Inputs[0].Type" };
    if packet == Packet::SameKey {
        for wrong in same_key::wrong_approvers(short, joint) {
            reject(&wrong, group, 113, wrong.output(0).unwrap().type_().to_opt().unwrap());
        }
    }
    let mut cases = vec![(short, if packet == Packet::SameKey { 113 } else { 114 }), (joint, 113)];
    if packet == Packet::Framed {
        cases.push((joint, 111));
    }
    for (tx, code) in cases {
        let mut bytes = tx.witnesses().get(1).unwrap().raw_data().to_vec();
        let index = if code == 111 { 20 + 96 } else { bytes.len() - 1 };
        bytes[index] ^= 1;
        let extra: packed::Bytes = Bytes::from(bytes).pack();
        let edited = tx.as_advanced_builder().set_witnesses(vec![tx.witnesses().get(0).unwrap(), extra]).build();
        let lock = Bytes::from(wallet_seal(wallet_digest(&edited)));
        let resigned = with_wallet(&edited, Some(lock).pack());
        reject(&resigned, group, code, tx.output(0).unwrap().type_().to_opt().unwrap());
    }
}

fn commit(node: &CkbDevnet, client: &CkbRpcClient, signed: &Finalized, evidence: &Materialization, root: &Path) -> Cell {
    let acceptance = CkbSdkAcceptance::new(client);
    let tx = signed.transaction();
    let accepted = acceptance.dry_run_signing_session(signed, evidence).unwrap().test_tx_pool_accept().unwrap();
    let id = accepted.evidence().raw_transaction_hash.clone();
    fs::write(root.join(format!("{id}.tx")), tx.data().as_slice()).unwrap();
    fs::write(root.join(format!("{id}.receipt")), serde_json::to_vec(signed.receipt()).unwrap()).unwrap();
    let submitted = accepted.submit().unwrap();
    assert_eq!(submitted.submitted_transaction_hash, id);
    node.mine_until_committed(&id, "signed conditional Type");
    node.generate_block();
    let confirmed = acceptance.wait_for_protocol_bundle_confirmation(&submitted, evidence, 2, 20, 50).unwrap();
    assert!(confirmed.committed && confirmed.confirmation_count >= 2);
    assert_eq!(confirmed.signed_serialized_transaction_hash, signed.receipt().signed_serialized_transaction_hash);
    let block = client.get_block_by_number(confirmed.block_number.into()).unwrap().unwrap();
    assert_eq!(confirmed.block_hash, format!("0x{}", hex::encode(block.header.hash.as_bytes())));
    let included = &block.transactions[confirmed.transaction_index as usize];
    assert_eq!(included.hash.as_bytes(), tx.hash().as_slice());
    let packed: packed::Transaction = included.inner.clone().into();
    assert_eq!(packed.as_slice(), tx.data().as_slice());
    let spent = tx.inputs().get(0).unwrap().previous_output();
    assert_eq!(client.get_live_cell(spent.into(), false).unwrap().status, "unknown");
    let output = live(client, packed::OutPoint::new(tx.hash(), 0));
    assert_eq!(output.output, tx.output(0).unwrap());
    assert_eq!(output.data, tx.outputs_data().get(0).unwrap().raw_data());
    eprintln!("committed {}", serde_json::to_string(&confirmed).unwrap());
    output
}
