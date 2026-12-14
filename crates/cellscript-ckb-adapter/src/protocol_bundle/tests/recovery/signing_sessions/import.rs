// SPDX-License-Identifier: MIT
use super::*;

#[test]
fn extension_replays_approval_order_and_requires_a_dependency_closed_selection() {
    let (tx, prep) = prepared(Some(b"previous"));
    let (next, extended) = prepared(Some(b"extra"));
    let mut writers = vec![writer(0), writer(1), writer(2)];
    // Signer 0 reads a final proof. It must wait for signer 2 even though
    // the writer list puts it first. Signer 1 can proceed independently.
    packed_plan(&mut writers[0]).reads.push(Read::Seal { writer: 2, frame: Frame::Raw });
    let mut before = Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
    for i in [2, 0, 1] {
        let request = before.ready().unwrap().into_iter().find(|r| r.writer == i).unwrap();
        before.submit(sign(request)).unwrap();
    }
    let start = || Session::new(&POLICY, &extended, &next, writers.clone()).unwrap();
    let blank = start();
    let plan = blank.preview_extension(&before).unwrap();
    assert!(blank.responses().is_empty());
    assert_eq!(blank.candidate().data().as_slice(), next.data().as_slice());
    assert_eq!(plan.prior_candidate, hash_hex(before.candidate().data().as_slice()));
    assert_eq!(plan.next_unsigned, hash_hex(next.data().as_slice()));
    assert_ne!(plan.proposed_candidate, plan.next_unsigned);
    assert!(plan.writers.iter().all(|w| w.status == ApprovalStatus::Eligible));
    assert_eq!(plan.writers[0].predecessors, [2].into());
    for invalid in [BTreeSet::from([0, 1]), [3].into(), [usize::MAX].into()] {
        assert!(start().extend_from(&before, &plan, |_, _, _| Ok(invalid)).is_err());
    }
    let mut subset = start()
        .extend_from(&before, &plan, |from, to, review| {
            assert_eq!(from.responses().len(), 3);
            assert!(to.responses().is_empty());
            assert_eq!(review, &plan);
            Ok([0, 2].into())
        })
        .unwrap();
    assert!(subset.responses().iter().map(|r| r.request.writer).eq([2, 0]));
    assert!(subset.preview_extension(&before).is_err());
    let need = subset.ready().unwrap();
    assert_eq!(need.len(), 1);
    assert_eq!(need[0].writer, 1);
    subset.submit(sign(need[0].clone())).unwrap();
    let all = start().extend_from(&before, &plan, |_, _, _| Ok([0, 1, 2].into())).unwrap();
    assert_eq!(plan.proposed_candidate, hash_hex(all.candidate().data().as_slice()));
    let subset = subset.finish().unwrap();
    let all = all.finish().unwrap();
    assert_eq!(subset.receipt(), all.receipt());
    assert_eq!(subset.transaction().data().as_slice(), all.transaction().data().as_slice());
}

#[test]
fn stale_review_or_changed_context_never_reaches_permission() {
    let (tx, prep) = prepared(None);
    let (next, extended) = prepared(Some(b"extra"));
    let old = || Session::new(&POLICY, &prep, &tx, vec![writer(0), writer(1)]).unwrap();
    let start = || Session::new(&POLICY, &extended, &next, vec![writer(0), writer(1)]).unwrap();
    let mut before = old();
    let first = before.ready().unwrap();
    before.submit(sign(first[0].clone())).unwrap();
    let plan = start().preview_extension(&before).unwrap();
    assert_eq!(plan.writers[1].status, ApprovalStatus::Unsigned);
    let mut altered = plan.clone();
    altered.writers[1].status = ApprovalStatus::Eligible;
    assert!(start().extend_from(&before, &altered, |_, _, _| panic!("forged review")).is_err());
    before.submit(sign(first[1].clone())).unwrap();
    assert!(start().extend_from(&before, &plan, |_, _, _| panic!("stale partial review")).is_err());
    for i in 0..3 {
        let mut changed = extended.clone();
        match i {
            0 => changed.artifact_assurance = "other",
            1 => changed.network_chain_id = "other".into(),
            _ => changed.network_genesis_hash = hash_hex(b"another chain"),
        }
        assert!(Session::new(&POLICY, &changed, &next, vec![writer(0), writer(1)]).is_err());
        separate_test_context(&mut changed);
        let other = Session::new(&POLICY, &changed, &next, vec![writer(0), writer(1)]).unwrap();
        assert!(other.preview_extension(&before).is_err());
        assert!(other.extend_from(&before, &plan, |_, _, _| panic!("context drift")).is_err());
    }
}

#[test]
fn extension_reports_resized_removed_new_and_blocked_writers() {
    let (tx, prep) = prepared(None);
    let mut writers = vec![writer(0), writer(1)];
    writers[1].after.insert(0);
    let start = |w| Session::new(&POLICY, &prep, &tx, w).unwrap();
    let mut before = start(writers.clone());
    for _ in 0..2 {
        before.submit(sign(before.ready().unwrap().remove(0))).unwrap();
    }
    let removed = start(vec![writer(0)]).preview_extension(&before).unwrap();
    assert_eq!(removed.removed, [1]);
    writers[0].seal.placeholder = 63;
    writers.push(writer(2));
    let next = start(writers);
    let review = next.preview_extension(&before).unwrap();
    assert_eq!(review.writers[0].status, ApprovalStatus::SealChanged);
    assert_eq!(review.writers[1].status, ApprovalStatus::WaitingForPredecessors);
    assert_eq!(review.writers[2].status, ApprovalStatus::NewWriter);
    assert_eq!(review.next_unsigned, review.proposed_candidate);
    assert!(next.extend_from(&before, &review, |_, _, _| Ok([1].into())).is_err());
}

#[test]
fn appending_a_witness_moves_even_an_unchanged_seal_read() {
    let (tx, prep) = prepared(None);
    let (next, extended) = prepared(Some(b"new slot"));
    let mut writers = vec![writer(0), writer(1)];
    packed_plan(&mut writers[0]).reads.push(Read::Seal { writer: 1, frame: Frame::Raw });
    let mut before = Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
    for _ in 0..2 {
        before.submit(sign(before.ready().unwrap().remove(0))).unwrap();
    }
    let old = &before.responses()[1].request;
    let after = Session::new(&POLICY, &extended, &next, writers).unwrap();
    let review = after.preview_extension(&before).unwrap();
    assert_eq!(review.writers[0].status, ApprovalStatus::CoverageChanged);
    assert_eq!(review.writers[1].status, ApprovalStatus::Eligible);
    let imported = after.extend_from(&before, &review, |_, _, _| Ok([1].into())).unwrap();
    let new = imported.ready().unwrap().remove(0);
    assert_eq!(new.message, old.message);
    assert_eq!(new.predecessors, old.predecessors);
    assert_eq!(new.packed_transcript().unwrap().parts[1].span.offset, old.packed_transcript().unwrap().parts[1].span.offset + 4);
    assert_ne!(new.descriptor, old.descriptor);
}
