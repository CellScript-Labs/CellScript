// SPDX-License-Identifier: MIT
use super::*;

mod recovery;
use crate::signing::{
    coverage::{Field, Profile, WitnessRange},
    SealField,
};

fn fixture(bytes: &[u8], shared: bool, offsets: &[u32]) -> Fixture {
    Fixture::with_witnesses(51, 900, 100, 1_000_000_000, false, 70_000_000_000, |report| {
        report["bundle"]["artifacts"][0]["builder_manifest_hash"] = "a".repeat(64).into();
        let lock = vec![0u8; 64];
        let slot = &mut report["bundle"]["transaction"]["witnesses"][0];
        slot["lock_bytes"] = format!("0x{}", hex::encode(&lock)).into();
        slot["lock"] = hash_hex(&lock).into();
        append_raw_slot(report, bytes);
        report["bundle"]["transaction"]["witnesses"].as_array_mut().unwrap().swap(0, 1);
        report["bundle"]["witnesses"][0]["index"] = 0.into();
        let writers = offsets.iter().enumerate().map(|(i, &offset)| template(bytes, i, offset)).collect::<Vec<_>>();
        let schema = crate::signing::raw_seal_schema(0, &writers).unwrap();
        report["bundle"]["transaction"]["witnesses"][0]["raw"]["schema_hash"] = schema.clone().into();
        report["bundle"]["witnesses"][0]["abi"] = schema.into();
        if shared {
            let mut reader = report["bundle"]["witnesses"][0].clone();
            reader["ownership"] = "shared-read".into();
            reader["artifact"] = "token".into();
            report["bundle"]["witnesses"].as_array_mut().unwrap().push(reader);
        }
        rebind_bundle_hash(report);
    })
}

fn prepare(f: &Fixture) -> ProtocolBundleReadyToSignEvidence {
    protocol_bundle_ready_to_sign_evidence(&f.transaction, &f.materialization, &f.live, &f.dependencies).unwrap()
}

fn raw_writer(f: &Fixture, index: usize, offset: u32) -> Writer {
    let mut w = template(&f.transaction.witnesses().get(0).unwrap().raw_data(), index, offset);
    let SigningPlan::Lock { lock_hash, .. } = &mut w.transcript else { unreachable!() };
    *lock_hash = f.cells[0].output.lock().calc_script_hash().unpack();
    w
}

fn template(bytes: &[u8], index: usize, offset: u32) -> Writer {
    let mut w = writer(index);
    w.executable = blake2b_256(b"recovery-auth-code");
    w.interface = [0x66; 32];
    w.transcript = SigningPlan::Lock {
        lock_hash: [0; 32],
        profile: Profile::ResolvedFields { personalization: *b"ckb-default-hash", fields: vec![Field::RawWithoutCellDeps {}] },
    };
    w.seal.field = SealField::Raw {
        artifact: "auth".into(),
        schema_hash: hash_hex(b"layout-v1"),
        signing_domain: "committed-extra".into(),
        commitment: hash_hex(bytes),
    };
    w.seal.offset = offset;
    w
}

