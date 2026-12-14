// SPDX-License-Identifier: MIT
//! Link each hex4 invocation to the observed prefix of the Type's signing
//! calls. CPC shares a digest. Proof-selected routes hash once per member.
use super::cpc::Member;
use anyhow::{ensure, Context, Result};
use cellscript_artifact_checker::transcript::execution::Capture;
use ckb_hash::blake2b_256;
use ckb_types::bytes::Bytes;
use std::{cell::RefCell, collections::BTreeSet, num::NonZeroI8, rc::Rc};

/// A verifier rejection and the Type's mapping are distinct outcomes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofRejection {
    pub verifier: NonZeroI8,
    pub policy: NonZeroI8,
}

pub(super) struct Child {
    hashes: usize,
    executable: [u8; 32],
    args: [String; 4],
    exit: i8,
}

impl Child {
    pub(super) fn selector(member: &Member) -> Result<u8> {
        ensure!(member.key[..20] != [0; 20] && member.key[20..] == [0; 12], "expected a padded hex4 key");
        Ok(u8::try_from(member.algorithm)?)
    }

    /// The proof excludes any outer frame. Refuse lossy conversion of
    /// policy identities to this verifier ABI before invoking the observer.
    pub(super) fn hex4(hashes: usize, member: &Member, proof: &[u8], digest: [u8; 32], exit: i8) -> Result<Self> {
        let algorithm = Self::selector(member)?;
        Ok(Self {
            hashes,
            executable: member.verifier,
            args: [hex::encode([algorithm]), hex::encode(proof), hex::encode(digest), hex::encode(&member.key[..20])],
            exit,
        })
    }
}

struct Trace {
    capture: Capture,
    sequence: Sequence,
}

#[derive(Default)]
struct Sequence {
    children: Vec<Child>,
    active: Option<u64>,
    seen: BTreeSet<u64>,
    next: usize,
    failed: bool,
}

enum Event<'a> {
    Load { vm: u64, loaded: &'a [u8], argv: &'a [Bytes] },
    Exit { vm: u64, status: i8 },
}

impl Sequence {
    fn event(&mut self, hashes: Result<usize>, event: Event<'_>) -> Result<()> {
        ensure!(!self.failed, "failed verifier observation");
        self.failed = true;
        let child = self.children.get(self.next).context("unplanned verifier event")?;
        ensure!(child.hashes == hashes?, "verifier event out of order");
        match event {
            Event::Load { vm, loaded, argv } => {
                ensure!(vm != 0 && self.active.is_none() && self.seen.insert(vm), "invalid or overlapping verifier process");
                ensure!(blake2b_256(loaded) == child.executable, "verifier deployment changed");
                ensure!(
                    argv.iter().map(|arg| arg.as_ref()).eq(child.args.iter().map(String::as_bytes)),
                    "verifier arguments differ from the signed request"
                );
                self.active = Some(vm);
            }
            Event::Exit { vm, status } => {
                ensure!(self.active == Some(vm), "missing or different verifier process");
                ensure!(child.exit == status, "wrong verifier exit");
                self.active = None;
                self.next += 1;
            }
        }
        self.failed = false;
        Ok(())
    }

    fn complete(&self) -> Result<()> {
        ensure!(
            !self.failed && self.active.is_none() && self.next == self.children.len() && self.next > 0,
            "incomplete signing observation of verifier processes"
        );
        Ok(())
    }
}

/// Feed every pre-instruction state of the root Type and every successful
/// child program load and normal exit. Drop all observer clones before
/// returning. An invalid event permanently invalidates the observation.
#[derive(Clone)]
pub struct VerifierTrace(Rc<RefCell<Trace>>);

impl VerifierTrace {
    pub(super) fn new(capture: Capture, children: Vec<Child>) -> Self {
        let sequence = Sequence { children, ..Default::default() };
        Self(Rc::new(RefCell::new(Trace { capture, sequence })))
    }

    pub fn step(&self, pc: u64, registers: &[u64], read: impl FnMut(u64, &mut [u8]) -> bool) -> Result<()> {
        self.0.borrow_mut().capture.step(pc, registers, read)?;
        Ok(())
    }

