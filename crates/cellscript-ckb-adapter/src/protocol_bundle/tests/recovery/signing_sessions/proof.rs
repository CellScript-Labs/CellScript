// SPDX-License-Identifier: MIT
//! Two admitted proof keys for one policy. The second key requires an
//! additional approval. Both downstream messages cover the actual proof.
use super::*;
use crate::signing::{ProofAuthority, ProofSession};
use std::cell::Cell;

mod import;

#[derive(Default)]
struct Policy {
    supplied: Option<Vec<Vec<Writer>>>,
    change: Cell<Option<usize>>,
    after_write: Cell<bool>,
    transient: Cell<bool>,
    reverse: Cell<bool>,
    reject_final: Cell<bool>,
}

fn plans() -> Vec<Vec<Writer>> {
    let mut proof = writer(0);
    proof.owner = blake2b_256([public(3).serialize(), public(4).serialize()].concat());
    let next = |index| {
        let mut w = writer(index);
        packed_plan(&mut w).reads.push(Read::Seal { writer: 0, frame: Frame::Raw });
        w
    };
    vec![vec![proof.clone(), next(1)], vec![proof, next(1), next(2)]]
}

fn proof(request: Request, branch: usize) -> Response {
    let message = Message::from_digest(request.message.digest().unwrap());
    let seal = Secp256k1::new().sign_ecdsa(&message, &key(3 + branch)).serialize_compact().to_vec();
    Response { request, seal }
}

fn proof_key(response: &Response, candidate: &TransactionView) -> Result<usize> {
    let start = lock_start(candidate) as usize;
    ensure!(candidate.data().as_slice().get(start..start + 64) == Some(response.seal.as_slice()), "wrong proof placement");
    let signature = Signature::from_compact(&response.seal)?;
    let msg = Message::from_digest(response.request.message.digest()?);
    let secp = Secp256k1::new();
    let matches = [3, 4].map(|i| secp.verify_ecdsa(&msg, &signature, &public(i)).is_ok());
    match matches {
        [true, false] => Ok(0),
        [false, true] => Ok(1),
        _ => anyhow::bail!("unknown or ambiguous proof owner"),
    }
}

impl Authority for Policy {
    fn authorize(&self, prep: &ProtocolBundleReadyToSignEvidence, tx: &TransactionView, writers: &[Writer]) -> Result<()> {
        ensure!(self.routes(prep, tx)?.iter().any(|plan| plan.as_slice() == writers), "unrecognized route");
        Ok(())
    }

    fn verify(&self, writer: &Writer, response: &Response, candidate: &TransactionView) -> Result<()> {
        if response.request.writer == 0 {
            proof_key(response, candidate)?;
            Ok(())
        } else {
            POLICY.verify(writer, response, candidate)
        }
    }

    fn verify_final(&self, _: &ProtocolBundleReadyToSignEvidence, candidate: &TransactionView) -> Result<()> {
        ensure!(!self.reject_final.get(), "independent application rejection");
        let start = lock_start(candidate) as usize;
        let transaction = candidate.data();
        let payload = &transaction.as_slice()[start..start + 192];
        // Reconstruct from packed bytes without the planner or request.
        let message = |index: usize| {
            let mut hash = ckb_hash::Blake2bBuilder::new(32).personal(b"test-domain").build();
            hash.update(&[index as u8]);
            hash.update(&transaction.as_slice()[12..44]);
            if index != 0 {
                hash.update(&payload[..64]);
            }
            let mut digest = [0; 32];
            hash.finalize(&mut digest);
            Message::from_digest(digest)
        };
        let signature = Signature::from_compact(&payload[..64])?;
        let secp = Secp256k1::new();
        let extended = secp.verify_ecdsa(&message(0), &signature, &public(4)).is_ok();
        ensure!(extended != secp.verify_ecdsa(&message(0), &signature, &public(3)).is_ok(), "invalid final proof");
        for index in 1..=if extended { 2 } else { 1 } {
            let signature = Signature::from_compact(&payload[index * 64..(index + 1) * 64])?;
            secp.verify_ecdsa(&message(index), &signature, &public(index))?;
        }
        ensure!(extended || payload[128..] == [0; 64], "unused approval slot was changed");
        Ok(())
    }
}

impl ProofAuthority for Policy {
    fn routes(&self, _: &ProtocolBundleReadyToSignEvidence, _: &TransactionView) -> Result<Vec<Vec<Writer>>> {
        let mut choices = self.supplied.clone().unwrap_or_else(plans);
        if self.reverse.get() {
            choices.reverse();
        }
        Ok(choices)
    }