#[test]
fn explicit_raw_ranges_preserve_neighbors_and_resume_in_either_order() {
    let bytes = [&[0x81, 0x82][..], &[0; 64], &[0xfe], &[0; 64], &[0xff]].concat();
    let f = fixture(&bytes, false, &[2, 67]);
    let prep = prepare(&f);
    let start =
        || Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![raw_writer(&f, 0, 2), raw_writer(&f, 1, 67)]).unwrap();
    let requests = start().ready().unwrap();
    let a = sign(requests[0].clone());
    let b = sign(requests[1].clone());
    let mut forward = start();
    forward.submit(a.clone()).unwrap();
    let saved = forward.checkpoint().unwrap();
    let mut restored = start().resume(&saved.bytes, &saved.commitment).unwrap();
    restored.submit(b.clone()).unwrap();
    let mut reverse = start();
    reverse.submit(b.clone()).unwrap();
    let positions = reverse.schedule().unwrap().placements;
    assert_eq!((positions[0].payload_offset, positions[1].payload_offset), (2, 67));
    assert_eq!(positions[0].seal_hash, None);
    assert_eq!(positions[1].seal_hash, Some(hash_hex(&b.seal)));
    assert_eq!(positions[1].packed_offset, positions[0].packed_offset + 65);
    assert!(positions.iter().all(|p| p.unsigned_packed_offset == p.packed_offset));
    reverse.submit(a.clone()).unwrap();
    let complete = restored.finish().unwrap();
    let reverse = reverse.finish().unwrap();
    assert_eq!(complete.receipt(), reverse.receipt());
    assert_eq!(complete.receipt().approvals[0].payload_offset, 2);
    assert_eq!(complete.receipt().approvals[1].payload_offset, 67);
    assert_eq!(complete.transaction().data().as_slice(), reverse.transaction().data().as_slice());
    let complete = complete.into_transaction();
    assert_eq!(
        complete.witnesses().get(0).unwrap().raw_data().as_ref(),
        [&bytes[..2], &a.seal, &bytes[66..67], &b.seal, &bytes[131..]].concat()
    );
    assert_eq!(complete.witnesses().get(1), f.transaction.witnesses().get(1));
    assert_eq!(complete.hash(), f.transaction.hash());
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Refusal {
    None,
    Chain,
    Genesis,
    Execution,
    Fee,
    Pool,
    Hash,
    NoReply,
}

struct Node<'a> {
    materialization: &'a ProtocolBundleMaterializationEvidence,
    expected: &'a str,
    refusal: std::cell::Cell<Refusal>,
    calls: std::cell::RefCell<Vec<&'static str>>,
}

impl crate::signing::SigningNode for Node<'_> {
    fn network(&self) -> Result<(String, String)> {
        self.calls.borrow_mut().push("network");
        let mut chain = self.materialization.network_chain_id.clone();
        let mut genesis = self.materialization.network_genesis_hash.clone();
        match self.refusal.get() {
            Refusal::Chain => chain.push('x'),
            Refusal::Genesis => genesis.push('x'),
            _ => {}
        }
        Ok((chain, genesis))
    }

    fn estimate(&self, tx: &TransactionView) -> Result<EstimateCycles> {
        self.calls.borrow_mut().push("estimate");
        assert_eq!(hash_hex(tx.data().as_slice()), self.expected);
        ensure!(self.refusal.get() != Refusal::Execution, "node refused");
        Ok(EstimateCycles { cycles: 1234u64.into() })
    }

    fn pool(&self, tx: &TransactionView) -> Result<EntryCompleted> {
        self.calls.borrow_mut().push("pool");
        assert_eq!(hash_hex(tx.data().as_slice()), self.expected);
        ensure!(self.refusal.get() != Refusal::Pool, "pool refused");
        let fee = self.materialization.fee_shannons + u64::from(self.refusal.get() == Refusal::Fee);
        Ok(EntryCompleted { cycles: 1245u64.into(), fee: fee.into() })
    }

    fn send(&self, tx: &TransactionView) -> Result<H256> {
        self.calls.borrow_mut().push("send");
        assert_eq!(hash_hex(tx.data().as_slice()), self.expected);
        ensure!(self.refusal.get() != Refusal::NoReply, "missing send acknowledgement");
        if self.refusal.get() == Refusal::Hash {
            return Ok(H256::from([0xff; 32]));
        }
        Ok(H256::from_slice(tx.hash().as_slice())?)
    }
}

