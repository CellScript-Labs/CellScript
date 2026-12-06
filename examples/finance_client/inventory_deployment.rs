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

pub struct LiquidityDeployment {
    pub owner: [u8; 32],
    pub delivery: QuoteDelivery,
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
    liquidity: Option<LiquidityDeployment>,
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
    let mut bindings = Vec::new();
    let (swap_import, consumer, outputs) = delivery_source(delivery, false, &mut bindings);
    let (imports, adjustment) = if let Some(liquidity) = liquidity {
        let (import, check, count) = delivery_source(liquidity.delivery, true, &mut bindings);
        let mut imports = format!("{swap_import}\nuse finance_inventory_settlement::inventory_adjustment_hash;");
        if import != swap_import {
            imports.push_str(&format!("\n{import}"));
        }
        let owner = literal(&liquidity.owner);
        let branch = format!(
            r#"if (mode >= 20) && (mode <= 24) {{
        require ckb::cell_count(source::output(0)) == {count};
        let observed = inventory_adjustment_hash(intent, deployment, own, {owner});
        require (observed != Hash::zero()) && (observed == expected);
        {check}
        return 0;
    }}"#
        );
        (imports, branch)
    } else {
        (swap_import, String::new())
    };
    if !bindings.is_empty() {
        let manager = PackageManager::new(package);
        let mut manifest = manager.read_manifest()?;
        manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers = bindings;
        manager.write_manifest(&manifest)?;
    }
    let source = include_str!("../finance/inventory-settlement/controller-template.cell")
        .replace("// INVENTORY_IMPORTS", &imports)
        .replace("// INVENTORY_ADJUSTMENT", &adjustment)
        .replace("require false; // INVENTORY_CONSUMER", &consumer)
        .replace("Hash::zero(), // CUSTODY_CODE", &format!("{},", literal(&deployment.custody)))
        .replace("Hash::zero(), // ASSET_CODE", &format!("{},", literal(&deployment.asset)))
        .replace("Hash::zero(), // SIGNER_CODE", &format!("{},", literal(&deployment.signer)))
        .replace("== 14; // OUTPUT_COUNT", &format!("== {outputs};"));
    fs::write(package.join("src/main.cell"), source)?;
    Ok(())
}

fn delivery_source(
    delivery: QuoteDelivery,
    adjustment: bool,
    bindings: &mut Vec<CkbTrustedExternalVerifierConfig>,
) -> (String, String, usize) {
    match delivery {
        QuoteDelivery::Direct => {
            let function = if adjustment { "direct_inventory_adjustment_hash" } else { "direct_inventory_quote_hash" };
            (format!("use finance_inventory_hook::{function};"), format!("require {function}() == expected;"), 14)
        }
        QuoteDelivery::Child { code, dependency_index } => {
            let entry = if adjustment { "adjustment_child" } else { "child" };
            bindings.push(CkbTrustedExternalVerifierConfig {
                proof_policy: None,
                schema: "cellscript-trusted-external-verifier-v1".into(),
                name: if adjustment { "inventory-adjustment" } else { "inventory-live" }.into(),
                scope: "action:verify".into(),
                operation: "spawn-wait".into(),
                adapter: "bytes-output-v1:81".into(),
                code_hash: hex::encode(code),
                hash_type: "data".into(),
                source_identity: format!("finance_inventory_hook::{entry}"),
                applicability: "fixed-role alternate-curve signed asset settlement".into(),
                trust_basis: "frozen CellScript package and matched complete CKB transactions".into(),
                guarantees: vec!["returns the exact packed result for the spent book and signed request".into()],
            });
            let hash = literal(&code);
            (
                String::new(),
                format!("let result = ckb::trusted_spawn_read_cell_dep_bytes({dependency_index}, {hash}, 81);\n    require ckb::hash_data_packed(result) == expected;"),
                14,
            )
        }
        QuoteDelivery::Receipt { code } => (
            "use finance_inventory_hook::inventory_operation_hash;".into(),
            format!(
                "let receipt = source::output(14);\n    ckb::require_cell_type_script_hash_type(receipt, {}, 4);\n    ckb::require_cell_type_args32(receipt, own.0);\n    require ckb::cell_data_size(receipt) == 113;\n    require ckb::cell_data_blake2b_span(receipt, 0, 32) == ckb::hash_data_packed(inventory_operation_hash());\n    require ckb::cell_data_blake2b_span(receipt, 32, 81) == expected;",
                literal(&code),
            ),
            15,
        ),
    }
}
