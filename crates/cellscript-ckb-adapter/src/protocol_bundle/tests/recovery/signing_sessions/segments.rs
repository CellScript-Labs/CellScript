// SPDX-License-Identifier: MIT
//! Two independently materialized transactions with a signed prefix.
use super::*;
use crate::signing::coverage::{IndexRange, Profile, Segment, WitnessRange};
use serde_json::json;

struct Exchange {
    tx: TransactionView,
    prep: ProtocolBundleReadyToSignEvidence,
    cells: Vec<ProtocolBundleLiveCellObservation>,
    writers: Vec<Writer>,
}

impl Exchange {
    fn new(extended: bool, suffix: u8) -> Self {
        let mut report = report();
        let codes = [Bytes::from_static(b"exchange-lock"), Bytes::from_static(b"exchange-type")];
        for (i, code) in codes.iter().enumerate() {
            bind_artifact_to_code_data(&mut report, i, code);
        }
        let body = &mut report["bundle"]["transaction"];
        let slot = |last| {
            let mut lock = vec![0u8; 64];
            lock.extend([1, 2, last]);
            json!({"lock_bytes":format!("0x{}",hex::encode(&lock)),"lock":hash_hex(&lock)})
        };
        body["witnesses"][0] = slot(suffix);
        if extended {
            let mut spend = body["inputs"][0].clone();
            spend["out_point"]["index"] = json!(1);
            spend["lock"]["args"] = json!("0xab");
            let mut receive = body["outputs"][0].clone();
            receive["lock"] = spend["lock"].clone();
            body["inputs"].as_array_mut().unwrap().push(spend);
            body["outputs"].as_array_mut().unwrap().push(receive);
            body["witnesses"].as_array_mut().unwrap().push(slot(5));
        }
        rebind_bundle_hash(&mut report);
        let (tx, materialized) = materialize_protocol_bundle_report(&serde_json::to_vec(&report).unwrap()).unwrap();
        let cells: Vec<_> = tx
            .inputs()
            .into_iter()
            .enumerate()
            .map(|(i, input)| ProtocolBundleLiveCellObservation {
                out_point: input.previous_output(),
                output: tx.outputs().get(i).unwrap().as_builder().capacity(120_000_000_000u64).build(),
                data: Bytes::new(),
            })
            .collect();
        let observations = cells.iter().map(|c| (c.output.clone(), c.data.clone())).collect::<Vec<_>>();
        let live = protocol_bundle_live_resolution_evidence(
            &tx,
            &materialized,
            &materialized.network_chain_id,
            &materialized.network_genesis_hash,
            &observations,
        )
        .unwrap();
        let deps = codes
            .into_iter()
            .enumerate()
            .map(|(i, data)| ProtocolBundleCellDepObservation {
                transaction_cell_dep_index: i as u32,
                root: ProtocolBundleLiveCellObservation {
                    out_point: tx.cell_deps().get(i).unwrap().out_point(),
                    output: CellOutput::new_builder().capacity(10_000_000_000u64).lock(cells[0].output.lock()).build(),
                    data,
                },
                dep_group_members: vec![],
            })
            .collect::<Vec<_>>();
        let resolved = protocol_bundle_dependency_resolution_evidence(&tx, &materialized, &live, &deps).unwrap();
        let prep = protocol_bundle_ready_to_sign_evidence(&tx, &materialized, &live, &resolved).unwrap();
        let writers = cells
            .iter()
            .enumerate()
            .map(|(i, cell)| {
                let mut w = writer(i);
                let slot = i as u32;
                w.seal.slot = slot;
                w.seal.offset = 0;
                let one = IndexRange { start: slot, count: 1 };
                let none = IndexRange { start: 0, count: 0 };
                w.transcript = SigningPlan::Lock {
                    lock_hash: cell.output.lock().calc_script_hash().unpack(),
                    profile: Profile::ResolvedSegment {
                        personalization: *b"ckb-tcob-otxhash",
                        message: WitnessRange { slot, offset: 84, length: 2 },
                        segment: Segment {
                            inputs: one,
                            outputs: one,
                            cell_deps: if i == 0 { IndexRange { start: 0, count: 2 } } else { none },
                            header_deps: none,
                        },
                    },
                };
                w
            })
            .collect();
        Self { tx, prep, cells, writers }
    }

