// SPDX-License-Identifier: MIT
//! Local signing checkpoints. Keep the expected commitment in a trusted
//! store that tracks the latest revision independently of checkpoint bytes.
use super::{canonical_hash, hash_hex, Authority, Request, Response, Session, MAX_SEAL, MAX_WRITERS};
use anyhow::{ensure, Result};
use cellscript_artifact_checker::{canonical_bytes, domain_hash_bytes};
use ckb_types::prelude::*;
use serde::{Deserialize, Serialize};

pub const CHECKPOINT_PROFILE: &str = "cellscript-signing-checkpoint-v1";
const REQUEST_DOMAIN: &str = "cellscript-checkpoint-request-v1";
// Each compact row contains one hex seal, one request hash and a writer
// index. The envelope contains the profile, session and candidate hashes.
const MAX_BYTES: usize = 512 + MAX_WRITERS * (2 * MAX_SEAL as usize + 256);

#[derive(Debug, PartialEq, Eq)]
pub struct Checkpoint {
    pub bytes: Vec<u8>,
    pub commitment: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    pub(super) approvals: Vec<Approval>,
    pub(super) candidate: String,
    profile: String,
    pub(super) session: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Approval {
    request: String,
    seal: String,
    writer: usize,
}

impl Record {
    pub(super) fn admit(bytes: &[u8], expected: &str) -> Result<Self> {
        ensure!(bytes.len() <= MAX_BYTES, "signing checkpoint exceeds budget");
        ensure!(domain_hash_bytes(CHECKPOINT_PROFILE, bytes) == expected, "stale signing checkpoint");
        let record: Self = serde_json::from_slice(bytes)?;
        ensure!(record.profile == CHECKPOINT_PROFILE, "wrong signing checkpoint context");
        ensure!(record.approvals.len() <= MAX_WRITERS, "too many checkpoint approvals");
        ensure!(canonical_bytes(&record)? == bytes, "noncanonical signing checkpoint");
        Ok(record)
    }
}

impl Approval {
    pub(super) fn reconstruct<A: Authority>(self, session: &Session<'_, A>) -> Result<Response> {
        ensure!(self.seal.len() <= 2 * MAX_SEAL as usize, "checkpoint seal exceeds budget");
        let request = session.request(self.writer, &session.candidate)?;
        ensure!(canonical_hash(REQUEST_DOMAIN, &request)? == self.request, "changed checkpoint request");
        let seal = hex::decode(&self.seal)?;
        ensure!(hex::encode(&seal) == self.seal, "noncanonical checkpoint seal");
        Ok(Response { request, seal })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    Unsigned,
    PartiallyAuthorized,
    AwaitingFinalVerification,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WriterStage {
    Waiting,
    Ready,
    Accepted,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub session: String,
    pub candidate: String,
    pub stage: Stage,
    /// Indexed by writer position in the authorized plan.
    pub writers: Vec<WriterStage>,
}

impl<A: Authority> Session<'_, A> {
    /// Recheck the current authority and approvals. Only finish invokes
    /// final verification. A stale session returns an error.
    pub fn progress(&self) -> Result<Progress> {
        Ok(self.progress_for(self.ready()?))
    }

    pub(super) fn progress_for(&self, ready: Vec<Request>) -> Progress {
        let mut writers = vec![WriterStage::Waiting; self.writers.len()];
        for request in ready {
            writers[request.writer] = WriterStage::Ready;
        }
        for response in &self.accepted {
            writers[response.request.writer] = WriterStage::Accepted;
        }
        let stage = match self.accepted.len() {
            0 => Stage::Unsigned,
            n if n == writers.len() => Stage::AwaitingFinalVerification,
            _ => Stage::PartiallyAuthorized,
        };
        Progress { session: self.id.clone(), candidate: hash_hex(self.candidate.data().as_slice()), stage, writers }
    }

    /// Persist only verified seals and commitments in acceptance order.
    /// No caller-supplied transcript, dependency or progress flag is saved.
    pub fn checkpoint(&self) -> Result<Checkpoint> {
        let progress = self.progress()?;
        let mut approvals = Vec::with_capacity(self.accepted.len());
        for response in &self.accepted {
            approvals.push(Approval {
                writer: response.request.writer,
                request: canonical_hash(REQUEST_DOMAIN, &response.request)?,
                seal: hex::encode(&response.seal),
            });
        }
        let bytes = canonical_bytes(&Record {
            profile: CHECKPOINT_PROFILE.into(),
            session: progress.session,
            candidate: progress.candidate,
            approvals,
        })?;
        ensure!(bytes.len() <= MAX_BYTES, "signing checkpoint exceeds budget");
        Ok(Checkpoint { commitment: domain_hash_bytes(CHECKPOINT_PROFILE, &bytes), bytes })
    }

    /// The application authenticates the latest commitment separately.
    /// Rebuild every request on a fresh preparation and replay in order.
    pub fn resume(mut self, bytes: &[u8], expected: &str) -> Result<Self> {
        ensure!(self.accepted.is_empty(), "resume requires a fresh signing session");
        let record = Record::admit(bytes, expected)?;
        ensure!(record.session == self.id, "wrong signing checkpoint context");
        ensure!(record.approvals.len() <= self.writers.len(), "too many checkpoint approvals");
        self.authority.authorize(self.preparation, self.unsigned, &self.writers)?;
        for approval in record.approvals {
            self.submit(approval.reconstruct(&self)?)?;
        }
        ensure!(hash_hex(self.candidate.data().as_slice()) == record.candidate, "changed checkpoint candidate");
        Ok(self)
    }
}