    fn select(&self, _: &ProtocolBundleReadyToSignEvidence, tx: &TransactionView, proof: &Response) -> Result<usize> {
        let initial = proof_key(proof, tx)?;
        let start = lock_start(tx) as usize;
        if self.after_write.get() && tx.data().as_slice()[start + 64..start + 128] != [0; 64] {
            return Ok(1 - initial);
        }
        if self.transient.get() {
            let data = tx.data();
            let slots = &data.as_slice()[start + 64..start + 192];
            if (slots[..64] == [0; 64]) != (slots[64..] == [0; 64]) {
                return Ok(1 - initial);
            }
        }
        Ok(self.change.get().unwrap_or(initial))
    }
}

#[test]
fn reject_ambiguous_proofs_and_unordered_signers_before_dispatch() {
    let (tx, prep) = prepared(None);
    for case in 0..7 {
        let mut routes = plans();
        match case {
            0 => routes.truncate(1),
            1 => routes[1] = routes[0].clone(),
            2 => routes[1][0].owner = [9; 32],
            3 => routes[1][1] = writer(1),
            4 => routes[0].truncate(1),
            5 => {
                // Only the longer route can exceed the direct message budget.
                routes[1][1].seal.maximum = 65536;
                let last = packed_plan(&mut routes[1][2]);
                last.mode = Mode::Direct {};
                last.reads.push(Read::Seal { writer: 1, frame: Frame::Raw });
            }
            _ => {
                routes[1][0].after.insert(2);
            }
        }
        let policy = Policy { supplied: Some(routes), ..Default::default() };
        assert!(ProofSession::new(&policy, &prep, &tx, &[]).is_err(), "case {case}");
    }
}

#[test]
fn an_ordering_edge_still_binds_the_branch_when_the_message_omits_the_proof() {
    let (tx, prep) = prepared(None);
    let mut routes = plans();
    for route in &mut routes {
        route[1] = writer(1);
        route[1].after.insert(0);
    }
    let policy = Policy { supplied: Some(routes), ..Default::default() };
    let start = || ProofSession::new(&policy, &prep, &tx, &[]).unwrap();
    let mut short = start();
    let mut long = start();
    let request = short.ready().unwrap().remove(0);
    short.submit(proof(request.clone(), 0)).unwrap();
    long.submit(proof(request, 1)).unwrap();
    let one = short.ready().unwrap().remove(0);
    let other = long.ready().unwrap().remove(0);
    assert_eq!(one.message, other.message);
    assert_ne!(one.session, other.session);
    assert_ne!(one.predecessors, other.predecessors);
    assert!(long.submit(sign(one)).is_err());
}

#[test]
fn actual_proof_selects_signer_count_and_changes_each_downstream_message() {
    let policy = Policy::default();
    let (tx, prep) = prepared(None);
    let start = || ProofSession::new(&policy, &prep, &tx, &[]).unwrap();
    let mut short = start();
    let mut long = start();
    assert_eq!(short.writers().len(), 1);
    let common = short.schedule().unwrap();
    assert_eq!(common.steps.len(), 1);
    assert_eq!(common.placements.len(), 1);
    assert_eq!(common.placements[0].reservation, short.writers()[0].seal);
    assert_eq!(common.placements[0].seal_hash, None);
    assert_eq!(common.writers, short.writers());
    assert_eq!(common.progress, short.progress().unwrap());
    assert!(short.checkpoint().is_err());
    let [request]: [Request; 1] = short.ready().unwrap().try_into().unwrap();
    short.submit(proof(request.clone(), 0)).unwrap();
    long.submit(proof(request, 1)).unwrap();
    let [one]: [Request; 1] = short.ready().unwrap().try_into().unwrap();
    let [first, second]: [Request; 2] = long.ready().unwrap().try_into().unwrap();
    assert_eq!((short.writers().len(), long.writers().len()), (2, 3));
    assert_eq!(short.schedule().unwrap().steps.len(), 2);
    assert_eq!(short.schedule().unwrap().placements.len(), 2);
    let selected = long.schedule().unwrap();
    assert_eq!(selected.steps.len(), 3);
    assert_eq!(selected.placements.len(), 3);
    assert_eq!(selected.placements[0].seal_hash, Some(hash_hex(&long.responses()[0].seal)));
    assert!(selected.placements[1..].iter().all(|p| p.seal_hash.is_none()));
    assert_eq!(selected.progress.session, first.session);
    assert_eq!(selected.steps[2].predecessors, BTreeSet::from([0]));
    assert_eq!(selected.steps[2].wave, 1);
    assert_ne!(one.message, first.message);
    assert_ne!(one.session, first.session);
    assert_ne!(one.predecessors, first.predecessors);
    assert!(long.submit(sign(one.clone())).is_err());
    assert!(short.submit(sign(second.clone())).is_err());
    short.submit(sign(one)).unwrap();
    let short = short.finish().unwrap();
    assert_eq!(short.receipt().selection.as_ref().unwrap().route, 0);
    long.submit(sign(second)).unwrap();
    let saved = long.checkpoint().unwrap();
    assert!(long.finish().is_err());
    let mut resumed = start().resume(&saved.bytes, &saved.commitment).unwrap();
    assert_eq!(resumed.ready().unwrap(), vec![first.clone()]);
    resumed.submit(sign(first)).unwrap();
    let complete = resumed.checkpoint().unwrap();
    policy.reject_final.set(true);
    assert!(resumed.finish().is_err());
    policy.reject_final.set(false);
    let long = start().resume(&complete.bytes, &complete.commitment).unwrap().finish().unwrap();
    let selected = long.receipt().selection.as_ref().unwrap();
    assert_eq!(selected.route, 1);
    assert_eq!(selected.proof_session, short.receipt().selection.as_ref().unwrap().proof_session);
    assert_ne!(long.receipt().session, short.receipt().session);
    assert_ne!(long.receipt().commitment().unwrap(), short.receipt().commitment().unwrap());
}