    fn start(&self) -> Session<'_, TestPolicy> {
        Session::with_inputs(&POLICY, &self.prep, &self.tx, &self.cells, self.writers.clone()).unwrap()
    }

    fn signed(&self) -> Session<'_, TestPolicy> {
        let mut session = self.start();
        for request in session.ready().unwrap() {
            session.submit(sign(request)).unwrap();
        }
        session
    }
}

#[test]
fn preview_rebind_and_restore_only_after_exact_signed_prefix_and_permission() {
    let first = Exchange::new(false, 3);
    let next = Exchange::new(true, 3);
    let before = first.signed();
    let old = before.responses()[0].clone();
    let changed = Exchange::new(false, 4);
    assert_eq!(changed.start().ready().unwrap()[0].descriptor, old.request.descriptor);
    let review = changed.start().preview_extension(&before).unwrap();
    assert_eq!(review.writers[0].status, ApprovalStatus::SegmentReviewRequired);
    assert!(changed.start().extend_from(&before, &review, |_, _, _| Ok([0].into())).is_err());
    let generic = changed.start().extend_from(&before, &review, |_, _, _| Ok(BTreeSet::new())).unwrap();
    assert!(generic.responses().is_empty());
    let preview = next.start().preview_segment_extension(&before).unwrap();
    assert_eq!(preview.needs_approval, [1]);
    assert_ne!(preview.prior_session, preview.next_session);
    assert_eq!(preview.retained.len(), 1);
    assert_ne!(preview.retained[0].prior_descriptor, preview.retained[0].next_descriptor);
    assert_eq!(preview.retained[0].digest, old.request.message.digest().unwrap());
    let saved = before.checkpoint().unwrap();
    assert!(next.start().resume(&saved.bytes, &saved.commitment).is_err());
    assert!(next.start().extend_segments_from(&before, |_, _, _| Ok(false)).is_err());
    let mut staged = next.start().extend_segments_from(&before, |_, _, plan| Ok(*plan == preview)).unwrap();
    assert_eq!(staged.responses()[0].seal, old.seal);
    assert_eq!(staged.responses()[0].request.session, preview.next_session);
    assert_eq!(before.responses(), [old]);
    let pending = staged.ready().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].writer, 1);
    staged.submit(sign(pending[0].clone())).unwrap();
    let restored = staged.checkpoint().unwrap();
    let signed = next.start().resume(&restored.bytes, &restored.commitment).unwrap().finish().unwrap();
    let staged = staged.finish().unwrap();
    assert_eq!(signed.receipt(), staged.receipt());
    assert_eq!(signed.transaction().witnesses().get(0), before.candidate().witnesses().get(0));
    assert_eq!(signed.transaction().data().as_slice(), staged.transaction().data().as_slice());
}

#[test]
fn reject_uncovered_edit_or_changed_authority_before_permission() {
    let first = Exchange::new(false, 3);
    let next = Exchange::new(true, 3);
    let before = first.signed();
    assert!(next.start().preview_segment_extension(&first.start()).is_err());
    assert!(first.start().preview_segment_extension(&before).is_err());
    let altered = Exchange::new(true, 4);
    assert_eq!(altered.start().ready().unwrap()[0].message, before.responses()[0].request.message);
    let refuse = |candidate: &Exchange| {
        assert!(candidate.start().preview_segment_extension(&before).is_err());
        assert!(candidate.start().extend_segments_from(&before, |_, _, _| panic!("invalid append reached policy")).is_err());
    };
    refuse(&altered);
    let mut rotated = Exchange::new(true, 3);
    rotated.writers[0].replay_context[0] ^= 1;
    refuse(&rotated);
    let mut moved = Exchange::new(true, 3);
    moved.prep.network_chain_id = "other".into();
    separate_test_context(&mut moved.prep);
    refuse(&moved);
    let mut changed = Exchange::new(true, 3);
    changed.prep.artifact_assurance = "different";
    separate_test_context(&mut changed.prep);
    refuse(&changed);
}
