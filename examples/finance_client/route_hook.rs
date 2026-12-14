//! Deployment pins and receipt preimage for the public two-pool route hook.

use cellscript::package::{CkbTrustedExternalVerifierConfig, PackageManager};
use ckb_types::{packed::OutPoint, prelude::*};
use std::{error::Error, fs, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Child,
    Receipt,
}

impl Delivery {
    pub fn lane(self) -> &'static str {
        match self {
            Self::Child => "route-hook-child",
            Self::Receipt => "route-hook-receipt",
        }
    }

    pub fn from_lane(name: &str) -> Option<Self> {
        [Self::Child, Self::Receipt].into_iter().find(|delivery| delivery.lane() == name)
    }
}

fn pinned_source(template: &str, network: [u8; 32], manager: [u8; 32], callback: [u8; 32]) -> anyhow::Result<String> {
    let pins = [("MANAGER", manager), ("NETWORK", network), ("CALLBACK", callback)];
    let mut found = [false; 3];
    let mut source = String::new();
    for line in template.lines() {
        if let Some(index) = pins.iter().position(|(name, _)| line.starts_with(&format!("const {name}: [u8; 32] = "))) {
            let (name, bytes) = pins[index];
            anyhow::ensure!(!found[index] && bytes != [0; 32], "duplicate or zero route hook pin {name}");
            found[index] = true;
            let literal = bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            source.push_str(&format!("const {name}: [u8; 32] = b\"{literal}\";\n"));
        } else {
            source.push_str(line);
            source.push('\n');
        }
    }
    for ((name, _), present) in pins.into_iter().zip(found) {
        anyhow::ensure!(present, "missing route hook pin {name}");
    }
    Ok(source)
}

pub fn pin_controller(
    package: &Path,
    delivery: Delivery,
    network: [u8; 32],
    manager: [u8; 32],
    callback: [u8; 32],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let controller = package.join("src/main.cell");
    let source = pinned_source(&fs::read_to_string(&controller)?, network, manager, callback)?;
    fs::write(controller, source)?;
    if delivery == Delivery::Child {
        let packages = PackageManager::new(package);
        let mut manifest = packages.read_manifest()?;
        manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers = vec![CkbTrustedExternalVerifierConfig {
            proof_policy: None,
            schema: "cellscript-trusted-external-verifier-v1".into(),
            name: "route-reserve-approval".into(),
            scope: "lock:verify_child".into(),
            operation: "spawn-wait".into(),
            adapter: "bytes-output-v1:32".into(),
            code_hash: hex::encode(callback),
            hash_type: "data".into(),
            source_identity: "finance_route_hook::child".into(),
            applicability: "exact-input or exact-output route with two distinct pool predecessors".into(),
            trust_basis: "frozen route-hook package and exact deployment hash".into(),
            guarantees: vec!["checks each ordered leg's sold reserve growth against its own cap".into()],
        }];
        packages.write_manifest(&manifest)?;
    }
    Ok(())
}

pub struct Leg<'a> {
    pub pool: [u8; 32],
    pub origin: &'a OutPoint,
    pub before: &'a [u8],
    pub after: &'a [u8],
}

pub fn approval(
    network: [u8; 32],
    route: [u8; 32],
    mode: u64,
    manager: [u8; 32],
    manager_origin: &OutPoint,
    legs: [Leg<'_>; 2],
) -> [u8; 32] {
    let mut hasher = ckb_hash::new_blake2b();
    hasher.update(&1u64.to_le_bytes());
    hasher.update(&network);
    hasher.update(&route);
    hasher.update(&mode.to_le_bytes());
    hasher.update(&manager);
    hasher.update(manager_origin.as_slice());
    for leg in legs {
        hasher.update(&leg.pool);
        hasher.update(leg.origin.as_slice());
        hasher.update(&ckb_hash::blake2b_256(leg.before));
        hasher.update(&ckb_hash::blake2b_256(leg.after));
    }
    let mut digest = [0; 32];
    hasher.finalize(&mut digest);
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = include_str!("../finance/route-hook-controller/src/main.cell");

    #[test]
    fn route_hook_binds_every_deployment_constant_once() {
        let source = pinned_source(TEMPLATE, [1; 32], [2; 32], [3; 32]).unwrap();
        for (name, byte) in [("NETWORK", 1), ("MANAGER", 2), ("CALLBACK", 3)] {
            let literal = format!("\\x{byte:02x}").repeat(32);
            assert!(source.lines().any(|line| line == format!("const {name}: [u8; 32] = b\"{literal}\";")));
        }
        assert!(source.contains("const CALLBACK_DEP: u64 = 0;"));
        let missing = TEMPLATE.replace("const CALLBACK:", "const OTHER:");
        let duplicate = format!("{TEMPLATE}\nconst CALLBACK: [u8; 32] = MANAGER;");
        for invalid in [missing, duplicate] {
            assert!(pinned_source(&invalid, [1; 32], [2; 32], [3; 32]).is_err());
        }
        assert!(pinned_source(TEMPLATE, [1; 32], [2; 32], [0; 32]).is_err());
    }
}
