//! The tracked pin of the independent NovaSeal checkout used by release evidence.
//!
//! `scripts/novaseal_pin.json` is the only place that names the NovaSeal
//! revision. `./scripts/checkout_novaseal.sh` reads it to prepare a checkout,
//! and every tool that hashes NovaSeal sources calls [`verify`] first, so a
//! checkout at another revision, fetched from another repository, or holding
//! local changes is refused instead of being recorded as pinned evidence.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use serde_json::Value;

pub(crate) const PIN_PATH: &str = "scripts/novaseal_pin.json";
pub(crate) const RELEASE_CHECKOUT: &str = "proposals/novaseal";
const SCHEMA: &str = "cellscript-novaseal-pin-v1";
const REPOSITORY_PREFIX: &str = "https://github.com/CellScript-Labs/";

/// Evidence outputs that the external-evidence tools write into the checkout.
/// NovaSeal tracks only their `.template.json` counterparts, so these are the
/// only untracked paths a usable release checkout may hold.
const GENERATED_EVIDENCE_OUTPUTS: &[&str] = &[
    "v0-mvp-skeleton/proofs/public_btc_spv_evidence.json",
    "v0-mvp-skeleton/proofs/public_shared_cell_dep_attestation.json",
    "v0-mvp-skeleton/proofs/bip340_external_tcb_review_attestation.json",
    "rwa-receipt-profile-v0/proofs/legal_registry_review_evidence.json",
];

pub(crate) fn load(root: &Path) -> Result<Value> {
    let path = root.join(PIN_PATH);
    let pin: Value = serde_json::from_slice(&fs::read(&path).with_context(|| format!("failed to read {}", path.display()))?)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    if pin["schema"].as_str() != Some(SCHEMA) {
        bail!("NovaSeal pin {} must state schema {SCHEMA}", path.display());
    }
    let revision = pin["revision"].as_str().context("NovaSeal pin is missing its revision")?;
    if !is_full_object_id(revision) {
        bail!("NovaSeal pin revision must be a full 40-hex object id, found {revision}");
    }
    let repository = pin["repository"].as_str().context("NovaSeal pin is missing its repository")?;
    if !repository.starts_with(REPOSITORY_PREFIX) || !repository.ends_with(".git") {
        bail!("NovaSeal pin repository must be an HTTPS CellScript-Labs repository, found {repository}");
    }
    Ok(pin)
}

/// Confirms that `checkout` is exactly the pinned NovaSeal revision: its
/// `HEAD` and `origin` match the pin and no path differs from the pinned tree
/// apart from ignored build outputs and the generated evidence outputs.
pub(crate) fn verify(root: &Path, checkout: &Path) -> Result<()> {
    let pin = load(root)?;
    let revision = pin["revision"].as_str().unwrap_or_default();
    let repository = pin["repository"].as_str().unwrap_or_default();
    if !checkout.join(".git").exists() {
        bail!(
            "{} is not a NovaSeal checkout; run ./scripts/checkout_novaseal.sh <directory> to create the pinned one",
            checkout.display()
        );
    }
    let head = git(checkout, &["rev-parse", "HEAD"])?;
    if head != revision {
        bail!(
            "NovaSeal checkout {} is at {head} but {PIN_PATH} pins {revision}; evidence must come from the pinned revision: \
             run ./scripts/checkout_novaseal.sh <directory> to obtain it",
            checkout.display()
        );
    }
    let origin = git(checkout, &["remote", "get-url", "origin"])?;
    if origin != repository {
        bail!(
            "NovaSeal checkout {} fetches from {origin} but {PIN_PATH} pins {repository}; \
             the pinned revision must be read from the pinned repository",
            checkout.display()
        );
    }
    let status = git(checkout, &["status", "--porcelain", "--untracked-files=all", "-z"])?;
    let unexpected = status
        .split('\0')
        .filter(|entry| !entry.is_empty())
        .filter(|entry| !(entry.starts_with("?? ") && generated_output(&entry[3..])))
        .collect::<Vec<_>>();
    if !unexpected.is_empty() {
        bail!(
            "NovaSeal checkout {} differs from the pinned revision; release evidence needs the clean pinned checkout: \
             run git -C {} status and restore or remove:\n{}",
            checkout.display(),
            checkout.display(),
            unexpected.join("\n")
        );
    }
    Ok(())
}

