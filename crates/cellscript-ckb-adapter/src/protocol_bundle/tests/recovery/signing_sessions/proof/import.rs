// SPDX-License-Identifier: MIT
//! Extending the transaction must not turn a previous selection into an
//! instruction to skip proof verification on the new candidate.
use super::*;
use crate::signing::{Stage, WriterStage};

#[test]
fn conditional_import_rebuilds_partial_requests_and_persists_only_the_permitted_subset() {
    let policy = Policy::default();
    let (tx, prep) = prepared(Some(b"before"));
    let (next, extended) = prepared(Some(b"replacement outside all three messages"));
    let start = || ProofSession::new(&policy, &extended, &next, &[]).unwrap();
    for branch in 0..=1 {
        let mut before = ProofSession::new(&policy, &prep, &tx, &[]).unwrap();
        assert!(start().preview_extension(&before).is_err());
        before.submit(proof(before.ready().unwrap().remove(0), branch)).unwrap();
        if branch == 1 {
            before.submit(sign(before.ready().unwrap().remove(1))).unwrap();
        }
        let saved = before.checkpoint().unwrap();
        assert!(start().resume(&saved.bytes, &saved.commitment).is_err());
        let blank = start();
        let progress = blank.progress().unwrap();
        assert_eq!(progress.stage, Stage::Unsigned);
        assert_eq!(progress.writers, [WriterStage::Ready]);
        let partial = blank.preview_extension(&before).unwrap();
        assert_eq!(blank.progress().unwrap(), progress);
        assert_eq!(partial.prior_route, branch);
        assert_eq!(partial.prior_session, before.progress().unwrap().session);
        assert_eq!(partial.next_common_session, progress.session);
        assert_ne!(partial.selected_session.as_ref().unwrap(), &partial.prior_session);
        assert_eq!(partial.writers.len(), 2 + branch);
        assert_eq!(partial.writers[1].status, ApprovalStatus::Unsigned);
        let retained = if branch == 1 { BTreeSet::from([0, 2]) } else { [0].into() };
        let replay = start().extend_from(&before, &partial, |_, _, _| Ok(retained.clone())).unwrap();
        assert_eq!(replay.progress().unwrap().candidate, partial.proposed_candidate);
        before.submit(sign(before.ready().unwrap().remove(0))).unwrap();
        assert!(start().extend_from(&before, &partial, |_, _, _| panic!("stale partial plan")).is_err());

        let plan = start().preview_extension(&before).unwrap();
        assert!(plan.writers.iter().all(|w| w.status == ApprovalStatus::Eligible));
        let mut wrong = plan.clone();
        wrong.selected_session = None;
        assert!(start().extend_from(&before, &wrong, |_, _, _| panic!("altered review")).is_err());
        for invalid in [BTreeSet::from([1]), [0, usize::MAX].into()] {
            assert!(start().extend_from(&before, &plan, |_, _, _| Ok(invalid)).is_err());
        }
        let empty = start().extend_from(&before, &plan, |_, _, _| Ok(BTreeSet::new())).unwrap();
        assert_eq!(empty.progress().unwrap(), progress);
        assert!(empty.checkpoint().is_err());
        let subset = start()
            .extend_from(&before, &plan, |from, to, review| {
                assert_eq!(from.unsigned().data().as_slice(), tx.data().as_slice());
                assert_eq!(to.unsigned().data().as_slice(), next.data().as_slice());
                assert_eq!(from.preparation().network_genesis_hash, to.preparation().network_genesis_hash);
                assert_eq!(review, &plan);
                Ok(retained)
            })
            .unwrap();
        assert_eq!(subset.responses(), replay.responses());
        for (new, old) in subset.responses().iter().zip(before.responses()) {
            assert_eq!(new.seal, old.seal);
            assert_ne!(new.request.session, old.request.session);
        }
        assert!(subset.preview_extension(&before).is_err());
        let saved = subset.checkpoint().unwrap();
        let mut resumed = start().resume(&saved.bytes, &saved.commitment).unwrap();
        let active = resumed.progress().unwrap();
        assert_eq!(active.stage, Stage::PartiallyAuthorized);
        assert_eq!(Some(active.session), plan.selected_session);
        assert_eq!(active.writers[1], WriterStage::Ready);
        assert_eq!(resumed.ready().unwrap().len(), 1);
        resumed.submit(sign(resumed.ready().unwrap().remove(0))).unwrap();
        assert_eq!(resumed.progress().unwrap().stage, Stage::AwaitingFinalVerification);
        assert_eq!(resumed.progress().unwrap().candidate, plan.proposed_candidate);
        let finished = resumed.finish().unwrap().into_transaction();
        assert_eq!(finished.witnesses().get(0), before.candidate().witnesses().get(0));
        assert_eq!(finished.witnesses().get(1), next.witnesses().get(1));
    }
}

#[test]
fn moved_seal_span_requires_renewal_even_when_the_digest_matches() {
    let policy = Policy::default();
    let (tx, prep) = prepared(None);
    let (next, extended) = prepared(Some(b"additional witness slot"));
    let mut before = ProofSession::new(&policy, &prep, &tx, &[]).unwrap();
    before.submit(proof(before.ready().unwrap().remove(0), 0)).unwrap();
    before.submit(sign(before.ready().unwrap().remove(0))).unwrap();
    let start = || ProofSession::new(&policy, &extended, &next, &[]).unwrap();
    let plan = start().preview_extension(&before).unwrap();
    assert_eq!(plan.writers[0].status, ApprovalStatus::Eligible);
    assert_eq!(plan.writers[1].status, ApprovalStatus::CoverageChanged);
    assert!(start().extend_from(&before, &plan, |_, _, _| Ok([0, 1].into())).is_err());
    let mut imported = start().extend_from(&before, &plan, |_, _, _| Ok([0].into())).unwrap();
    let fresh = imported.ready().unwrap().remove(0);
    let previous = &before.responses()[1];
    assert_eq!(previous.request.message, fresh.message);
    assert_ne!(previous.request.descriptor, fresh.descriptor);
    assert!(imported.submit(previous.clone()).is_err());
    imported.submit(sign(fresh)).unwrap();
    imported.finish().unwrap();
}

