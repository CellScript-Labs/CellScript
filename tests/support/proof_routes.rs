// SPDX-License-Identifier: MIT
//! Conditional Type execution on independently admitted and compiled
//! ProtocolBundles. Use the pinned Co-Build CPC child and the real wallet.
use super::{compile, lock, package, wallet_bundles};
use anyhow::{ensure, Context as _, Result};
use cellscript::ckb_blake2b256 as hash;
use cellscript_artifact_checker::{
    transcript::{execution::Program, ByteConstraint, Span},
    CheckerBudgets,
};
use cellscript_ckb_adapter::{
    signing::{
        cpc::{secp_wallet_plan, Member, SealEncoding},
        Authority, Finalized, Frame, Mode, ProofAuthority, ProofCall, ProofDeployment, ProofExecution, ProofProbe, ProofRejection,
        ProofSession, ProofStage, Read, Request, Response, Seal, SealField, SigningPlan, Transcript, VerifierTrace, Writer,
    },
    ProtocolBundleLiveCellObservation as Cell, ProtocolBundleMaterializationEvidence as Materialization,
    ProtocolBundleReadyToSignEvidence as Preparation,
};
use ckb_testtool::{
    ckb_script::ScriptGroupType,
    ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*},
    context::Context,
};
use ckb_vm::{CoreMachine, Memory};
use secp256k1::{
    ecdsa::{RecoverableSignature, RecoveryId},
    schnorr::Signature,
    Message, PublicKey, Secp256k1, SecretKey,
};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, fs, num::NonZeroI8, rc::Rc, sync::Arc};

#[allow(dead_code)]
#[path = "cost_measurement.rs"]
mod cost_measurement;
#[allow(dead_code)]
#[path = "cost_trace.rs"]
mod cost_trace;

#[path = "proof_routes/extension.rs"]
mod extension;
#[path = "proof_routes/node.rs"]
mod node;
#[path = "proof_routes/same_key.rs"]
mod same_key;
#[path = "proof_routes/wallet.rs"]
mod wallet;

const MAX_CYCLES: u64 = 100_000_000;
const CHILD: &str = "1f55dc1cee96cfee4022a0ce9a6808c4d6056c460625b6f009a529d3c872f1f3";
const WALLET: u8 = 55;
const SINGLE: u8 = 1;
const JOINT: u8 = 2;
const APPROVER: u8 = 3;
const COSIGNER: u8 = 4;
const ALTERNATE: u8 = 5;

struct Routes {
    evidence: Materialization,
    signed: [Finalized; 2],
}

fn rejected_signature() -> ProofRejection {
    ProofRejection { verifier: NonZeroI8::new(1).unwrap(), policy: NonZeroI8::new(113).unwrap() }
}

fn secret(n: u8) -> SecretKey {
    SecretKey::from_slice(&[n; 32]).unwrap()
}

fn public(n: u8) -> PublicKey {
    PublicKey::from_secret_key(&Secp256k1::new(), &secret(n))
}

fn x(n: u8) -> [u8; 32] {
    public(n).x_only_public_key().0.serialize()
}

