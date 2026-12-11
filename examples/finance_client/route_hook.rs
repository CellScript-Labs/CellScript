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

pub fn pin_controller(
    package: &Path,
    delivery: Delivery,
    network: [u8; 32],
    manager: [u8; 32],
    callback: [u8; 32],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let controller = package.join("src/main.cell");
    let template = fs::read_to_string(&controller)?;
    let mut source = String::new();
    for line in template.lines() {
        let pin = [("MANAGER", manager), ("NETWORK", network), ("CALLBACK", callback)]
            .into_iter()
            .find(|(name, _)| line.starts_with(&format!("private const {name}: ")));
        if let Some((name, bytes)) = pin {
            let literal = bytes.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            source.push_str(&format!("private const {name}: [u8; 32] = b\"{literal}\";\n"));
        } else {
            source.push_str(line);
            source.push('\n');
        }
    }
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
