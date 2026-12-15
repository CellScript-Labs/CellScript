// SPDX-License-Identifier: MIT
//! The policy covers the raw transaction and its own earlier seals.
//! The ordinary wallet additionally covers input_type in the group head.
use super::*;
use crate::{FrozenCompiledModule, WalletBundles};
use cellscript::protocol_bundle::{check_compiled_protocol_bundle, check_protocol_bundle, ProtocolBundleInput, ProtocolWitnessSlot};
use cellscript_ckb_adapter::{
    materialize_compiled_protocol_bundle_report, materialize_protocol_bundle_report,
    signing::{ApprovalStatus, Checkpoint, SigningSites, Stage},
};
use std::path::Path;

pub(super) struct Prepared {
    pub(super) tx: TransactionView,
    evidence: Materialization,
    pub(super) prep: Preparation,
    pub(super) sites: SigningSites,
}

impl Prepared {
    fn new(dir: &Path, bundle: &WalletBundles, sdk: &str, tag: &[u8; 4]) -> Self {
        Self::load(dir, sdk, tag, Some(&bundle.source), |tx, evidence| bundle.ready(tx, evidence))
    }

    pub(super) fn load(
        dir: &Path,
        sdk: &str,
        tag: &[u8; 4],
        source: Option<&FrozenCompiledModule>,
        prepare: impl FnOnce(&TransactionView, &Materialization) -> Preparation,
    ) -> Self {
        let path = match sdk {
            "sdk" => "bundle.json",
            "checked-sdk" => "checked-bundle.json",
            _ => panic!("unexpected builder"),
        };
        let mut manifest: ProtocolBundleInput = serde_json::from_slice(&fs::read(dir.join(path)).unwrap()).unwrap();
        let ProtocolWitnessSlot::WitnessArgs(head) = &mut manifest.transaction.witnesses[0] else { panic!("expected wallet head") };
        head.input_type = Some(format!("0x{}", hex::encode(hash(tag))));
        head.input_type_bytes = Some(format!("0x{}", hex::encode(tag)));
        let (tx, evidence) = if sdk == "sdk" {
            let modules = [("app".to_owned(), source.expect("compiled builder requires its original package"))].into();
            let report = check_compiled_protocol_bundle(&manifest, dir, &modules).unwrap();
            materialize_compiled_protocol_bundle_report(&serde_json::to_vec(&report).unwrap(), &report.bundle_hash).unwrap()
        } else {
            let report = check_protocol_bundle(&manifest, dir).unwrap();
            materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap()
        };
        let prep = prepare(&tx, &evidence);
        let builder = fs::read(dir.join(sdk).join("cellscript-builder-manifest.json")).unwrap();
        let sites = prep.signing_sites(&evidence.bundle_hash, "app", &builder).unwrap();
        Self { tx, evidence, prep, sites }
    }

    pub(super) fn bind<'a>(&'a self, base: &'a Policy<'_>) -> Policy<'a> {
        Policy {
            packet: base.packet,
            context: base.context,
            deployment: ProofDeployment {
                sites: &self.sites,
                program: base.deployment.program,
                loaded: base.deployment.loaded,
                script: base.deployment.script,
            },
            child: base.child,
            lock: base.lock.clone(),
        }
    }
}