fn owner(n: u8) -> [u8; 32] {
    let mut id = hash(&x(n));
    id[20..].fill(0);
    id
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Packet {
    Fixed,
    Framed,
    SameKey,
}

impl Packet {
    fn ecdsa(self, id: u8) -> bool {
        self == Self::Framed && id == APPROVER
    }

    fn member(self, id: u8, verifier: [u8; 32]) -> Member {
        if self.ecdsa(id) {
            let mut key = hash(&public(id).serialize());
            key[20..].fill(0);
            Member { key, algorithm: 0, verifier, encoding: SealEncoding::U32Le { minimum: 41, maximum: 104 } }
        } else {
            Member { key: owner(id), algorithm: 7, verifier, encoding: SealEncoding::Fixed { bytes: 96 } }
        }
    }

    fn probe(self, id: u8) -> Vec<u8> {
        if self.ecdsa(id) {
            // A 45-byte control replaces a 96-byte reservation. The
            // compressed key is real and the eight zero bytes are invalid DER.
            let payload = [public(id).serialize().as_slice(), &[0u8; 8]].concat();
            self.member(id, [0; 32]).encoding.encode(&payload).unwrap()
        } else {
            [x(id).as_slice(), &[0u8; 64]].concat()
        }
    }
}

fn verifier_bindings(packet: Packet) -> String {
    let helpers: &[&str] = match packet {
        Packet::Fixed | Packet::SameKey => &["authenticate"],
        Packet::Framed => &["authenticate", "approve"],
    };
    helpers
        .iter()
        .map(|helper| {
            format!(
                r#"
[[deploy.ckb.trusted_external_verifiers]]
schema = "cellscript-trusted-external-verifier-v1"
name = "cpc-{helper}"
scope = "helper:{helper}"
operation = "spawn-wait"
adapter = "hex4-v1"
code_hash = "{CHILD}"
hash_type = "data"
source_identity = "Co-Build research/framed-cpc/verifier, pinned by CHILD"
applicability = "Conditional policy fixture with a direct verifier at CellDep index 1"
trust_basis = "Pinned child ELF and independent native verification of the test signatures"
guarantees = ["Verifies the selected CPC proof against the supplied digest and identity"]
"#
            )
        })
        .collect()
}

fn policy_source(verifier: [u8; 32], packet: Packet) -> String {
    let mut source = match packet {
        Packet::Fixed => include_str!("proof_routes.cell.in"),
        Packet::Framed => include_str!("proof_routes_framed.cell.in"),
        Packet::SameKey => include_str!("proof_routes_same_key.cell.in"),
    }
    .to_owned();
    for (name, bytes) in [
        ("VERIFIER", verifier),
        ("JOINT_KEY", x(JOINT)),
        ("SINGLE_KEY", x(SINGLE)),
        ("JOINT_OWNER", owner(JOINT)),
        ("SINGLE_OWNER", owner(SINGLE)),
        ("APPROVER", packet.member(APPROVER, verifier).key),
        ("COSIGNER", owner(COSIGNER)),
        ("ALTERNATE", owner(ALTERNATE)),
    ] {
        let literal = bytes.iter().map(|b| format!("\\x{b:02x}")).collect::<String>();
        source = source.replace(name, &format!("Hash::from_bytes(b\"{literal}\")"));
    }
    source
}

impl Packet {
    fn branch(self, proof: &[u8]) -> Result<u8> {
        let (key, signature) = proof.split_first_chunk::<32>().context("missing proof key")?;
        if self == Self::SameKey {
            ensure!(key == &x(SINGLE) && signature.len() == 64, "expected common proof key and signature");
            return Ok(if signature[0] & 1 == 0 { SINGLE } else { JOINT });
        }
        [SINGLE, JOINT].into_iter().find(|&id| key == &x(id)).context("unexpected policy key")
    }

    fn members(self, route: u8) -> Vec<(u8, &'static [u8])> {
        if self == Self::SameKey {
            let second = if route == SINGLE { APPROVER } else { ALTERNATE };
            vec![(SINGLE, b"proof-v1"), (second, b"approve-v1"), (COSIGNER, b"extra-v1")]
        } else if route == JOINT {
            vec![(route, b"proof-v1"), (APPROVER, b"joint-v1"), (COSIGNER, b"extra-v1")]
        } else {
            vec![(route, b"proof-v1"), (APPROVER, b"single-v1")]
        }
    }

    fn first(self, request: Request, route: u8) -> Response {
        if self == Self::SameKey {
            same_key::proof(request, route)
        } else {
            sign(self, request, route)
        }
    }
}

struct Policy<'a> {
    packet: Packet,
    context: &'a Context,
    deployment: ProofDeployment<'a>,
    child: [u8; 32],
    lock: packed::Script,
}

impl Policy<'_> {
    fn plan(&self, tx: &TransactionView, root: u8) -> Result<Vec<Writer>> {
        let mut writers = Vec::new();
        let policy = self.deployment.script.calc_script_hash().unpack();
        let interface = hex::decode(self.deployment.program.interface_hash())?.try_into().unwrap();
        let executable = hash(self.deployment.loaded);
        let replay_context = tx.hash().unpack();
        for (i, (id, domain)) in self.packet.members(root).into_iter().enumerate() {
            let member = self.packet.member(id, self.child);
            let (minimum, maximum) = member.encoding.encoded_bounds()?;
            let mut reads = vec![Read::Packed {
                span: Span { offset: 12, length: tx.data().raw().as_slice().len().try_into()? },
                frame: Frame::Raw,
            }];
            reads.extend((0..i).map(|writer| Read::Seal { writer, frame: Frame::Raw }));
            writers.push(Writer {
                owner: if i == 0 && self.packet != Packet::SameKey { hash(&[x(SINGLE), x(JOINT)].concat()) } else { member.key },
                policy,
                verifier: self.child,
                replay_context,
                interface,
                executable,
                transcript: SigningPlan::Packed(Transcript {
                    mode: Mode::Blake2b256 { personalization: domain.to_vec() },
                    prefix: vec![],
                    reads,
                    suffix: vec![],
                }),
                seal: Seal { field: SealField::Lock {}, slot: 1, offset: 96 * i as u32, minimum, maximum, placeholder: 96 },
                after: Default::default(),
            });
        }
        let lock_hash = self.lock.calc_script_hash().unpack();
        let wallet = self.lock.code_hash().unpack();
        writers.push(Writer {
            owner: hash(&public(WALLET).serialize()),
            policy: lock_hash,
            verifier: wallet,
            replay_context,
            interface: lock_hash,
            executable: wallet,
            transcript: secp_wallet_plan(tx, lock_hash)?,
            seal: Seal { field: SealField::Lock {}, slot: 0, offset: 0, minimum: 65, maximum: 65, placeholder: 65 },
            after: Default::default(),
        });
        Ok(writers)
    }

    fn calls(&self, _: &TransactionView, proof: &Response) -> Result<Vec<ProofCall>> {
        self.route_calls(self.packet.branch(&proof.seal)?)
    }

    fn controls(&self, _: &TransactionView) -> Result<Vec<ProofProbe>> {
        [SINGLE, JOINT]
            .into_iter()
            .map(|id| {
                let mut seal = self.packet.probe(self.packet.members(id)[0].0);
                if self.packet == Packet::SameKey {
                    seal[32] = u8::from(id == JOINT);
                }
                Ok(ProofProbe { calls: self.route_calls(id)?, seal, rejection: rejected_signature() })
            })
            .collect()
    }

    fn route_calls(&self, root: u8) -> Result<Vec<ProofCall>> {
        self.packet
            .members(root)
            .into_iter()
            .map(|(id, domain)| {
                // These distinct domains are fixed in the policy source. Select
                // independently of any digest observed at runtime.
                let mut matches = self.deployment.sites.sites().iter().enumerate().filter_map(|(index, op)| {
                    let site = op.packed()?;
                    matches!(&site.constraints.personalization, ByteConstraint::Literal { bytes } if bytes.as_slice() == domain)
                        .then_some(index)
                });
                let site = matches.next().context("missing policy hash site")?;
                ensure!(matches.next().is_none(), "ambiguous policy hash site");
                Ok(ProofCall { site, member: self.packet.member(id, self.child) })
            })
            .collect()
    }
}

