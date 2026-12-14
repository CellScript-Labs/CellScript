// SPDX-License-Identifier: MIT
//! Inputs observed by the explicit iCKB exporter. The checkout identifies the
//! measurement context. The executable digest identifies the actual runner.
use super::*;
use std::{fs, path::Path, process::Command};

fn clean_revision(root: &Path) -> Option<String> {
    // A source archive may be inside an unrelated repository. Accept both a
    // checkout's .git directory and the gitfile of a linked worktree.
    if !root.join(".git").exists() {
        return None;
    }
    let git = |args: &[&str]| {
        let output = Command::new("git").current_dir(root).args(args).output().ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    };
    let top = git(&["rev-parse", "--show-toplevel"])?;
    if Path::new(top.trim_end()).canonicalize().ok()? != root.canonicalize().ok()? {
        return None;
    }
    let head = git(&["rev-parse", "--verify", "HEAD^{commit}"])?;
    let status = git(&["status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none"])?;
    status.is_empty().then(|| head.trim_end().to_owned())
}

pub(super) fn digest(path: &Path) -> String {
    let mut hash = Sha256::new();
    let mut file = fs::File::open(path).unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    std::io::copy(&mut file, &mut hash).unwrap();
    format!("0x{}", hex::encode(hash.finalize()))
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(super) struct Inputs {
    pub(super) cellscript_source_commit: Option<String>,
    benchmark_commit: Option<String>,
    baseline_matrix_sha256: String,
    claim_manifest_sha256: String,
    cargo_lock_sha256: String,
}

impl Inputs {
    pub(super) fn capture(root: &Path) -> Self {
        let benchmark = root.join("tests/benchmarks");
        Self {
            cellscript_source_commit: clean_revision(root),
            benchmark_commit: clean_revision(&benchmark),
            baseline_matrix_sha256: digest(&benchmark.join("ickb_diff/matrix.json")),
            claim_manifest_sha256: digest(&benchmark.join("ickb_diff/claim_manifest.json")),
            cargo_lock_sha256: digest(&root.join("Cargo.lock")),
        }
    }

    pub(super) fn receipt(&self, candidate: &Path) -> Value {
        json!({
            "schema":"cellscript-ickb-candidate-provenance-v1",
            "inputs":self,
            "runner_sha256":digest(&std::env::current_exe().unwrap()),
            "candidate_matrix_sha256":digest(candidate),
        })
    }
}

#[test]
fn revision_requires_a_clean_checkout_at_the_exact_root() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let git = |args: &[&str]| {
        let result = Command::new("git").current_dir(root).args(args).output().unwrap();
        assert!(result.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&result.stderr));
        String::from_utf8(result.stdout).unwrap()
    };
    git(&["init", "--quiet"]);
    assert_eq!(clean_revision(root), None);
    let archive = root.join("archive");
    fs::create_dir(&archive).unwrap();
    let source = archive.join("source");
    fs::write(&source, "fixture").unwrap();
    git(&["add", "archive/source"]);
    git(&["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "commit", "--no-gpg-sign", "-m", "fixture"]);
    let head = git(&["rev-parse", "HEAD"]);
    assert_eq!(clean_revision(root).as_deref(), Some(head.trim()));
    assert_eq!(clean_revision(&archive), None);
    fs::write(root.join("untracked"), "new").unwrap();
    assert_eq!(clean_revision(root), None);
    fs::remove_file(root.join("untracked")).unwrap();
    fs::write(&source, "changed").unwrap();
    assert_eq!(clean_revision(root), None);
    git(&["add", "archive/source"]);
    assert_eq!(clean_revision(root), None);
}
