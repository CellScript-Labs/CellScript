//! Review the transport of a status-only external call. The caller supplies
//! resolved program bytes and a process observation. Neither establishes
//! which transaction selected them or what the external verifier proves.
use crate::error::{CompileError, Result};
use crate::CompileMetadata;
use cellscript_artifact_checker::ProtocolFailureIdentity;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct StatusBinding<'a> {
    pub name: &'a str,
    pub scope: &'a str,
    pub operation: &'a str,
    pub adapter: &'a str,
    pub code_hash: &'a str,
    pub evidence_tier: &'a str,
    pub child_rejection: Option<&'a ProtocolFailureIdentity>,
}

/// The generated package uses the same bindings as the native reviewer.
/// Result pipes and proof-policy calls need additional typed evidence.
pub fn status_verifier_bindings(metadata: &CompileMetadata) -> Result<Vec<StatusBinding<'_>>> {
    crate::metadata_validation::validate_trusted_external_verifier_metadata(metadata)?;
    Ok(metadata
        .runtime
        .trusted_external_verifiers
        .iter()
        .filter(|record| record.proof_policy.is_none() && matches!(record.adapter.as_str(), "no-args-v1" | "hex4-v1" | "u8-args-v1"))
        .map(|record| StatusBinding {
            name: &record.name,
            scope: &record.scope,
            operation: &record.operation,
            adapter: &record.adapter,
            code_hash: &record.code_hash,
            evidence_tier: &record.evidence_tier,
            child_rejection: record.child_rejection.as_ref(),
        })
        .collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ProcessEvent {
    Replaced {},
    ExecFailed {},
    SpawnFailed {},
    WaitFailed {},
    Waited { child_exit: i8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum StatusOutcome<'a> {
    Replaced,
    Resumed,
    TransportFailure { operation: &'static str, parent_exit: i8 },
    ChildRejection { child_exit: i8, parent_exit: i8, protocol: Option<&'a ProtocolFailureIdentity> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusReview<'a> {
    pub binding: StatusBinding<'a>,
    /// The strings delivered to the program, without the C terminators.
    pub argv: Vec<Vec<u8>>,
    pub outcome: StatusOutcome<'a>,
}

/// One input slice per argument, before encoding. A successful WAIT is the
/// only event that carries a signed child status. Reject mismatched events
/// before interpreting any supplied status as a protocol failure.
pub fn review_status_verifier<'a>(
    metadata: &'a CompileMetadata,
    name: &str,
    program: &[u8],
    inputs: &[&[u8]],
    event: ProcessEvent,
) -> Result<StatusReview<'a>> {
    let binding = status_verifier_bindings(metadata)?
        .into_iter()
        .find(|binding| binding.name == name)
        .ok_or_else(|| CompileError::without_span("unknown status verifier binding"))?;
    if program.is_empty() || crate::hex_encode(&crate::ckb_blake2b256(program)) != binding.code_hash {
        return Err(CompileError::without_span("resolved status verifier program differs from its declared CellDep data hash"));
    }
    let argv = match binding.adapter {
        "no-args-v1" if inputs.is_empty() => Vec::new(),
        "u8-args-v1" if inputs.len() <= 4 && inputs.iter().all(|arg| arg.len() == 1) => {
            // A single zero byte is the terminator of an empty string.
            inputs.iter().map(|arg| if arg[0] == 0 { Vec::new() } else { arg.to_vec() }).collect()
        }
        "hex4-v1"
            if inputs.len() == 4
                && inputs.iter().all(|arg| arg.len() <= 256)
                && inputs.iter().map(|arg| arg.len()).sum::<usize>() <= 256 =>
        {
            inputs.iter().map(|arg| crate::hex_encode(arg).into_bytes()).collect()
        }
        _ => return Err(CompileError::without_span("invalid argument count or width for status verifier")),
    };
    let failed = crate::runtime_errors::CellScriptRuntimeError::SyscallFailed.code() as i8;
    let transport = |operation| StatusOutcome::TransportFailure { operation, parent_exit: failed };
    let outcome = match (binding.operation, event) {
        ("exec", ProcessEvent::Replaced {}) => StatusOutcome::Replaced,
        ("exec", ProcessEvent::ExecFailed {}) => transport("exec"),
        ("spawn-wait", ProcessEvent::SpawnFailed {}) => transport("spawn"),
        ("spawn-wait", ProcessEvent::WaitFailed {}) => transport("wait"),
        ("spawn-wait", ProcessEvent::Waited { child_exit: 0 }) => StatusOutcome::Resumed,
        ("spawn-wait", ProcessEvent::Waited { child_exit }) => StatusOutcome::ChildRejection {
            child_exit,
            parent_exit: binding.child_rejection.map_or(failed, |identity| identity.exit),
            protocol: binding.child_rejection,
        },
        _ => return Err(CompileError::without_span("process event differs from status verifier operation")),
    };
    Ok(StatusReview { binding, argv, outcome })
}