impl Authority for Policy<'_> {
    fn authorize(&self, _: &Preparation, tx: &TransactionView, writers: &[Writer]) -> Result<()> {
        ensure!(writers == self.plan(tx, SINGLE)?.as_slice() || writers == self.plan(tx, JOINT)?.as_slice(), "unexpected authority");
        Ok(())
    }

    fn verify(&self, writer: &Writer, response: &Response, tx: &TransactionView) -> Result<()> {
        let secp = Secp256k1::new();
        let digest = response.request.message.digest()?;
        if matches!(writer.transcript, SigningPlan::Lock { .. }) {
            let sig = RecoverableSignature::from_compact(&response.seal[..64], RecoveryId::try_from(i32::from(response.seal[64]))?)?;
            ensure!(secp.recover_ecdsa(&Message::from_digest(digest), &sig)? == public(WALLET));
        } else {
            let route = if response.request.writer == 0 {
                self.packet.branch(&response.seal)?
            } else {
                self.packet.branch(extra_lock(tx).get(..96).context("missing first proof")?)?
            };
            let id = self.packet.members(route).get(response.request.writer).context("unknown member")?.0;
            let member = self.packet.member(id, self.child);
            if response.request.writer != 0 || self.packet == Packet::SameKey {
                ensure!(writer.owner == member.key, "wrong writer for proof");
            }
            let proof = member.encoding.decode(&response.seal)?;
            if self.packet.ecdsa(id) {
                ensure!(proof[..33] == public(id).serialize());
                let signature = secp256k1::ecdsa::Signature::from_der(&proof[33..])?;
                ensure!(signature.serialize_der().as_ref() == &proof[33..]);
                secp.verify_ecdsa(&Message::from_digest(digest), &signature, &public(id))?;
            } else {
                ensure!(proof[..32] == x(id));
                secp.verify_schnorr(&Signature::from_slice(&proof[32..])?, &digest, &public(id).x_only_public_key().0)?;
            }
        }
        Ok(())
    }

    fn verify_final(&self, _: &Preparation, tx: &TransactionView) -> Result<()> {
        self.context.verify_tx(tx, MAX_CYCLES).map_err(|error| anyhow::anyhow!("{error:?}"))?;
        Ok(())
    }
}

impl ProofAuthority for Policy<'_> {
    fn routes(&self, _: &Preparation, tx: &TransactionView) -> Result<Vec<Vec<Writer>>> {
        Ok(vec![self.plan(tx, SINGLE)?, self.plan(tx, JOINT)?])
    }
    fn select(&self, _: &Preparation, _: &TransactionView, proof: &Response) -> Result<usize> {
        Ok(usize::from(self.packet.branch(&proof.seal)? == JOINT))
    }
}

fn sign(packet: Packet, request: Request, id: u8) -> Response {
    let digest = request.message.digest().unwrap();
    let secp = Secp256k1::new();
    let seal = if id == WALLET {
        wallet_seal(digest)
    } else if packet.ecdsa(id) {
        let der = secp.sign_ecdsa(&Message::from_digest(digest), &secret(id)).serialize_der();
        let payload = [public(id).serialize().as_slice(), der.as_ref()].concat();
        packet.member(id, [0; 32]).encoding.encode(&payload).unwrap()
    } else {
        let sig = secp.sign_schnorr_no_aux_rand(&digest, &secret(id).keypair(&secp));
        [x(id).as_slice(), &sig[..]].concat()
    };
    Response { request, seal }
}

