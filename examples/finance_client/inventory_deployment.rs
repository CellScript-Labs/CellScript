//! Freeze the controller source and exact callback identity for an inventory deployment.

use cellscript::package::{CkbTrustedExternalVerifierConfig, PackageManager};
use std::{error::Error, fs, path::Path};

pub struct DeploymentCode {
    pub custody: [u8; 32],
    pub asset: [u8; 32],
    pub signer: [u8; 32],
}

pub enum QuoteDelivery {
    Direct,
    Child { code: [u8; 32], dependency_index: u64 },
    Receipt { code: [u8; 32] },
}

fn literal(hash: &[u8; 32]) -> String {
    let bytes = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    format!("Hash::from_bytes(b\"{bytes}\")")
}

/// The destination is a new package with the inventory libraries beside it.
pub fn write_controller(
    package: &Path,
    deployment: DeploymentCode,
    delivery: QuoteDelivery,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    fs::create_dir_all(package.join("src"))?;
    fs::write(
        package.join("Cell.toml"),
        r#"[package]
cellscript_version = ">=0.33.0-alpha.2"
edition = "2027"
name = "finance_inventory_settlement_parent"
version = "0.1.0"
entry = "src/main.cell"

[dependencies]
finance_inventory_hook = { path = "../inventory-hook" }
finance_inventory_settlement = { path = "../inventory-settlement" }

[build]
target = "riscv64-elf"
target_profile = "ckb"
"#,
    )?;
    let (imports, consumer, outputs) = match delivery {
        QuoteDelivery::Direct => (
            "use finance_inventory_hook::direct_inventory_quote_hash;",
            "require direct_inventory_quote_hash() == expected;".into(),
            14,
        ),
        QuoteDelivery::Child { code, dependency_index } => {
            let manager = PackageManager::new(package);
            let mut manifest = manager.read_manifest()?;
            let binding = CkbTrustedExternalVerifierConfig {
                proof_policy: None,
                schema: "cellscript-trusted-external-verifier-v1".into(),
                name: "inventory-live".into(),
                scope: "action:verify".into(),
                operation: "spawn-wait".into(),
                adapter: "bytes-output-v1:81".into(),
                code_hash: hex::encode(code),
                hash_type: "data".into(),
                source_identity: "finance_inventory_hook::child".into(),
                applicability: "fixed-role alternate-curve swap and signed asset settlement".into(),
                trust_basis: "frozen CellScript package and matched complete CKB transactions".into(),
                guarantees: vec!["returns the exact packed quote for the spent book and signed request".into()],
            };
            manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers = vec![binding];
            manager.write_manifest(&manifest)?;
            let hash = literal(&code);
            (
                "",
                format!("let result = ckb::trusted_spawn_read_cell_dep_bytes({dependency_index}, {hash}, 81);\n    require ckb::hash_data_packed(result) == expected;"),
                14,
            )
        }
        QuoteDelivery::Receipt { code } => (
            "use finance_inventory_hook::inventory_operation_hash;",
            format!(
                "let receipt = source::output(14);\n    ckb::require_cell_type_script_hash_type(receipt, {}, 4);\n    ckb::require_cell_type_args32(receipt, own.0);\n    require ckb::cell_data_size(receipt) == 113;\n    require ckb::cell_data_blake2b_span(receipt, 0, 32) == ckb::hash_data_packed(inventory_operation_hash());\n    require ckb::cell_data_blake2b_span(receipt, 32, 81) == expected;",
                literal(&code),
            ),
            15,
        ),
    };
    let source = include_str!("../finance/inventory-settlement/controller-template.cell")
        .replace("// INVENTORY_IMPORTS", imports)
        .replace("require false; // INVENTORY_CONSUMER", &consumer)
        .replace("Hash::zero(), // CUSTODY_CODE", &format!("{},", literal(&deployment.custody)))
        .replace("Hash::zero(), // ASSET_CODE", &format!("{},", literal(&deployment.asset)))
        .replace("Hash::zero(), // SIGNER_CODE", &format!("{},", literal(&deployment.signer)))
        .replace("== 14; // OUTPUT_COUNT", &format!("== {outputs};"));
    fs::write(package.join("src/main.cell"), source)?;
    Ok(())
}