#[test]
fn raw_approval_dry_run_uses_only_the_admitted_roles_and_signed_bytes() {
    let bytes = [&[0x81, 0x82][..], &[0; 64], &[0xfe]].concat();
    let f = fixture(&bytes, false, &[2]);
    let prep = prepare(&f);
    let mut session = Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![raw_writer(&f, 0, 2)]).unwrap();
    session.submit(sign(session.ready().unwrap().remove(0))).unwrap();
    let signed = session.finish().unwrap();
    let r = signed.receipt();
    assert_eq!(signed.transaction().hash(), f.transaction.hash());
    assert_ne!(r.unsigned_serialized_transaction_hash, r.signed_serialized_transaction_hash);
    // An authorized raw edit must still fail the ordinary SDK path.
    assert!(protocol_bundle_signed_transaction_evidence(&f.transaction, signed.transaction(), &prep, 1).is_err());
    let node = Node {
        materialization: &f.materialization,
        expected: &r.signed_serialized_transaction_hash,
        refusal: std::cell::Cell::new(Refusal::None),
        calls: Default::default(),
    };
    for case in 0..5 {
        let mut changed = f.materialization.clone();
        match case {
            0 => changed.network_chain_id.push('x'),
            1 => changed.script_groups[0].artifact.push('x'),
            2 => changed.script_groups[0].script_hash.push('x'),
            3 => changed.artifact_assurance = "other",
            _ => changed.fee_shannons += 1,
        }
        assert!(protocol_bundle_ready_to_sign_evidence(&f.transaction, &changed, &f.live, &f.dependencies).is_err());
        assert!(signed.dry_run(&changed, &node).is_err());
    }
    assert!(node.calls.borrow().is_empty());
    let start = || signed.dry_run(&f.materialization, &node);
    node.refusal.set(Refusal::Chain);
    assert!(start().is_err());
    assert_eq!(node.calls.take(), ["network"]);
    node.refusal.set(Refusal::Execution);
    assert!(start().is_err());
    assert_eq!(node.calls.take(), ["network", "estimate"]);
    for failure in [Refusal::Chain, Refusal::Genesis, Refusal::Fee, Refusal::Pool] {
        node.refusal.set(Refusal::None);
        let executed = start().unwrap();
        node.refusal.set(failure);
        assert!(executed.test_tx_pool_accept().is_err());
        let mut expected = vec!["network", "estimate", "network"];
        if matches!(failure, Refusal::Fee | Refusal::Pool) {
            expected.push("pool");
        }
        assert_eq!(node.calls.take(), expected);
    }
    for failure in [Refusal::Genesis, Refusal::Hash] {
        node.refusal.set(Refusal::None);
        let accepted = start().unwrap().test_tx_pool_accept().unwrap();
        node.refusal.set(failure);
        assert!(accepted.submit().is_err());
        assert_eq!(node.calls.take().contains(&"send"), failure == Refusal::Hash);
    }
    node.refusal.set(Refusal::None);
    let accepted = start().unwrap().test_tx_pool_accept().unwrap();
    let dry = accepted.execution().evidence();
    assert_eq!(dry.aggregate_cycles, 1234);
    assert_eq!(dry.groups.len(), f.materialization.script_groups.len());
    assert!(dry.groups.iter().all(|g| g.transaction_bytes_hash == r.signed_serialized_transaction_hash));
    assert!(!dry.tx_pool_acceptance);
    assert_eq!(accepted.execution().signed().receipt(), r);
    assert_eq!(accepted.evidence().tx_pool_cycles, 1245);
    assert_eq!(accepted.evidence().aggregate_dry_run_cycles, 1234);
    let submitted = accepted.submit().unwrap();
    assert_eq!(submitted.signed_serialized_transaction_hash, r.signed_serialized_transaction_hash);
    assert!(!submitted.committed);
    assert_eq!(node.calls.take(), ["network", "estimate", "network", "pool", "network", "send"]);
}

#[test]
fn raw_writers_require_one_matching_owner_and_fixed_declared_extent() {
    let bytes = WitnessArgs::new_builder().lock(Some(Bytes::from(vec![0; 128])).pack()).build();
    let f = fixture(bytes.as_slice(), false, &[20]);
    let prep = prepare(&f);
    let start = |writers| Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, writers);
    let w = raw_writer(&f, 0, 20);
    assert!(start(vec![w.clone()]).is_ok());
    for case in 0..12 {
        let mut bad = w.clone();
        let SealField::Raw { artifact, schema_hash, signing_domain, commitment } = &mut bad.seal.field else { unreachable!() };
        let SigningPlan::Lock { lock_hash, profile } = &mut bad.transcript else { unreachable!() };
        match case {
            0 => *artifact = "token".into(),
            1 => *schema_hash = hash_hex(b"reordered"),
            2 => *signing_domain = "another".into(),
            3 => *commitment = hash_hex(b"different"),
            4 => bad.seal.field = SealField::Lock {},
            5 => bad.seal.maximum += 1,
            6 => bad.seal.offset -= 1,
            7 => bad.seal.offset = 85,
            8 => bad.executable[0] ^= 1,
            9 => bad.interface[0] ^= 1,
            10 => lock_hash[0] ^= 1,
            _ => *profile = Profile::ResolvedGroup { personalization: *b"ckb-default-hash" },
        }
        assert!(start(vec![bad]).is_err(), "case {case}");
    }
    assert!(start(vec![w, raw_writer(&f, 1, 83)]).is_err());
    let shared = fixture(bytes.as_slice(), true, &[20]);
    assert!(Session::with_inputs(&POLICY, &prepare(&shared), &shared.transaction, &shared.cells, vec![raw_writer(&shared, 0, 20)])
        .is_err());
}