fn wallet_seal(digest: [u8; 32]) -> Vec<u8> {
    let sig = Secp256k1::new().sign_ecdsa_recoverable(&Message::from_digest(digest), &secret(WALLET));
    let (recid, bytes) = sig.serialize_compact();
    let mut seal = bytes.to_vec();
    seal.push(i32::from(recid) as u8);
    seal
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Observation {
    Actual,
    FirstKey,
    ChangedProof,
    MissingChild,
    WrongKey,
    WrongProgram,
    WrongDigest,
    WrongCandidate,
    WrongVerifierExit,
    MissingVerifierExit,
    DifferentProcess,
    RepeatedExit,
    WrongExit,
}

impl Policy<'_> {
    fn observe(
        &self,
        tx: &TransactionView,
        script: &packed::Script,
        trace: VerifierTrace,
        case: Observation,
    ) -> Result<ProofExecution> {
        let children = trace.clone();
        let loads = Rc::new(RefCell::new(0));
        let count = loads.clone();
        let stepped = cost_trace::with_root_observer(
            Box::new(move |vm, pc| {
                let regs: [u64; 32] = vm.registers().try_into().unwrap();
                trace
                    .step(pc, &regs, |ptr, buf| {
                        let Ok(bytes) = vm.memory_mut().load_bytes(ptr, buf.len() as u64) else { return false };
                        buf.copy_from_slice(&bytes);
                        true
                    })
                    .unwrap();
            }),
            || {
                cost_trace::with_child_observer(
                    Box::new(move |event| {
                        let (vm, loaded, args) = match event {
                            cost_trace::ChildEvent::Load { vm, program, argv } => (vm, program, argv),
                            cost_trace::ChildEvent::Exit { vm, status } => {
                                if case == Observation::MissingVerifierExit {
                                    return;
                                }
                                let id = if case == Observation::DifferentProcess { vm + 1 } else { vm };
                                let code = if case == Observation::WrongVerifierExit { status ^ 1 } else { status };
                                let result = children.child_exit(id, code);
                                if case == Observation::Actual {
                                    result.unwrap();
                                }
                                if case == Observation::RepeatedExit {
                                    let _ = children.child_exit(id, code);
                                }
                                return;
                            }
                        };
                        let mut args = args.to_vec();
                        *count.borrow_mut() += 1;
                        if *count.borrow() == if case == Observation::FirstKey { 1 } else { 2 } {
                            let change = match case {
                                Observation::MissingChild => return,
                                Observation::ChangedProof => Some(1),
                                Observation::WrongDigest => Some(2),
                                Observation::FirstKey | Observation::WrongKey => Some(3),
                                _ => None,
                            };
                            if let Some(index) = change {
                                let mut bytes = args[index].to_vec();
                                bytes[0] = if bytes[0] == b'a' { b'b' } else { b'a' };
                                args[index] = Bytes::from(bytes);
                            }
                        }
                        let program = if case == Observation::WrongProgram { b"wrong".as_slice() } else { loaded };
                        // Deliberately ignore errors for altered observations.
                        // The adapter must still reject at completion.
                        let event = children.child(vm, program, &args);
                        if case == Observation::Actual {
                            event.unwrap();
                        }
                    }),
                    || cost_trace::measure(self.context, tx, script, ScriptGroupType::Type, MAX_CYCLES),
                )
            },
        );
        ensure!(stepped.status == "measured", "{:?}", stepped.unavailable_reason);
        ensure!(stepped.authoritative_cycles.is_some() && stepped.authoritative_cycles == stepped.stepped_cycles);
        ensure!(stepped.vms.len() == 1 + *loads.borrow());
        ensure!(stepped.vms.iter().all(|vm| vm.generation == 0));
        ensure!(stepped.vms[0].vm_id == 0 && stepped.vms[0].program_sha256 == hex::encode(Sha256::digest(self.deployment.loaded)));
        let mut packed_hash = hash(tx.data().as_slice());
        if case == Observation::WrongCandidate {
            packed_hash[0] ^= 1;
        }
        let exit = stepped.exit_code.context("no Type exit")?;
        Ok(ProofExecution {
            packed_hash,
            script_hash: script.calc_script_hash().unpack(),
            executable: hash(self.deployment.loaded),
            exit: if case == Observation::WrongExit { exit ^ 1 } else { exit },
        })
    }
}

// Reference construction uses packed CKB entities directly. It never
// resolves SDK coordinates or reads offsets from the transcript.
fn extra_lock(tx: &TransactionView) -> Bytes {
    let witness = tx.witnesses().get(1).unwrap().raw_data();
    let args = packed::WitnessArgs::from_slice(&witness).unwrap();
    assert!(args.input_type().to_opt().is_none() && args.output_type().to_opt().is_none());
    args.lock().to_opt().unwrap().raw_data()
}