/// Resolves the checkout that the integration evidence reads and confirms
/// that it is the clean pinned revision.
pub(crate) fn verified_checkout(cellscript_root: &Path) -> Result<PathBuf> {
    let checkout = crate::novaseal_checkout::root(cellscript_root);
    verify(cellscript_root, &checkout)?;
    Ok(checkout)
}

/// The release-layout checkout under `root`, confirmed against the pin.
pub(crate) fn release_checkout(root: &Path) -> Result<PathBuf> {
    let checkout = root.join(RELEASE_CHECKOUT);
    verify(root, &checkout)?;
    Ok(checkout)
}

fn generated_output(path: &str) -> bool {
    GENERATED_EVIDENCE_OUTPUTS.contains(&path.replace('\\', "/").as_str())
}

fn is_full_object_id(revision: &str) -> bool {
    revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn git(checkout: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git").args(args).current_dir(checkout).output()?;
    if !output.status.success() {
        bail!("git {} failed in {}: {}", args.join(" "), checkout.display(), String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const REPOSITORY: &str = "https://github.com/CellScript-Labs/NovaSeal.git";

    struct Fixture {
        root: PathBuf,
        checkout: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let root = std::env::temp_dir().join(format!("cellscript-novaseal-pin-{}-{nonce}", std::process::id()));
            let checkout = root.join(RELEASE_CHECKOUT);
            fs::create_dir_all(checkout.join("v0-mvp-skeleton/proofs")).unwrap();
            fs::write(checkout.join(".gitignore"), "target/\n").unwrap();
            fs::write(checkout.join("v0-mvp-skeleton/proofs/template.json"), "{}\n").unwrap();
            let fixture = Self { root, checkout };
            fixture.git(&["init", "-q"]);
            fixture.git(&["add", "."]);
            fixture.git(&[
                "-c",
                "commit.gpgsign=false",
                "-c",
                "user.name=Pin Test",
                "-c",
                "user.email=pin@example.invalid",
                "commit",
                "-qm",
                "baseline",
            ]);
            fixture.git(&["remote", "add", "origin", REPOSITORY]);
            let revision = fixture.git(&["rev-parse", "HEAD"]);
            fs::create_dir_all(fixture.root.join("scripts")).unwrap();
            fixture.write_pin(&revision);
            fixture
        }

        fn git(&self, args: &[&str]) -> String {
            let output = Command::new("git").current_dir(&self.checkout).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }

        fn write_pin(&self, revision: &str) {
            self.write_pin_fields(REPOSITORY, revision);
        }

        fn write_pin_fields(&self, repository: &str, revision: &str) {
            fs::write(
                self.root.join(PIN_PATH),
                format!("{{\n  \"schema\": \"{SCHEMA}\",\n  \"repository\": \"{repository}\",\n  \"revision\": \"{revision}\"\n}}\n"),
            )
            .unwrap();
        }

        fn write(&self, relative: &str, contents: &str) {
            let path = self.checkout.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }

        fn rejection(&self) -> String {
            verify(&self.root, &self.checkout).expect_err("the checkout must be refused").to_string()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if self.root.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("cellscript-novaseal-pin-"))
            {
                let _ = fs::remove_dir_all(&self.root);
            }
        }
    }

    #[test]
    fn a_clean_checkout_at_the_pinned_revision_is_accepted() {
        let fixture = Fixture::new();
        assert_eq!(release_checkout(&fixture.root).unwrap(), fixture.root.join(RELEASE_CHECKOUT));
    }

    #[test]
    fn build_outputs_and_generated_evidence_do_not_make_the_checkout_dirty() {
        let fixture = Fixture::new();
        fixture.write("v0-mvp-skeleton/target/release/verifier.elf", "elf");
        fixture.write("v0-mvp-skeleton/proofs/public_btc_spv_evidence.json", "{}");
        fixture.write("rwa-receipt-profile-v0/proofs/legal_registry_review_evidence.json", "{}");
        verify(&fixture.root, &fixture.checkout).unwrap();
    }

    #[test]
    fn a_checkout_at_another_revision_is_refused() {
        let fixture = Fixture::new();
        fixture.write("v0-mvp-skeleton/src/changed.cell", "action main() {}\n");
        fixture.git(&["add", "."]);
        fixture.git(&["-c", "user.name=Pin Test", "-c", "user.email=pin@example.invalid", "commit", "-qm", "later"]);
        assert!(fixture.rejection().contains("but scripts/novaseal_pin.json pins"), "another revision must name the pin");
    }

    #[test]
    fn a_changed_tracked_file_is_refused() {
        let fixture = Fixture::new();
        fixture.write("v0-mvp-skeleton/proofs/template.json", "{\"changed\": true}\n");
        let rejection = fixture.rejection();
        assert!(rejection.contains("v0-mvp-skeleton/proofs/template.json"), "a changed tracked file must be listed: {rejection}");
    }

    #[test]
    fn an_untracked_source_file_is_refused() {
        let fixture = Fixture::new();
        fixture.write("v0-mvp-skeleton/verifier/novaseal_btc_verifier_core/src/extra.rs", "pub fn extra() {}\n");
        let rejection = fixture.rejection();
        assert!(rejection.contains("src/extra.rs"), "an untracked source file must be refused: {rejection}");
    }

    #[test]
    fn a_checkout_of_another_repository_is_refused() {
        let fixture = Fixture::new();
        fixture.git(&["remote", "set-url", "origin", "https://example.invalid/NovaSeal.git"]);
        assert!(fixture.rejection().contains("fetches from https://example.invalid/NovaSeal.git"), "another origin must be named");
    }

    #[test]
    fn a_missing_checkout_is_refused() {
        let fixture = Fixture::new();
        let rejection = verify(&fixture.root, &fixture.root.join("absent")).expect_err("an absent checkout must be refused");
        assert!(rejection.to_string().contains("is not a NovaSeal checkout"), "{rejection}");
    }

    #[test]
    fn a_pin_that_does_not_name_a_full_revision_is_refused() {
        let fixture = Fixture::new();
        fixture.write_pin("acbc79a");
        let rejection = release_checkout(&fixture.root).expect_err("a short revision must be refused");
        assert!(rejection.to_string().contains("must be a full 40-hex object id"), "{rejection}");

        fixture.write_pin_fields("https://example.invalid/NovaSeal.git", "acbc79ab767f62ce238b90d03425d1bc2438d48b");
        let rejection = release_checkout(&fixture.root).expect_err("another repository must be refused");
        assert!(rejection.to_string().contains("must be an HTTPS CellScript-Labs repository"), "{rejection}");

        fs::write(fixture.root.join(PIN_PATH), "{\"schema\": \"other\"}\n").unwrap();
        let rejection = release_checkout(&fixture.root).expect_err("another schema must be refused");
        assert!(rejection.to_string().contains("must state schema"), "{rejection}");
    }

    #[test]
    fn the_tracked_pin_states_the_checkout_the_script_prepares() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let pin = load(&root).unwrap();
        let script = fs::read_to_string(root.join("scripts/checkout_novaseal.sh")).unwrap();
        assert!(script.contains("novaseal_pin.json"), "the checkout script must read the pin file");
        assert_eq!(pin["repository"], REPOSITORY);
        let revision = pin["revision"].as_str().unwrap();
        assert!(is_full_object_id(revision), "the tracked pin must name a full revision: {revision}");
        assert!(!script.contains(revision), "the pinned revision must have exactly one home");
    }
}
