//! Bind the tracked lifecycle Pool Lock to a concrete deployment.

use std::{fmt::Write as _, fs, path::Path};

use cellscript::package::{CkbTrustedExternalVerifierConfig, PackageManager};

pub const CHILD_ENTRY: &str = "verify_child";
pub const RECEIPT_ENTRY: &str = "verify_receipt";

pub fn pin(
    root: &Path,
    state_code: [u8; 32],
    hold_lock: [u8; 32],
    children: Option<[(u64, [u8; 32]); 2]>,
) -> anyhow::Result<&'static str> {
    anyhow::ensure!(state_code != [0; 32] && hold_lock != [0; 32], "missing lifecycle state Type or Lock");
    let manager = PackageManager::new(root.join("hook-lifecycle-pool"));
    let mut manifest = manager.read_manifest()?;
    let mut source = String::from("module finance_hook_lifecycle_deployment;\n");
    let [(before_dep, before_code), (after_dep, after_code)] = children.unwrap_or([(0, [0; 32]); 2]);
    for (name, hash) in
        [("STATE_CODE", state_code), ("HOLD_LOCK", hold_lock), ("BEFORE_CODE", before_code), ("AFTER_CODE", after_code)]
    {
        let bytes = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        writeln!(source, "public const {name}: [u8; 32] = b\"{bytes}\";")?;
    }
    writeln!(source, "public const BEFORE_DEP: u64 = {before_dep};")?;
    writeln!(source, "public const AFTER_DEP: u64 = {after_dep};")?;
    let bindings = &mut manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers;
    if let Some(children) = children {
        anyhow::ensure!(
            before_code != [0; 32] && after_code != [0; 32] && before_code != after_code && before_dep != after_dep,
            "lifecycle callbacks require separately pinned code and CellDeps"
        );
        *bindings = ["before_lifecycle", "after_lifecycle"]
            .into_iter()
            .zip(children)
            .map(|(phase, (_, hash))| CkbTrustedExternalVerifierConfig {
                proof_policy: None,
                schema: "cellscript-trusted-external-verifier-v1".into(),
                name: phase.into(),
                scope: format!("lock:{CHILD_ENTRY}"),
                operation: "spawn-wait".into(),
                adapter: "u64-output-v1".into(),
                code_hash: hash.iter().map(|byte| format!("{byte:02x}")).collect(),
                hash_type: "data".into(),
                source_identity: format!("finance_hook_child::{phase}"),
                applicability: "check-only callback for the authenticated fixed-role Pool Lock operation".into(),
                trust_basis: "frozen CellScript build and matched complete CKB transactions".into(),
                guarantees: vec![format!("returns the checked {phase} selector or zero")],
            })
            .collect();
    } else {
        bindings.clear();
    }
    fs::write(root.join("hook-lifecycle-deployment/src/lib.cell"), source)?;
    manager.write_manifest(&manifest)?;
    Ok(if children.is_some() { CHILD_ENTRY } else { RECEIPT_ENTRY })
}