fn policy_digest(tx: &TransactionView, domain: &[u8], ordered: &[&[u8]]) -> [u8; 32] {
    let mut reference = blake2b_simd::Params::new().hash_length(32).personal(domain).to_state();
    reference.update(tx.data().raw().as_slice());
    for bytes in ordered {
        reference.update(bytes);
    }
    reference.finalize().as_bytes().try_into().unwrap()
}

fn wallet_digest(tx: &TransactionView) -> [u8; 32] {
    let mut reference = blake2b_simd::Params::new().hash_length(32).personal(b"ckb-default-hash").to_state();
    reference.update(tx.hash().as_slice());
    let head = packed::WitnessArgs::from_slice(&tx.witnesses().get(0).unwrap().raw_data()).unwrap();
    let blank = head.as_builder().lock(Some(Bytes::from(vec![0; 65])).pack()).build();
    let extra = tx.witnesses().get(1).unwrap().raw_data();
    for bytes in [blank.as_slice(), extra.as_ref()] {
        reference.update(&(bytes.len() as u64).to_le_bytes());
        reference.update(bytes);
    }
    reference.finalize().as_bytes().try_into().unwrap()
}

// The VM suite also alters observations to test the trace verifier.
// Node controls instead change actual transaction bytes before execution.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Controls {
    Trace,
    Node,
}

