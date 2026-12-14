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
        Authority, Frame, Mode, ProofAuthority, ProofCall, ProofDeployment, ProofExecution, ProofSession, ProofStage, ProofTrace,
        Read, Request, Response, Seal, SealField, SigningPlan, Transcript, Writer,
    },
    ProtocolBundleLiveCellObservation as Cell, ProtocolBundleReadyToSignEvidence as Preparation,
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

const MAX_CYCLES: u64 = 100_000_000;
const CHILD: &str = "1f55dc1cee96cfee4022a0ce9a6808c4d6056c460625b6f009a529d3c872f1f3";
const WALLET: u8 = 55;
const SINGLE: u8 = 1;
const JOINT: u8 = 2;
const APPROVER: u8 = 3;
const COSIGNER: u8 = 4;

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

fn policy_source(verifier: [u8; 32]) -> String {
    let mut source = include_str!("proof_routes.cell.in").to_owned();
    for (name, bytes) in [
        ("VERIFIER", verifier),
        ("JOINT_KEY", x(JOINT)),
        ("SINGLE_KEY", x(SINGLE)),
        ("JOINT_OWNER", owner(JOINT)),
        ("SINGLE_OWNER", owner(SINGLE)),
        ("APPROVER", owner(APPROVER)),
        ("COSIGNER", owner(COSIGNER)),
    ] {
        let literal = bytes.iter().map(|b| format!("\\x{b:02x}")).collect::<String>();
        source = source.replace(name, &format!("Hash::from_bytes(b\"{literal}\")"));
    }
    source
}

fn branch(proof: &[u8]) -> Result<u8> {
    let (key, _) = proof.split_first_chunk::<32>().context("missing proof key")?;
    [SINGLE, JOINT].into_iter().find(|&id| key == &x(id)).context("unexpected policy key")
}

fn members(root: u8) -> Vec<(u8, &'static [u8])> {
    if root == JOINT {
        vec![(root, b"proof-v1"), (APPROVER, b"joint-v1"), (COSIGNER, b"extra-v1")]
    } else {
        vec![(root, b"proof-v1"), (APPROVER, b"single-v1")]
    }
}

struct Policy<'a> {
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
        for (i, (id, domain)) in members(root).into_iter().enumerate() {
            let mut reads = vec![Read::Packed {
                span: Span { offset: 12, length: tx.data().raw().as_slice().len().try_into()? },
                frame: Frame::Raw,
            }];
            reads.extend((0..i).map(|writer| Read::Seal { writer, frame: Frame::Raw }));
            writers.push(Writer {
                owner: if i == 0 { hash(&[x(SINGLE), x(JOINT)].concat()) } else { owner(id) },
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
                seal: Seal { field: SealField::Lock {}, slot: 1, offset: 96 * i as u32, minimum: 96, maximum: 96, placeholder: 96 },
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
        members(branch(&proof.seal)?)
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
                Ok(ProofCall {
                    site,
                    member: Member { key: owner(id), algorithm: 7, verifier: self.child, encoding: SealEncoding::Fixed { bytes: 96 } },
                })
            })
            .collect()
    }
}

impl Authority for Policy<'_> {
    fn authorize(&self, _: &Preparation, tx: &TransactionView, writers: &[Writer]) -> Result<()> {
        ensure!(writers == self.plan(tx, SINGLE)?.as_slice() || writers == self.plan(tx, JOINT)?.as_slice(), "unexpected authority");
        Ok(())
    }

    fn verify(&self, writer: &Writer, response: &Response, _: &TransactionView) -> Result<()> {
        let secp = Secp256k1::new();
        let digest = response.request.message.digest()?;
        if matches!(writer.transcript, SigningPlan::Lock { .. }) {
            let sig = RecoverableSignature::from_compact(&response.seal[..64], RecoveryId::try_from(i32::from(response.seal[64]))?)?;
            ensure!(secp.recover_ecdsa(&Message::from_digest(digest), &sig)? == public(WALLET));
        } else {
            let id = match response.request.writer {
                0 => branch(&response.seal)?,
                1 => APPROVER,
                2 => COSIGNER,
                _ => anyhow::bail!("unknown member"),
            };
            ensure!(response.seal[..32] == x(id));
            secp.verify_schnorr(&Signature::from_slice(&response.seal[32..])?, &digest, &public(id).x_only_public_key().0)?;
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
        Ok(usize::from(branch(&proof.seal)? == JOINT))
    }
}

