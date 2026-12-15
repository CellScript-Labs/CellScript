//! Validation for the current release's product-capability ledger.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

pub const MANIFEST: &str = "tests/fixtures/capability_ledger.json";
const SCHEMA: &str = "cellscript-capability-ledger-v1";
// The review line precedes the package version bump. Never import the previous
// package's acceptance or infer eligibility from a branch name.
const RELEASE_LINE: &str = "0.40";
const DOCUMENTATION: &str = "docs/CELLSCRIPT_0_40_CAPABILITY_LEDGER.md";
const REVIEW_ADDITIONS: &[(u64, &str)] = &[
    (109, "recipe-role-compatibility"),
    (121, "fixed-sum-result-abi"),
    (123, "exported-typed-views"),
    (128, "source-selector-provenance"),
    (133, "recipe-producer-results"),
    (139, "ordinary-artifact-composition"),
    (143, "failure-abi"),
    (144, "witness-composition"),
    (145, "signing-transcript-and-cpc"),
    (147, "resource-lifecycle-and-effects"),
    (148, "v17-authoring"),
    (149, "bounded-byte-and-wire-access"),
    (150, "typed-decoding-failures"),
    (151, "fixed-byte-construction"),
    (152, "signing-hash-inputs"),
    (153, "external-verifier-adapters"),
    (154, "integer-match-patterns"),
    (155, "checked-layout-arithmetic"),
];
const REQUIRED_RELEASE_GATES: [&str; 4] = ["independent_review", "release", "repository_gates", "selected_network_evidence"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityLedger {
    schema: String,
    release_line: String,
    status: String,
    claim: String,
    documentation: String,
    base_commit: String,
    entries: Vec<CapabilityEntry>,
    release_requirements: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilityEntry {
    issue: u64,
    issue_url: String,
    title: String,
    capability_id: String,
    category: String,
    priority: String,
    admission_state: String,
    on_chain_status: String,
    builder_status: String,
    evidence_status: String,
    interface_status: String,
    owner: String,
    reviewer: String,
    dependencies: Vec<u64>,
    release_scope: String,
    release_eligibility: String,
    issue_disposition: String,
    design_records: Vec<String>,
    evidence: Vec<String>,
    non_goals: Vec<String>,
    remaining_work: Vec<String>,
}

impl CapabilityLedger {
    pub(super) fn review_files(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.documentation.as_str())
            .chain(self.entries.iter().flat_map(|entry| entry.design_records.iter().chain(&entry.evidence)).map(String::as_str))
    }
}

pub fn load(root: &Path) -> Result<CapabilityLedger> {
    let bytes = fs::read(root.join(MANIFEST)).with_context(|| format!("failed to read {MANIFEST}"))?;
    serde_json::from_slice(&bytes).with_context(|| format!("invalid {MANIFEST}"))
}

fn validate_nonempty(values: &[String], label: &str) -> Result<()> {
    if values.is_empty() || values.iter().any(|value| value.trim().is_empty()) {
        bail!("{label} must contain nonempty entries");
    }
    if values.iter().collect::<BTreeSet<_>>().len() != values.len() {
        bail!("{label} contains duplicates");
    }
    Ok(())
}

fn validate_local_path(root: &Path, relative: &str) -> Result<()> {
    let path = Path::new(relative);
    if path.is_absolute() || relative.contains('\\') || path.components().any(|component| !matches!(component, Component::Normal(_))) {
        bail!("capability-ledger path is not normalized and repository-relative: {relative}");
    }
    let metadata = fs::symlink_metadata(root.join(path)).with_context(|| format!("capability-ledger link is broken: {relative}"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        bail!("capability-ledger path must be a regular non-symlink file: {relative}");
    }
    Ok(())
}

pub fn validate(root: &Path, ledger: &CapabilityLedger, release: bool) -> Result<()> {
    if ledger.schema != SCHEMA {
        bail!("capability ledger schema must be {SCHEMA}");
    }
    if ledger.release_line != RELEASE_LINE || !matches!(ledger.status.as_str(), "candidate" | "accepted") {
        bail!("capability ledger must identify the {RELEASE_LINE} line and candidate or accepted status");
    }
    if ledger.claim.trim().is_empty() || ledger.documentation != DOCUMENTATION {
        bail!("capability ledger claim and canonical documentation must be explicit");
    }
    validate_local_path(root, &ledger.documentation)?;
    if ledger.base_commit.len() != 40 || !ledger.base_commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("capability ledger base_commit must be a 40-character hexadecimal Git identity");
    }

    let expected_issues = (7u64..=27).chain(REVIEW_ADDITIONS.iter().map(|&(issue, _)| issue)).collect::<BTreeSet<_>>();
    let actual_issues = ledger.entries.iter().map(|entry| entry.issue).collect::<BTreeSet<_>>();
    if actual_issues != expected_issues || ledger.entries.len() != expected_issues.len() {
        bail!("capability ledger must contain every {RELEASE_LINE} review issue exactly once");
    }
    let capability_ids = ledger.entries.iter().map(|entry| entry.capability_id.as_str()).collect::<BTreeSet<_>>();
    if capability_ids.len() != ledger.entries.len() {
        bail!("capability ledger capability IDs must be unique");
    }

    let mut incomplete = Vec::new();
    for entry in &ledger.entries {
        let context = format!("capability ledger issue #{}", entry.issue);
        let expected_url = format!("https://github.com/CellScript-Labs/CellScript/issues/{}", entry.issue);
        if entry.issue_url != expected_url {
            bail!("{context} has a broken or noncanonical issue link");
        }
        if entry.title.trim().is_empty()
            || entry.capability_id.trim().is_empty()
            || entry.owner.trim().is_empty()
            || entry.reviewer.trim().is_empty()
        {
            bail!("{context} must name its title, capability ID, owner, and reviewer state");
        }
        if !matches!(
            entry.category.as_str(),
            "language" | "consensus-runtime" | "artifact" | "builder" | "tooling" | "assurance" | "ecosystem" | "product"
        ) {
            bail!("{context} has an invalid category");
        }
        if !matches!(entry.priority.as_str(), "P0" | "P1" | "P2" | "research") {
            bail!("{context} has an invalid priority");
        }
        if !matches!(entry.admission_state.as_str(), "absent" | "research" | "reserved" | "shape-gated" | "bounded" | "complete") {
            bail!("{context} has an invalid admission state");
        }
        if !matches!(entry.on_chain_status.as_str(), "none" | "metadata-only" | "fail-closed" | "executable") {
            bail!("{context} has an invalid on-chain status");
        }
        if !matches!(entry.builder_status.as_str(), "none" | "scaffold" | "checked" | "complete-transaction-path") {
            bail!("{context} has an invalid builder status");
        }
        if !matches!(entry.evidence_status.as_str(), "none" | "simulator" | "ckb-vm" | "stateful" | "chain") {
            bail!("{context} has an invalid evidence status");
        }
        if !matches!(entry.interface_status.as_str(), "absent" | "private" | "package" | "public-versioned") {
            bail!("{context} has an invalid interface status");
        }
        if !matches!(entry.release_scope.as_str(), "required" | "non-blocking" | "deferred")
            || !matches!(entry.release_eligibility.as_str(), "experimental" | "candidate" | "stable")
            || !matches!(entry.issue_disposition.as_str(), "keep-open" | "close-after-merge" | "split-and-close" | "deferred")
        {
            bail!("{context} has an invalid release classification");
        }
        let scope = if entry.issue == 22 { "deferred" } else { "required" };
        if entry.release_scope != scope {
            bail!("{context} must remain {scope} for {RELEASE_LINE}");
        }
        if let Some((_, id)) = REVIEW_ADDITIONS.iter().find(|(issue, _)| *issue == entry.issue)
            && entry.capability_id != *id
        {
            bail!("{context} must review {id}");
        }
        if scope == "required" {
            validate_nonempty(&entry.evidence, &format!("{context} evidence"))?;
        }
        // One issue covers both signing infrastructure and a concrete deployed
        // policy. Generic wallet tests alone cannot stand in for the CPC replay.
        if entry.issue == 145 {
            for required in [
                "tests/support/proof_routes/node.rs",
                "crates/cellscript-ckb-adapter/src/protocol_bundle/signing/cpc/execution/tests.rs",
                "crates/cellscript-ckb-adapter/src/protocol_bundle/tests/recovery/signing_sessions/checkpoint.rs",
            ] {
                if !entry.evidence.iter().any(|path| path == required) {
                    bail!("{context} must include {required}");
                }
            }
        }
        validate_nonempty(&entry.design_records, &format!("{context} design records"))?;
        validate_nonempty(&entry.non_goals, &format!("{context} non-goals"))?;
        for relative in entry.design_records.iter().chain(&entry.evidence) {
            validate_local_path(root, relative)?;
        }
        if matches!(entry.admission_state.as_str(), "absent" | "research")
            && (entry.on_chain_status == "executable"
                || matches!(entry.builder_status.as_str(), "checked" | "complete-transaction-path")
                || entry.release_eligibility == "stable")
        {
            bail!("{context} advertises an absent or research capability as implemented");
        }
        if matches!(entry.issue_disposition.as_str(), "keep-open" | "split-and-close") && entry.remaining_work.is_empty() {
            bail!("{context} must state the work that remains before closure or follow-up split");
        }
        if entry.dependencies.iter().any(|dependency| !expected_issues.contains(dependency) || *dependency == entry.issue) {
            bail!("{context} references an invalid dependency issue");
        }
        if release && entry.release_scope == "required" {
            let review_waived = ledger.release_requirements.get("independent_review").map(String::as_str) == Some("waived");
            if entry.release_eligibility != "stable"
                || entry.issue_disposition == "keep-open"
                || (entry.reviewer.trim().eq_ignore_ascii_case("unassigned") && !review_waived)
            {
                incomplete.push(format!("#{}", entry.issue));
            }
        }
    }

    let release_gates = ledger.release_requirements.keys().map(String::as_str).collect::<BTreeSet<_>>();
    if release_gates != REQUIRED_RELEASE_GATES.into_iter().collect() {
        bail!("capability ledger must classify every release requirement");
    }
    for (gate, status) in &ledger.release_requirements {
        if !matches!(status.as_str(), "passed" | "pending" | "not-authorized" | "waived")
            || (status == "waived" && gate != "independent_review")
        {
            bail!("capability ledger release requirement {gate} has an invalid status");
        }
        if release && status != "passed" && !(gate == "independent_review" && status == "waived") {
            incomplete.push(format!("{gate} is {status}"));
        }
    }
    if release && ledger.status != "accepted" {
        incomplete.push("ledger status must be accepted".to_string());
    }
    if !incomplete.is_empty() {
        bail!("release capability ledger is incomplete for {RELEASE_LINE}: {}", incomplete.join(", "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ledger() -> CapabilityLedger {
        serde_json::from_str(include_str!("../../../tests/fixtures/capability_ledger.json")).expect("checked-in capability ledger")
    }

    #[test]
    fn ledger_rejects_invalid_states_broken_issue_links_and_false_research_claims() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");

        let mut invalid_state = ledger();
        invalid_state.entries[0].admission_state = "done-ish".to_string();
        assert!(validate(&root, &invalid_state, false).unwrap_err().to_string().contains("invalid admission state"));

        let mut broken_link = ledger();
        broken_link.entries[0].issue_url = "https://example.invalid/7".to_string();
        assert!(validate(&root, &broken_link, false).unwrap_err().to_string().contains("noncanonical issue link"));

        let mut false_claim = ledger();
        let research = false_claim.entries.iter_mut().find(|entry| entry.issue == 22).expect("research entry");
        research.on_chain_status = "executable".to_string();
        assert!(validate(&root, &false_claim, false).unwrap_err().to_string().contains("advertises"));

        let mut invalid_waiver = ledger();
        invalid_waiver.release_requirements.insert("release".to_string(), "waived".to_string());
        assert!(validate(&root, &invalid_waiver, false).unwrap_err().to_string().contains("invalid status"));
    }

    #[test]
    fn candidate_ledger_is_valid_for_development_and_rejected_for_release() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut ledger = ledger();
        ledger.status = "candidate".to_string();
        ledger.entries[0].release_eligibility = "candidate".to_string();
        validate(&root, &ledger, false).expect("candidate ledger");
        let last = ledger.entries.iter_mut().find(|e| e.issue == 155).unwrap();
        last.release_eligibility = "candidate".into();
        ledger.release_requirements.insert("selected_network_evidence".into(), "pending".into());
        let error = validate(&root, &ledger, true).unwrap_err().to_string();
        for expected in ["incomplete", "#7", "#155", "selected_network_evidence is pending", "status must be accepted"] {
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn release_ledger_requires_acceptance_complete_scope_and_review_or_explicit_waiver() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut accepted = ledger();
        accepted.status = "accepted".to_string();
        for status in accepted.release_requirements.values_mut() {
            *status = "passed".to_string();
        }
        accepted.release_requirements.insert("independent_review".to_string(), "waived".to_string());
        for entry in &mut accepted.entries {
            if entry.release_scope == "required" {
                entry.release_eligibility = "stable".to_string();
                entry.issue_disposition = "close-after-merge".to_string();
            }
        }
        validate(&root, &accepted, true).expect("accepted bounded scope with recorded review waiver");

        accepted.entries[0].issue_disposition = "keep-open".to_string();
        accepted.entries[0].remaining_work = vec!["Unfinished release requirement".to_string()];
        assert!(validate(&root, &accepted, true).unwrap_err().to_string().contains("incomplete"));
        accepted.entries[0].issue_disposition = "close-after-merge".to_string();
        accepted.release_requirements.insert("independent_review".to_string(), "passed".to_string());
        assert!(validate(&root, &accepted, true).unwrap_err().to_string().contains("incomplete"));
    }

    #[test]
    fn review_scope_cannot_drop_relabel_or_downgrade_required_capabilities() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for issue in [7, 109, 121, 133, 143, 144, 145, 147, 155] {
            let mut missing = ledger();
            missing.entries.retain(|entry| entry.issue != issue);
            assert!(validate(&root, &missing, false).unwrap_err().to_string().contains("exactly once"));
            let mut downgraded = ledger();
            downgraded.entries.iter_mut().find(|e| e.issue == issue).unwrap().release_scope = "non-blocking".into();
            assert!(validate(&root, &downgraded, false).unwrap_err().to_string().contains("must remain required"));
        }
        let mut renamed = ledger();
        renamed.entries.iter_mut().find(|e| e.issue == 121).unwrap().capability_id = "unrelated".into();
        assert!(validate(&root, &renamed, false).unwrap_err().to_string().contains("fixed-sum-result-abi"));
    }

    #[test]
    fn signing_review_requires_cpc_execution_and_wallet_recovery() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for suffix in ["cpc/execution/tests.rs", "proof_routes/node.rs", "signing_sessions/checkpoint.rs"] {
            let mut omitted = ledger();
            omitted.entries.iter_mut().find(|e| e.issue == 145).unwrap().evidence.retain(|path| !path.ends_with(suffix));
            assert!(validate(&root, &omitted, false).unwrap_err().to_string().contains(suffix));
        }
    }

    #[test]
    fn previous_release_acceptance_cannot_authorize_the_current_candidate() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut previous = ledger();
        previous.release_line = "0.33".to_string();
        previous.status = "accepted".to_string();
        for status in previous.release_requirements.values_mut() {
            *status = "passed".to_string();
        }
        previous.release_requirements.insert("independent_review".to_string(), "waived".to_string());
        assert!(validate(&root, &previous, true).unwrap_err().to_string().contains(&format!("must identify the {RELEASE_LINE} line")));
    }
}