fn exercise(
    policy: &Policy<'_>,
    prep: &Preparation,
    tx: &TransactionView,
    input: &Cell,
    root: u8,
    sdk: &std::path::Path,
    controls: Controls,
) -> Finalized {
    let sign = |request, id| sign(policy.packet, request, id);
    let start = || ProofSession::new(policy, prep, tx, std::slice::from_ref(input)).unwrap();
    let mut session = start();
    let common = session.ready().unwrap().remove(0);
    assert_eq!(common.message.digest().unwrap(), policy_digest(tx, b"proof-v1", &[]));
    let preflight = session
        .review_first(
            &policy.deployment,
            &common,
            |tx| policy.controls(tx),
            |tx, script, trace| policy.observe(tx, script, trace, Observation::Actual),
        )
        .unwrap();
    assert_eq!(preflight.request(), &common);
    let reviewed = preflight.reviews();
    assert_eq!(reviewed.len(), 2);
    assert_ne!(reviewed[0].packed_hash, reviewed[1].packed_hash);
    for review in reviewed {
        let [call] = review.calls.as_slice() else { panic!("expected exactly one common proof hash") };
        assert_eq!(call.descriptor, common.descriptor);
        assert_eq!(call.digest, common.message.digest().unwrap());
    }
    if root == SINGLE && controls == Controls::Trace {
        for case in ["missing", "duplicate", "order", "width", "future", "domain", "site"] {
            let mut controls = policy.controls(tx).unwrap();
            match case {
                "missing" => {
                    controls.pop();
                }
                "duplicate" => controls[1].seal = controls[0].seal.clone(),
                "order" => controls.swap(0, 1),
                "width" => {
                    controls[1].seal.pop();
                }
                "future" => controls[1].calls[2].member.key = owner(SINGLE),
                // Valid index and span count, wrong personalization.
                "domain" => controls[1].calls[1].site = controls[0].calls[if policy.packet == Packet::SameKey { 2 } else { 1 }].site,
                _ => controls[1].calls[0].site = usize::MAX,
            }
            assert!(
                session
                    .review_first(
                        &policy.deployment,
                        &common,
                        |_| Ok(controls.clone()),
                        |_, _, _| panic!("invalid controls reached the observer: {case}"),
                    )
                    .is_err(),
                "{case}"
            );
        }
        for case in [
            Observation::FirstKey,
            Observation::WrongProgram,
            Observation::WrongCandidate,
            Observation::WrongVerifierExit,
            Observation::MissingVerifierExit,
            Observation::DifferentProcess,
            Observation::RepeatedExit,
            Observation::WrongExit,
        ] {
            assert!(session
                .review_first(
                    &policy.deployment,
                    &common,
                    |tx| policy.controls(tx),
                    |tx, script, trace| policy.observe(tx, script, trace, case),
                )
                .is_err());
        }
    }
    assert_eq!(session.candidate().data().as_slice(), tx.data().as_slice());
    assert!(session.responses().is_empty());
    assert!(session.checkpoint().is_err());
    assert_eq!(session.ready().unwrap(), std::slice::from_ref(&common));
    let mut invalid = policy.packet.first(common.clone(), root);
    invalid.seal[95] ^= 1;
    assert!(session.submit(invalid).is_err());
    session.submit(policy.packet.first(common.clone(), root)).unwrap();
    assert!(session
        .review_first(
            &policy.deployment,
            &common,
            |tx| policy.controls(tx),
            |_, _, _| panic!("selected route reached the first-proof observer"),
        )
        .is_err());
    let saved = session.checkpoint().unwrap();
    session = start().resume(&saved.bytes, &saved.commitment).unwrap();
    let members = policy.packet.members(root);
    for (index, &(id, domain)) in members.iter().enumerate().skip(1) {
        let [request]: [Request; 1] = session.ready().unwrap().try_into().unwrap();
        assert_eq!(request.writer, index);
        let prior = extra_lock(session.candidate());
        let mut chunks = vec![&prior[..96]];
        if index == 2 {
            let approval = &prior[96..prior.len() - 96];
            if policy.packet == Packet::Framed {
                let length = u32::from_le_bytes(approval[..4].try_into().unwrap()) as usize;
                assert_eq!(4 + length, approval.len());
                assert_ne!(policy_digest(tx, domain, &[chunks[0], &approval[4..]]), request.message.digest().unwrap());
            }
            chunks.push(approval);
        }
        assert_eq!(request.message.digest().unwrap(), policy_digest(tx, domain, &chunks));
        // In the same-key experiment the second probe is a genuine signature
        // over this exact request, made by the other route's approver. Replay
        // must reach precisely this verifier, fail there and skip the third.
        let other = if index == 1 && policy.packet == Packet::SameKey {
            Some(sign(request.clone(), if id == APPROVER { ALTERNATE } else { APPROVER }))
        } else {
            None
        };
        let control = other.as_ref().map(|r| r.seal.clone()).unwrap_or_else(|| policy.packet.probe(id));
        // Neither the flexible common owner nor an unexecuted future
        // member can be rebound to a different key, algorithm or site.
        for case in ["proof", "algorithm", "site"] {
            assert!(session
                .review_type(
                    &preflight,
                    ProofStage::Approval { request: &request, seal: &control, rejection: rejected_signature() },
                    |tx, proof| {
                        let mut calls = policy.calls(tx, proof)?;
                        match case {
                            "proof" => calls[0].member.key = owner(if calls[0].member.key == owner(JOINT) { SINGLE } else { JOINT }),
                            "algorithm" => calls.last_mut().unwrap().member.algorithm ^= 1,
                            _ => calls.last_mut().unwrap().site = calls[0].site,
                        }
                        Ok(calls)
                    },
                    |_, _, _| panic!("changed {case} reached the observer")
                )
                .is_err());
        }
        if policy.packet.ecdsa(id) {
            let mut broken = control.clone();
            broken[0] ^= 1;
            assert!(session
                .review_type(
                    &preflight,
                    ProofStage::Approval { request: &request, seal: &broken, rejection: rejected_signature() },
                    |tx, proof| policy.calls(tx, proof),
                    |_, _, _| panic!("invalid frame reached the observer"),
                )
                .is_err());
            // The selector looks unchanged on the live candidate but
            // changes on the resized control. Check on both sides of the VM.
            for before in [true, false] {
                let observed = std::cell::Cell::new(false);
                let review = session.review_type(
                    &preflight,
                    ProofStage::Approval { request: &request, seal: &control, rejection: rejected_signature() },
                    |tx, proof| {
                        let mut calls = policy.calls(tx, proof)?;
                        if extra_lock(tx).len() != prior.len() && (before || observed.get()) {
                            calls[0].member.algorithm ^= 1;
                        }
                        Ok(calls)
                    },
                    |tx, script, trace| {
                        observed.set(true);
                        policy.observe(tx, script, trace, Observation::Actual)
                    },
                );
                assert!(review.is_err());
                assert_eq!(observed.get(), !before);
                assert_eq!(extra_lock(session.candidate()), prior);
            }
        }
        let review = session
            .review_type(
                &preflight,
                ProofStage::Approval { request: &request, seal: &control, rejection: rejected_signature() },
                |tx, proof| policy.calls(tx, proof),
                |probe, script, trace| {
                    let lock = extra_lock(probe);
                    let offset = prior.len() - 96 * (3 - index);
                    assert_eq!(&lock[..offset], &prior[..offset]);
                    assert_eq!(&lock[offset..offset + control.len()], &control);
                    assert_eq!(&lock[offset + control.len()..], &prior[offset + 96..]);
                    policy.observe(probe, script, trace, Observation::Actual)
                },
            )
            .unwrap();
        assert_eq!(review.calls.len(), index + 1);
        assert_eq!(extra_lock(session.candidate()), prior);
        let mut stale = sign(request.clone(), id);
        stale.request.predecessors.clear();
        assert!(session.submit(stale).is_err());
        let signed = sign(request, id);
        if let Some(other) = other {
            assert!(session.submit(other).is_err());
            assert_eq!(session.ready().unwrap().as_slice(), std::slice::from_ref(&signed.request));
            assert_eq!(extra_lock(session.candidate()), prior);
        }
        if policy.packet.ecdsa(id) {
            let mut broken = signed.clone();
            broken.seal[0] ^= 1;
            assert!(session.submit(broken).is_err());
            assert_eq!(extra_lock(session.candidate()), prior);
            assert!(signed.seal.len() > 96 && signed.seal.len() <= 108);
        }
        session.submit(signed).unwrap();
        let bytes = session.candidate().data().as_bytes();
        let saved = session.checkpoint().unwrap();
        session = start().resume(&saved.bytes, &saved.commitment).unwrap();
        assert_eq!(session.candidate().data().as_bytes(), bytes);
    }
    let [wallet]: [Request; 1] = session.ready().unwrap().try_into().unwrap();
    assert_eq!(wallet.writer, members.len());
    assert_eq!(wallet.predecessors.len(), members.len());
    assert_eq!(wallet.message.digest().unwrap(), wallet_digest(session.candidate()));
    let before = session
        .review_type(
            &preflight,
            ProofStage::Wallet(&wallet),
            |tx, proof| policy.calls(tx, proof),
            |tx, script, trace| policy.observe(tx, script, trace, Observation::Actual),
        )
        .unwrap();
    session.submit(sign(wallet, WALLET)).unwrap();
    let review = |case| {
        session.review_type(
            &preflight,
            ProofStage::Signed,
            |tx, proof| policy.calls(tx, proof),
            |tx, script, trace| policy.observe(tx, script, trace, case),
        )
    };
    let after = review(Observation::Actual).unwrap();
    assert_eq!(before.calls, after.calls);
    assert_ne!(before.packed_hash, after.packed_hash);
    assert_eq!(after.calls.len(), members.len());
    if root == JOINT && controls == Controls::Trace {
        for changed in [
            Observation::ChangedProof,
            Observation::MissingChild,
            Observation::WrongKey,
            Observation::WrongProgram,
            Observation::WrongDigest,
            Observation::WrongCandidate,
            Observation::WrongVerifierExit,
            Observation::MissingVerifierExit,
            Observation::DifferentProcess,
            Observation::RepeatedExit,
            Observation::WrongExit,
        ] {
            assert!(review(changed).is_err());
        }
    }
    if input.output.type_().is_none() {
        // The generated wallet requires a policy on the spent Cell. The
        // native fixture can initialize that policy on a new output.
        assert_eq!(start().wallet_binding(&preflight).unwrap_err().to_string(), "missing policy Type");
    } else {
        wallet::compare(sdk, policy, input, &preflight, &session);
    }
    let signed = session.finish().unwrap();
    let receipt = signed.receipt();
    let selected = receipt.selection.as_ref().unwrap();
    assert_eq!(selected.proof_session, preflight.request().session);
    assert_eq!(selected.route, usize::from(root == JOINT));
    assert_eq!(receipt.artifact_assurance, prep.artifact_assurance);
    assert_eq!(receipt.approvals[0].request, preflight.request().commitment().unwrap());
    assert_eq!(receipt.approvals.len(), members.len() + 1);
    assert_eq!(receipt.signed_serialized_transaction_hash, format!("0x{}", hex::encode(after.packed_hash)));
    let packed = signed.transaction().data();
    for (i, row) in receipt.approvals.iter().enumerate() {
        let offset = row.packed_offset as usize;
        let bytes = &packed.as_slice()[offset..offset + row.length as usize];
        assert_eq!(row.writer, i);
        assert_eq!(row.seal_hash, format!("0x{}", hex::encode(hash(bytes))));
    }
    signed
}