#[test]
fn changed_first_message_cannot_dispatch_the_previous_route() {
    let (tx, prep) = prepared(Some(b"alpha"));
    let (next, extended) = prepared(Some(b"omega"));
    let mut routes = plans();
    for route in &mut routes {
        packed_plan(&mut route[0]).reads.push(Read::Witness { slot: tx.witnesses().len() as u32 - 1, frame: Frame::Raw });
    }
    let policy = Policy { supplied: Some(routes), ..Default::default() };
    let mut before = ProofSession::new(&policy, &prep, &tx, &[]).unwrap();
    before.submit(proof(before.ready().unwrap().remove(0), 1)).unwrap();
    before.submit(sign(before.ready().unwrap().remove(0))).unwrap();
    let start = || ProofSession::new(&policy, &extended, &next, &[]).unwrap();
    let plan = start().preview_extension(&before).unwrap();
    assert_eq!(plan.writers.len(), 1);
    assert_eq!(plan.writers[0].status, ApprovalStatus::MessageChanged);
    assert_eq!(plan.proposed_candidate, plan.next_unsigned);
    assert!(plan.selected_session.is_none());
    assert!(start().extend_from(&before, &plan, |_, _, _| Ok([0].into())).is_err());
    let mut fresh = start().extend_from(&before, &plan, |_, _, _| Ok(BTreeSet::new())).unwrap();
    fresh.submit(proof(fresh.ready().unwrap().remove(0), 0)).unwrap();
    assert_eq!(fresh.writers().len(), 2);
}

#[test]
fn changes_to_policy_selection_or_preparation_cannot_redirect_an_import() {
    let old = Policy::default();
    let new = Policy::default();
    let (tx, prep) = prepared(Some(b"first"));
    let (next, extended) = prepared(Some(b"second"));
    let mut before = ProofSession::new(&old, &prep, &tx, &[]).unwrap();
    before.submit(proof(before.ready().unwrap().remove(0), 0)).unwrap();
    before.submit(sign(before.ready().unwrap().remove(0))).unwrap();
    let saved = before.checkpoint().unwrap();
    let start = || ProofSession::new(&new, &extended, &next, &[]).unwrap();
    let plan = start().preview_extension(&before).unwrap();

    for change in 0..5 {
        let mut routes = plans();
        // Even a change to the unselected plan changes the common authorization.
        match change {
            0 => routes.reverse(),
            1 => routes[1][2].replay_context[0] ^= 1,
            2 => routes[1][2].verifier[0] ^= 1,
            3 => routes[1][2].executable[0] ^= 1,
            _ => routes[1][2].policy[0] ^= 1,
        }
        let policy = Policy { supplied: Some(routes), ..Default::default() };
        let changed = ProofSession::new(&policy, &extended, &next, &[]).unwrap();
        let review = changed.preview_extension(&before).unwrap();
        assert_eq!(review.writers.len(), 1);
        assert_eq!(review.writers[0].status, ApprovalStatus::ProofPolicyChanged);
        assert!(review.selected_session.is_none());
        assert!(changed.extend_from(&before, &plan, |_, _, _| panic!("policy drift")).is_err());
    }

    for change in 0..3 {
        let mut context = extended.clone();
        match change {
            0 => context.artifact_assurance = "other",
            1 => context.network_chain_id = "other".into(),
            _ => context.network_genesis_hash = hash_hex(b"another chain"),
        }
        assert!(ProofSession::new(&new, &context, &next, &[]).is_err());
        separate_test_context(&mut context);
        let changed = ProofSession::new(&new, &context, &next, &[]).unwrap();
        assert!(changed.extend_from(&before, &plan, |_, _, _| panic!("context drift")).is_err());
    }
    new.change.set(Some(1));
    let review = start().preview_extension(&before).unwrap();
    assert_eq!(review.writers.len(), 1);
    assert_eq!(review.writers[0].status, ApprovalStatus::ProofRouteChanged);
    assert_eq!(review.proposed_candidate, review.next_unsigned);
    assert!(review.selected_session.is_none());
    assert!(start().extend_from(&before, &review, |_, _, _| Ok([0].into())).is_err());
    new.change.set(None);
    assert!(start()
        .extend_from(&before, &plan, |_, _, _| {
            new.change.set(Some(1));
            Ok([0].into())
        })
        .is_err());
    new.change.set(None);
    assert!(start()
        .extend_from(&before, &plan, |_, _, _| {
            new.after_write.set(true);
            Ok([0, 1].into())
        })
        .is_err());
    new.after_write.set(false);
    assert!(start()
        .extend_from(&before, &plan, |_, _, _| {
            old.reverse.set(true);
            Ok([0].into())
        })
        .is_err());
    assert!(before.progress().is_err());
    old.reverse.set(false);
    assert_eq!(before.checkpoint().unwrap(), saved);
    let complete = start().extend_from(&before, &plan, |_, _, _| Ok([0, 1].into())).unwrap();
    new.reject_final.set(true);
    assert!(complete.finish().is_err());
}