fn sign(request: Request, id: u8) -> Response {
    let digest = request.message.digest().unwrap();
    let secp = Secp256k1::new();
    let seal = if id == WALLET {
        let sig = secp.sign_ecdsa_recoverable(&Message::from_digest(digest), &secret(id));
        let (recid, bytes) = sig.serialize_compact();
        let mut seal = bytes.to_vec();
        seal.push(i32::from(recid) as u8);
        seal
    } else {
        let sig = secp.sign_schnorr_no_aux_rand(&digest, &secret(id).keypair(&secp));
        [x(id).as_slice(), &sig[..]].concat()
    };
    Response { request, seal }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Observation {
    Actual,
    ChangedProof,
    MissingChild,
    WrongKey,
    WrongProgram,
    WrongDigest,
    WrongCandidate,
    WrongExit,
}

impl Policy<'_> {
    fn observe(&self, tx: &TransactionView, script: &packed::Script, trace: ProofTrace, case: Observation) -> Result<ProofExecution> {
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
                    Box::new(move |loaded, args| {
                        let mut args = args.to_vec();
                        *count.borrow_mut() += 1;
                        if *count.borrow() == 2 {
                            let change = match case {
                                Observation::MissingChild => return,
                                Observation::ChangedProof => Some(1),
                                Observation::WrongDigest => Some(2),
                                Observation::WrongKey => Some(3),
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
                        let event = children.child(program, &args);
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

fn exercise(policy: &Policy<'_>, prep: &Preparation, tx: &TransactionView, input: &Cell, root: u8) -> TransactionView {
    let start = || ProofSession::new(policy, prep, tx, std::slice::from_ref(input)).unwrap();
    let mut session = start();
    let common = session.ready().unwrap().remove(0);
    let mut invalid = sign(common.clone(), root);
    invalid.seal[95] ^= 1;
    assert!(session.submit(invalid).is_err());
    session.submit(sign(common, root)).unwrap();
    let saved = session.checkpoint().unwrap();
    session = start().resume(&saved.bytes, &saved.commitment).unwrap();
    let members = members(root);
    for (index, &(id, _)) in members.iter().enumerate().skip(1) {
        let [request]: [Request; 1] = session.ready().unwrap().try_into().unwrap();
        assert_eq!(request.writer, index);
        let review = session
            .review_type(
                &policy.deployment,
                ProofStage::Approval { request: &request, rejection: NonZeroI8::new(113).unwrap() },
                |tx, proof| policy.calls(tx, proof),
                |tx, script, trace| policy.observe(tx, script, trace, Observation::Actual),
            )
            .unwrap();
        assert_eq!(review.calls.len(), index + 1);
        let mut stale = sign(request.clone(), id);
        stale.request.predecessors.clear();
        assert!(session.submit(stale).is_err());
        session.submit(sign(request, id)).unwrap();
    }
    let [wallet]: [Request; 1] = session.ready().unwrap().try_into().unwrap();
    assert_eq!(wallet.writer, members.len());
    assert_eq!(wallet.predecessors.len(), members.len());
    let before = session
        .review_type(
            &policy.deployment,
            ProofStage::Wallet(&wallet),
            |tx, proof| policy.calls(tx, proof),
            |tx, script, trace| policy.observe(tx, script, trace, Observation::Actual),
        )
        .unwrap();
    session.submit(sign(wallet, WALLET)).unwrap();
    let review = |case| {
        session.review_type(
            &policy.deployment,
            ProofStage::Signed,
            |tx, proof| policy.calls(tx, proof),
            |tx, script, trace| policy.observe(tx, script, trace, case),
        )
    };
    let after = review(Observation::Actual).unwrap();
    assert_eq!(before.calls, after.calls);
    assert_ne!(before.packed_hash, after.packed_hash);
    assert_eq!(after.calls.len(), members.len());
    if root == JOINT {
        for changed in [
            Observation::ChangedProof,
            Observation::MissingChild,
            Observation::WrongKey,
            Observation::WrongProgram,
            Observation::WrongDigest,
            Observation::WrongCandidate,
            Observation::WrongExit,
        ] {
            assert!(review(changed).is_err());
        }
    }
    session.finish().unwrap()
}

fn admit([elf, metadata, record, map]: [&[u8]; 4]) -> Arc<Program> {
    let (_, program) = Program::admit(elf, metadata, record, map, &CheckerBudgets::default()).unwrap();
    Arc::new(program)
}

#[test]
fn conditional_policy_has_one_checked_site_for_each_declared_message() {
    let dir = tempfile::tempdir().unwrap();
    let child = hex::decode(CHILD).unwrap().try_into().unwrap();
    package(dir.path(), "app", &policy_source(child), "");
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
        assert_eq!(domains, ["extra-v1", "joint-v1", "proof-v1", "single-v1"]);
    }
}

#[test]
#[ignore = "requires the pinned Co-Build framed CPC verifier ELF"]
fn verified_proof_selects_the_type_calls_and_the_wallet_covers_the_final_extra_witness() {
    let child = fs::read(std::env::var_os("CELLSCRIPT_CPC_VERIFIER_ELF").expect("provide the pinned CPC verifier")).unwrap();
    let verifier = hash(&child);
    assert_eq!(hex::encode(verifier), CHILD);
    let dir = tempfile::tempdir().unwrap();
    let bundle = wallet_bundles(dir.path(), &policy_source(verifier), Some(&child));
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
            context: &bundle.context,
            deployment: ProofDeployment { sites: &sites, program: &program, loaded: bundle.source.artifact(), script: &script },
            child: verifier,
            lock: input.output.lock(),
        };
        let short = exercise(&policy, &prep, tx, &input, SINGLE);
        let joint = exercise(&policy, &prep, tx, &input, JOINT);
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
        for (tx, expected) in [(&short, 114), (&joint, 113)] {
            let mut bytes = tx.witnesses().get(1).unwrap().raw_data().to_vec();
            *bytes.last_mut().unwrap() ^= 1;
            let edited =
                tx.as_advanced_builder().set_witnesses(vec![tx.witnesses().get(0).unwrap(), Bytes::from(bytes).pack()]).build();
            let group = cost_trace::measure(&bundle.context, &edited, &script, ScriptGroupType::Type, MAX_CYCLES);
            assert_eq!(group.status, "measured", "{:?}", group.unavailable_reason);
            assert_eq!(group.exit_code, Some(expected));
        }
        results.push([short.data().as_bytes(), joint.data().as_bytes()]);
    }
    assert_eq!(results[0], results[1]);
}