fn admit([elf, metadata, record, map]: [&[u8]; 4]) -> Arc<Program> {
    let (_, program) = Program::admit(elf, metadata, record, map, &CheckerBudgets::default()).unwrap();
    Arc::new(program)
}

#[test]
fn conditional_policy_has_one_checked_site_for_each_declared_message() {
    for packet in [Packet::Fixed, Packet::Framed, Packet::SameKey] {
        check_sites(packet);
    }
}

fn check_sites(packet: Packet) {
    let dir = tempfile::tempdir().unwrap();
    let child = hex::decode(CHILD).unwrap().try_into().unwrap();
    package(dir.path(), "app", &policy_source(child, packet), &verifier_bindings(packet));
    lock(dir.path());
    for diagnostics in [cellscript::CompilerDiagnostics::default(), cellscript::CompilerDiagnostics::without_optimizations()] {
        let source = compile(dir.path(), diagnostics);
        let program = admit(source.bundle());
        let mut domains = program
            .sites()
            .iter()
            .map(|op| {
                let ByteConstraint::Literal { bytes } = &op.packed().unwrap().constraints.personalization else {
                    panic!("dynamic policy domain");
                };
                String::from_utf8(bytes.clone()).unwrap()
            })
            .collect::<Vec<_>>();
        domains.sort();
        if packet == Packet::SameKey {
            assert_eq!(domains, ["approve-v1", "extra-v1", "proof-v1"]);
        } else {
            assert_eq!(domains, ["extra-v1", "joint-v1", "proof-v1", "single-v1"]);
        }
    }
}

#[test]
#[ignore = "requires the pinned Co-Build framed CPC verifier ELF"]
fn verified_proof_selects_the_type_calls_and_the_wallet_covers_the_final_extra_witness() {
    for packet in [Packet::Fixed, Packet::Framed] {
        check_both_routes(packet);
    }
}