#[test]
fn parallel_approvals_cannot_skip_the_proof_or_change_routes_at_an_intermediate_write() {
    let policy = Policy::default();
    let (tx, prep) = prepared(None);
    let start = || ProofSession::new(&policy, &prep, &tx, &[]).unwrap();
    let mut live = start();
    let first = proof(live.ready().unwrap().remove(0), 1);
    live.submit_parallel(vec![first.clone()]).unwrap();
    let [one, two]: [Request; 2] = live.ready().unwrap().try_into().unwrap();
    let replies = vec![sign(two), sign(one)];
    let mut fresh = start();
    assert!(fresh.submit_parallel(vec![first, replies[0].clone()]).is_err());
    assert!(fresh.responses().is_empty());
    assert_eq!(fresh.candidate().data().as_slice(), tx.data().as_slice());
    let saved = live.checkpoint().unwrap();
    let mut resumed = start().resume(&saved.bytes, &saved.commitment).unwrap();

    // Both the initial and final candidates select the long route. A
    // single approval in either slot would temporarily select the short one.
    policy.transient.set(true);
    for batch in [replies.clone(), replies.iter().rev().cloned().collect()] {
        assert!(resumed.submit_parallel(batch).is_err());
        assert_eq!(resumed.checkpoint().unwrap(), saved);
    }
    policy.transient.set(false);
    let mut invalid = replies.clone();
    invalid[1].seal.fill(0);
    assert!(resumed.submit_parallel(invalid).is_err());
    assert_eq!(resumed.checkpoint().unwrap(), saved);
    resumed.submit_parallel(replies.clone()).unwrap();
    let complete = resumed.checkpoint().unwrap();
    let signed = start().resume(&complete.bytes, &complete.commitment).unwrap().finish().unwrap();
    for response in replies {
        live.submit(response).unwrap();
    }
    assert_eq!(signed.receipt().selection.as_ref().unwrap().route, 1);
    assert_eq!(signed.receipt(), live.finish().unwrap().receipt());
}

#[test]
fn refused_or_changed_route_never_commits_proposed_bytes() {
    let policy = Policy::default();
    let (tx, prep) = prepared(None);
    let start = || ProofSession::new(&policy, &prep, &tx, &[]).unwrap();
    let mut session = start();
    let request = session.ready().unwrap().remove(0);
    assert!(session.submit(sign(request.clone())).is_err());
    policy.change.set(Some(2));
    assert!(session.submit(proof(request.clone(), 0)).is_err());
    assert!(session.responses().is_empty());
    assert_eq!(session.candidate().data().as_slice(), tx.data().as_slice());
    policy.change.set(None);
    session.submit(proof(request, 0)).unwrap();
    let saved = session.checkpoint().unwrap();
    let signature = sign(session.ready().unwrap().remove(0));
    policy.after_write.set(true);
    assert!(session.submit(signature.clone()).is_err());
    assert_eq!(session.checkpoint().unwrap(), saved);
    policy.after_write.set(false);
    policy.change.set(Some(1));
    assert!(session.ready().is_err());
    assert!(start().resume(&saved.bytes, &saved.commitment).is_err());
    policy.change.set(None);
    policy.reverse.set(true);
    assert!(session.submit(signature.clone()).is_err());
    assert!(start().resume(&saved.bytes, &saved.commitment).is_err());
    policy.reverse.set(false);
    session.submit(signature).unwrap();
    policy.change.set(Some(1));
    assert!(session.finish().is_err());
}