    fn event(&self, event: Event<'_>) -> Result<()> {
        let mut trace = self.0.borrow_mut();
        let hashes = trace.capture.completed_at_boundary().map_err(Into::into);
        trace.sequence.event(hashes, event)
    }

    /// Use the bytes and argv supplied to the child VM loader, before
    /// parsing or re-encoding any argument.
    pub fn child(&self, vm: u64, loaded: &[u8], argv: &[Bytes]) -> Result<()> {
        self.event(Event::Load { vm, loaded, argv })
    }

    /// Report a normal exit of the same verifier process. Suspension
    /// and transport failure cannot supply an exit.
    pub fn child_exit(&self, vm: u64, status: i8) -> Result<()> {
        self.event(Event::Exit { vm, status })
    }

    pub(super) fn finish(self) -> Result<Capture> {
        let trace = Rc::into_inner(self.0).context("observer retained the execution trace")?.into_inner();
        trace.sequence.complete()?;
        Ok(trace.capture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing::cpc::SealEncoding;

    fn plan(second_hash: usize) -> Sequence {
        let member = |key: u8| {
            let mut id = [0; 32];
            id[..20].fill(key);
            Member { algorithm: 7, key: id, verifier: blake2b_256(b"guest"), encoding: SealEncoding::Fixed { bytes: 1 } }
        };
        Sequence {
            children: vec![
                Child::hex4(1, &member(1), &[0xab], [3; 32], 0).unwrap(),
                Child::hex4(second_hash, &member(2), &[0], [3; 32], 1).unwrap(),
            ],
            ..Default::default()
        }
    }

    fn load(seq: &mut Sequence, hashes: usize, vm: u64, second: bool) -> Result<()> {
        let (proof, key) = if second { ("00", "02") } else { ("ab", "01") };
        let argv = ["07".into(), proof.into(), "03".repeat(32), key.repeat(20)].map(Bytes::from);
        seq.event(Ok(hashes), Event::Load { vm, loaded: b"guest", argv: &argv })
    }

    fn approved() -> Sequence {
        let mut s = plan(1);
        load(&mut s, 1, 6, false).unwrap();
        s.event(Ok(1), Event::Exit { vm: 6, status: 0 }).unwrap();
        s
    }

    #[test]
    fn a_shared_hash_allows_multiple_serial_verifiers_but_a_new_message_requires_another_hash() {
        for hashes in [1, 2] {
            let mut s = plan(hashes);
            load(&mut s, 1, 6, false).unwrap();
            s.event(Ok(1), Event::Exit { vm: 6, status: 0 }).unwrap();
            assert!(s.complete().is_err());
            load(&mut s, hashes, 9, true).unwrap();
            assert!(s.complete().is_err());
            s.event(Ok(hashes), Event::Exit { vm: 9, status: 1 }).unwrap();
            s.complete().unwrap();
            assert!(s.event(Ok(hashes), Event::Exit { vm: 9, status: 1 }).is_err());
            assert!(s.complete().is_err());

            let mut wrong = plan(hashes);
            load(&mut wrong, 1, 6, false).unwrap();
            wrong.event(Ok(1), Event::Exit { vm: 6, status: 0 }).unwrap();
            assert!(load(&mut wrong, 3 - hashes, 9, true).is_err());
        }
    }

    #[test]
    fn an_invalid_event_cannot_be_replaced_by_a_later_valid_event() {
        for (hashes, vm, second) in [(1, 0, true), (1, 6, true), (0, 9, true), (1, 9, false)] {
            let mut s = approved();
            assert!(load(&mut s, hashes, vm, second).is_err());
            assert!(load(&mut s, 1, 9, true).is_err());
        }
        for (hashes, vm, status) in [(1, 6, 1), (2, 9, 1), (1, 9, 0), (1, 9, 48), (1, 9, -1)] {
            let mut s = approved();
            load(&mut s, 1, 9, true).unwrap();
            assert!(s.event(Ok(hashes), Event::Exit { vm, status }).is_err());
            assert!(s.event(Ok(1), Event::Exit { vm: 9, status: 1 }).is_err());
            assert!(s.complete().is_err());
        }
        let mut s = plan(1);
        load(&mut s, 1, 6, false).unwrap();
        assert!(load(&mut s, 1, 9, true).is_err());
    }
}