#[test]
#[ignore = "requires the pinned Co-Build framed CPC verifier ELF"]
fn same_key_proof_bytes_select_the_next_approver() {
    check_both_routes(Packet::SameKey);
}

fn check_both_routes(packet: Packet) {
    let child = fs::read(std::env::var_os("CELLSCRIPT_CPC_VERIFIER_ELF").expect("provide the pinned CPC verifier")).unwrap();
    let verifier = hash(&child);
    assert_eq!(hex::encode(verifier), CHILD);
    let dir = tempfile::tempdir().unwrap();
    let bundle = wallet_bundles(dir.path(), &policy_source(verifier, packet), Some(&child), &verifier_bindings(packet));
    let program = admit(bundle.checked.bundle());
    let input = Cell { out_point: bundle.input.clone(), output: bundle.input_cell.clone(), data: Bytes::new() };
    let script = input.output.type_().to_opt().unwrap();
    let mut results = Vec::new();
    for (sdk, tx, evidence) in
        [("sdk", &bundle.tx, &bundle.evidence), ("checked-sdk", &bundle.independent_tx, &bundle.independent_evidence)]
    {
        let prep = bundle.ready(tx, evidence);
        let manifest = fs::read(dir.path().join(sdk).join("cellscript-builder-manifest.json")).unwrap();
        let sites = prep.signing_sites(&evidence.bundle_hash, "app", &manifest).unwrap();
        let policy = Policy {
            packet,
            context: &bundle.context,
            deployment: ProofDeployment { sites: &sites, program: &program, loaded: bundle.source.artifact(), script: &script },
            child: verifier,
            lock: input.output.lock(),
        };
        let short = exercise(&policy, &prep, tx, &input, SINGLE, &dir.path().join(sdk), Controls::Trace).into_transaction();
        let joint = exercise(&policy, &prep, tx, &input, JOINT, &dir.path().join(sdk), Controls::Trace).into_transaction();
        if packet == Packet::Framed {
            // Preserve the proof and final approval bytes. Alter only
            // the length preceding the middle ECDSA proof.
            let mut bytes = joint.witnesses().get(1).unwrap().raw_data().to_vec();
            bytes[20 + 96] ^= 1;
            let edited =
                joint.as_advanced_builder().set_witnesses(vec![joint.witnesses().get(0).unwrap(), Bytes::from(bytes).pack()]).build();
            let group = cost_trace::measure(&bundle.context, &edited, &script, ScriptGroupType::Type, MAX_CYCLES);
            assert_eq!(group.status, "measured", "{:?}", group.unavailable_reason);
            assert_eq!(group.exit_code, Some(111));
        }
        assert_eq!(short.hash(), joint.hash());
        assert_ne!(short.witnesses().get(0).unwrap().as_slice(), joint.witnesses().get(0).unwrap().as_slice());
        // Both Type witnesses are valid for the same raw transaction.
        // Swapping them must invalidate the ordinary wallet.
        let stale = short
            .as_advanced_builder()
            .set_witnesses(vec![short.witnesses().get(0).unwrap(), joint.witnesses().get(1).unwrap()])
            .build();
        assert!(bundle.context.verify_tx(&stale, MAX_CYCLES).is_err());
        // Test the Type alone so an early wallet rejection cannot mask
        // omission of the last approval or acceptance of an unused slot.
        if packet == Packet::SameKey {
            for changed in same_key::wrong_approvers(&short, &joint) {
                let group = cost_trace::measure(&bundle.context, &changed, &script, ScriptGroupType::Type, MAX_CYCLES);
                assert_eq!(group.status, "measured", "{:?}", group.unavailable_reason);
                assert_eq!(group.exit_code, Some(113));
            }
        }
        for (tx, expected) in [(&short, if packet == Packet::SameKey { 113 } else { 114 }), (&joint, 113)] {
            let mut bytes = tx.witnesses().get(1).unwrap().raw_data().to_vec();
            *bytes.last_mut().unwrap() ^= 1;
            let edited =
                tx.as_advanced_builder().set_witnesses(vec![tx.witnesses().get(0).unwrap(), Bytes::from(bytes).pack()]).build();
            let group = cost_trace::measure(&bundle.context, &edited, &script, ScriptGroupType::Type, MAX_CYCLES);
            assert_eq!(group.status, "measured", "{:?}", group.unavailable_reason);
            assert_eq!(group.exit_code, Some(expected));
        }
        let extended =
            extension::both_routes(dir.path(), &bundle, sdk, &policy, &input, |_, _, _, request| sign(packet, request, WALLET))
                .map(|pair| pair.signed.map(|signed| signed.transaction().data().as_bytes()));
        results.push((short.data().as_bytes(), joint.data().as_bytes(), extended));
    }
    assert_eq!(results[0], results[1]);
}