pub(super) fn both_routes(
    dir: &Path,
    bundle: &WalletBundles,
    sdk: &str,
    base: &Policy<'_>,
    input: &Cell,
    authorize_wallet: impl Fn(&TransactionView, &Checkpoint, &Checkpoint, Request) -> Response,
) -> [Routes; 2] {
    let before = Prepared::new(dir, bundle, sdk, b"left");
    let after = Prepared::new(dir, bundle, sdk, b"next");
    assert_eq!(before.tx.hash(), after.tx.hash());
    assert_ne!(before.prep.bundle_hash, after.prep.bundle_hash);
    assert_ne!(before.tx.witnesses().get(0), after.tx.witnesses().get(0));
    assert_eq!(before.tx.witnesses().get(1), after.tx.witnesses().get(1));
    let source = before.bind(base);
    let dest = after.bind(base);
    let cells = std::slice::from_ref(input);
    let start = || ProofSession::new(&dest, &after.prep, &after.tx, cells).unwrap();
    let blank = start();
    let first = blank.ready().unwrap().remove(0);
    assert!(blank
        .review_first(&source.deployment, &first, |tx| dest.controls(tx), |_, _, _| panic!("wrong builder binding reached VM"))
        .is_err());
    let next_preflight = blank
        .review_first(
            &dest.deployment,
            &first,
            |tx| dest.controls(tx),
            |tx, script, trace| dest.observe(tx, script, trace, Observation::Actual),
        )
        .unwrap();
    let original = ProofSession::new(&source, &before.prep, &before.tx, cells).unwrap();
    let prior_preflight = original
        .review_first(
            &source.deployment,
            &original.ready().unwrap().remove(0),
            |tx| source.controls(tx),
            |tx, script, trace| source.observe(tx, script, trace, Observation::Actual),
        )
        .unwrap();
    assert_eq!(prior_preflight.request().message, next_preflight.request().message);
    assert_ne!(prior_preflight.request().session, next_preflight.request().session);
    assert!(blank.wallet_binding(&prior_preflight).is_err());
    assert!(original.wallet_binding(&next_preflight).is_err());
    let [(single, next_single), (joint, next_joint)] = [SINGLE, JOINT].map(|root| {
        let mut prior = ProofSession::new(&source, &before.prep, &before.tx, cells).unwrap();
        let count = base.packet.members(root).len();
        for id in base.packet.members(root).into_iter().map(|(id, _)| id).chain([WALLET]) {
            let [request]: [Request; 1] = prior.ready().unwrap().try_into().unwrap();
            let response = if request.writer == 0 { base.packet.first(request, root) } else { sign(base.packet, request, id) };
            prior.submit(response).unwrap();
        }
        bundle.context.verify_tx(prior.candidate(), MAX_CYCLES).unwrap();
        wallet::compare(&dir.join(sdk), &source, input, &prior_preflight, &prior);
        let old = prior
            .review_type(
                &prior_preflight,
                ProofStage::Signed,
                |tx, proof| source.calls(tx, proof),
                |tx, script, trace| source.observe(tx, script, trace, Observation::Actual),
            )
            .unwrap();

        let review = blank.preview_extension(&prior).unwrap();
        assert_eq!(review.writers.len(), count + 1);
        assert!(review.writers[..count].iter().all(|w| w.status == ApprovalStatus::Eligible));
        // The checked Lock coverage commits to the exact group head payload.
        assert_eq!(review.writers[count].status, ApprovalStatus::CoverageChanged);
        assert!(start().extend_from(&prior, &review, |_, _, _| Ok((0..=count).collect())).is_err());
        let approved = start()
            .extend_from(&prior, &review, |from, to, _| {
                ensure!(from.unsigned().data().as_slice() == before.tx.data().as_slice());
                ensure!(to.unsigned().data().as_slice() == after.tx.data().as_slice());
                Ok((0..count).collect())
            })
            .unwrap();
        assert_eq!(approved.progress().unwrap().stage, Stage::PartiallyAuthorized);
        assert_eq!(approved.progress().unwrap().candidate, review.proposed_candidate);
        assert_eq!(extra_lock(approved.candidate()), extra_lock(prior.candidate()));
        let saved = approved.checkpoint().unwrap();
        let mut resumed = start().resume(&saved.bytes, &saved.commitment).unwrap();
        let [wallet]: [Request; 1] = resumed.ready().unwrap().try_into().unwrap();
        assert_eq!(wallet.writer, count);
        assert_eq!(wallet.message.digest().unwrap(), wallet_digest(resumed.candidate()));
        let stale = &prior.responses()[count];
        assert_ne!(stale.request.message, wallet.message);
        assert!(resumed.submit(Response { request: wallet.clone(), seal: stale.seal.clone() }).is_err());
        assert_eq!(resumed.checkpoint().unwrap(), saved);
        assert!(resumed
            .review_type(
                &prior_preflight,
                ProofStage::Wallet(&wallet),
                |_, _| panic!("another preparation reached the policy resolver"),
                |_, _, _| panic!("another preparation reached the VM"),
            )
            .is_err());
        let policy = resumed
            .review_type(
                &next_preflight,
                ProofStage::Wallet(&wallet),
                |tx, proof| dest.calls(tx, proof),
                |tx, script, trace| dest.observe(tx, script, trace, Observation::Actual),
            )
            .unwrap();
        assert_eq!(policy.calls, old.calls);
        assert_ne!(policy.packed_hash, old.packed_hash);
        resumed.submit(authorize_wallet(&after.tx, &prior.checkpoint().unwrap(), &saved, wallet)).unwrap();
        let final_review = resumed
            .review_type(
                &next_preflight,
                ProofStage::Signed,
                |tx, proof| dest.calls(tx, proof),
                |tx, script, trace| dest.observe(tx, script, trace, Observation::Actual),
            )
            .unwrap();
        assert_eq!(final_review.calls, policy.calls);
        assert_ne!(final_review.packed_hash, policy.packed_hash);
        wallet::compare(&dir.join(sdk), &dest, input, &next_preflight, &resumed);
        let signed = resumed.finish().unwrap();
        assert_eq!(signed.receipt().signed_serialized_transaction_hash, format!("0x{}", hex::encode(final_review.packed_hash)));
        assert_eq!(signed.receipt().approvals[0].request, next_preflight.request().commitment().unwrap());
        (prior.finish().unwrap(), signed)
    });
    [
        Routes { evidence: before.evidence, signed: [single, joint] },
        Routes { evidence: after.evidence, signed: [next_single, next_joint] },
    ]
}