#[test]
fn raw_range_reads_wait_for_the_actual_owner_and_refuse_self_coverage() {
    let f = fixture(&[0; 128], false, &[0, 64]);
    let prep = prepare(&f);
    let start = |w| Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![w, raw_writer(&f, 1, 64)]);
    let mut reader = raw_writer(&f, 0, 0);
    let select = |offset| SigningPlan::Lock {
        lock_hash: f.cells[0].output.lock().calc_script_hash().unpack(),
        profile: Profile::ResolvedFields {
            personalization: *b"ckb-default-hash",
            fields: vec![Field::WitnessRange { range: WitnessRange { slot: 0, offset, length: 1 } }],
        },
    };
    reader.transcript = select(63);
    assert!(start(reader.clone()).is_err());
    reader.transcript = select(64);
    let mut live = start(reader).unwrap();
    let wave = live.ready().unwrap();
    assert_eq!(wave.len(), 1);
    assert_eq!(wave[0].writer, 1);
    let prior = sign(wave[0].clone());
    live.submit(prior.clone()).unwrap();
    let request = live.ready().unwrap().remove(0);
    assert_eq!(request.message.digest().unwrap(), blake2b_256(&prior.seal[..1]));
    live.submit(sign(request)).unwrap();
    live.finish().unwrap();
}

#[test]
fn raw_layout_refuses_invalid_extents_before_materialization() {
    use crate::signing::raw_seal_schema;
    let first = template(&[0; 128], 0, 0);
    assert!(raw_seal_schema(0, &[first.clone(), template(&[0; 128], 1, 63)]).is_err());
    assert!(raw_seal_schema(0, &[first.clone(), template(&[0; 128], 1, 64)]).is_ok());
    assert!(raw_seal_schema(0, &[template(&[], 0, u32::MAX)]).is_err());
    for n in [0, 65_537] {
        let mut invalid = first.clone();
        invalid.seal.placeholder = n;
        invalid.seal.minimum = n;
        invalid.seal.maximum = n;
        assert!(raw_seal_schema(0, &[invalid]).is_err());
    }
}

#[test]
fn ordinary_writer_reads_only_its_raw_predecessor_seal() {
    let f = fixture(&[&[0xfe][..], &[0; 64], &[0xff]].concat(), false, &[1]);
    let prep = prepare(&f);
    let mut ordinary = writer(1);
    ordinary.seal.slot = 1;
    ordinary.seal.offset = 0;
    ordinary.transcript = SigningPlan::Packed(Transcript {
        mode: Mode::Blake2b256 { personalization: b"ckb-default-hash".to_vec() },
        prefix: vec![],
        reads: vec![Read::Seal { writer: 0, frame: Frame::Raw }],
        suffix: vec![],
    });
    let mut session = Session::with_inputs(&POLICY, &prep, &f.transaction, &f.cells, vec![raw_writer(&f, 0, 1), ordinary]).unwrap();
    let mut ready = session.ready().unwrap();
    assert_eq!(ready.len(), 1);
    let first = sign(ready.remove(0));
    session.submit(first.clone()).unwrap();
    let second = sign(session.ready().unwrap().remove(0));
    assert_eq!(second.request.message.digest().unwrap(), blake2b_256(&first.seal));
    session.submit(second.clone()).unwrap();
    let signed = session.finish().unwrap().into_transaction();
    let args = WitnessArgs::from_slice(&signed.witnesses().get(1).unwrap().raw_data()).unwrap();
    assert_eq!(&args.lock().to_opt().unwrap().raw_data()[..], &second.seal);
}
