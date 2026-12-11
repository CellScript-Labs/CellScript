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

pub struct PermissionPolicy {
    pub governor: [u8; 32],
    pub ceiling: u64,
}

#[allow(dead_code)] // Used by the shared inventory deployment.
pub struct ShareDeployment {
    pub share_code: [u8; 32],
    pub minimum_code: [u8; 32],
    pub delivery: QuoteDelivery,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Wallet,
    Returns,
    Shares,
    Deferred([u8; 32]),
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
    write_profile(package, deployment, delivery, liquidity, Profile::Wallet, None, None)
}

#[allow(dead_code)] // Used by the return-delta deployment lane.
pub fn write_return_controller(
    package: &Path,
    deployment: DeploymentCode,
    delivery: QuoteDelivery,
    liquidity: LiquidityDeployment,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    write_profile(package, deployment, delivery, Some(liquidity), Profile::Returns, None, None)
}

#[allow(dead_code)] // Used by the governed inventory deployment lane.
pub fn write_governed_controller(
    package: &Path,
    deployment: DeploymentCode,
    delivery: QuoteDelivery,
    liquidity: LiquidityDeployment,
    permissions: PermissionPolicy,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    write_profile(package, deployment, delivery, Some(liquidity), Profile::Returns, None, Some(permissions))
}

#[allow(dead_code)] // Used by the shared inventory deployment.
pub fn write_share_controller(
    package: &Path,
    deployment: DeploymentCode,
    delivery: QuoteDelivery,
    shares: ShareDeployment,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let liquidity = LiquidityDeployment { owner: [0; 32], delivery: shares.delivery };
    write_profile(
        package,
        deployment,
        delivery,
        Some(liquidity),
        Profile::Shares,
        Some((shares.share_code, shares.minimum_code)),
        None,
    )
}

#[allow(dead_code)] // Used by the deferred inventory deployment lane.
pub fn write_deferred_controller(
    package: &Path,
    deployment: DeploymentCode,
    delivery: QuoteDelivery,
    rebate_code: [u8; 32],
) -> Result<(), Box<dyn Error + Send + Sync>> {
    write_profile(package, deployment, delivery, None, Profile::Deferred(rebate_code), None, None)
}

fn write_profile(
    package: &Path,
    deployment: DeploymentCode,
    delivery: QuoteDelivery,
    liquidity: Option<LiquidityDeployment>,
    profile: Profile,
    share_codes: Option<([u8; 32], [u8; 32])>,
    permissions: Option<PermissionPolicy>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let return_deltas = profile != Profile::Wallet;
    fs::create_dir_all(package.join("src"))?;
    let manifest = r#"[package]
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
"#;
    let manifest = if return_deltas {
        manifest.replace("[dependencies]", "[dependencies]\nfinance_inventory_curve = { path = \"../inventory-curve\" }")
    } else {
        manifest.into()
    };
    fs::write(package.join("Cell.toml"), manifest)?;
    let mut bindings = Vec::new();
    let (swap_import, consumer, outputs) = delivery_source(delivery, false, profile, &mut bindings);
    let (imports, adjustment) = if let Some(liquidity) = liquidity {
        let (import, check, count) = delivery_source(liquidity.delivery, true, profile, &mut bindings);
        let adjust = match profile {
            Profile::Wallet => "inventory_adjustment_hash",
            Profile::Returns | Profile::Deferred(_) => "inventory_return_adjustment_hash",
            Profile::Shares => "inventory_share_adjustment_hash",
        };
        let mut imports = format!("{swap_import}\nuse finance_inventory_settlement::{adjust};");
        if import != swap_import {
            imports.push_str(&format!("\n{import}"));
        }
        let owner = literal(&liquidity.owner);
        let (output_count, share_guard, adjustment_args) = if let Some((code, _)) = &share_codes {
            let code = literal(code);
            (
                "adjustment_outputs".to_owned(),
                format!(
                    "let stock_change = (mode == 20) || (mode == 21);
        let adjustment_outputs: u64 = if stock_change {{ {} }} else {{ {count} }};
        require stock_change || ((shares == 0) && (a_limit == 0));",
                    count + 1
                ),
                format!("new InventoryShareTerms {{ share_code: {code}, shares, a_limit }}"),
            )
        } else {
            (count.to_string(), String::new(), owner)
        };
        let require_no_swap_return = if return_deltas { "require (after_charge == 0) && (after_rebate == 0);" } else { "" };
        let branch = format!(
            r#"if (mode >= 20) && (mode <= 24) {{
        {share_guard}
        require ckb::cell_count(source::output(0)) == {output_count};
        {require_no_swap_return}
        let observed = {adjust}(intent, deployment, own, {adjustment_args});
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
    let template = include_str!("../finance/inventory-settlement/controller-template.cell");
    let template = if return_deltas {
        template
            .replace("// INVENTORY_IMPORTS", "// INVENTORY_IMPORTS\nuse finance_inventory_curve::InventoryDelta;")
            .replace("witness rebate: u64, witness expected:", "witness rebate: u64, witness after_charge: u64, witness after_rebate: u64, witness expected:")
            .replace("valid_inventory_genesis", "valid_inventory_return_genesis")
            .replace("inventory_settlement_hash", "inventory_return_settlement_hash")
            .replace("inventory_return_settlement_hash(intent, deployment, own)",
                "inventory_return_settlement_hash(intent, new InventoryDelta { charge: after_charge, rebate: after_rebate }, deployment, own)")
    } else {
        template.into()
    };
    let template = if let Some((share, minimum)) = share_codes {
        template
            .replace("// INVENTORY_IMPORTS", "// INVENTORY_IMPORTS\nuse finance_inventory_settlement::InventoryShareTerms;")
            .replace(
                "witness after_rebate: u64, witness expected:",
                "witness after_rebate: u64, witness shares: u64, witness a_limit: u64, witness expected:",
            )
            .replace("valid_inventory_return_genesis", "valid_inventory_share_genesis")
            .replace(
                "require valid_inventory_share_genesis(deployment, own);",
                &format!("require valid_inventory_share_genesis(deployment, own, {}, {});", literal(&share), literal(&minimum)),
            )
            .replace("inventory_return_settlement_hash", "inventory_share_swap_hash")
            .replace(
                "require ckb::cell_count(source::input(0)) == 14;",
                "let execution_inputs: u64 = if mode == 21 { 15 } else { 14 };
    require ckb::cell_count(source::input(0)) == execution_inputs;",
            )
            .replace("// INVENTORY_ADJUSTMENT", "// INVENTORY_ADJUSTMENT\n    require (shares == 0) && (a_limit == 0);")
    } else {
        template
    };
    let template = if let Profile::Deferred(rebate_code) = profile {
        template
            .replace(
                "witness after_rebate: u64, witness expected:",
                "witness after_rebate: u64, witness deferred: u64, witness expected:",
            )
            .replace("inventory_return_settlement_hash", "inventory_deferred_settlement_hash")
            .replace(
                "rebate: after_rebate }, deployment, own)",
                &format!("rebate: after_rebate }}, deployment, own, deferred, {outputs}, {})", literal(&rebate_code)),
            )
            .replace(
                "require ckb::cell_count(source::output(0)) == 14; // OUTPUT_COUNT",
                &format!("let rebate_outputs: u64 = if deferred > 0 {{ 1 }} else {{ 0 }};\n    require ckb::cell_count(source::output(0)) == {outputs} + rebate_outputs;"),
            )
    } else {
        template
    };
    let template = if let Some(permissions) = permissions {
        let governor = literal(&permissions.governor);
        let ceiling = permissions.ceiling;
        template
            .replace("// INVENTORY_INITIAL_PERMISSIONS", &format!("require valid_initial_permissions(deployment, {governor}, {ceiling});"))
            .replace("// INVENTORY_PERMISSION_UPDATE", &format!(
                "if mode == 30 {{\n        require (charge == 0) && (rebate == 0) && (after_charge == 0) && (after_rebate == 0) && (expected == Hash::zero());\n        require update_inventory_permissions(deployment, own, {governor}, {ceiling}, specified, limit);\n        return 0;\n    }}"
            ))
            .replace("// INVENTORY_IMPORTS", "use finance_inventory_settlement::{valid_initial_permissions, update_inventory_permissions};\n// INVENTORY_IMPORTS")
    } else {
        template
    };
    let source = template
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
    profile: Profile,
    bindings: &mut Vec<CkbTrustedExternalVerifierConfig>,
) -> (String, String, usize) {
    match delivery {
        QuoteDelivery::Direct => {
            let function = match (profile, adjustment) {
                (Profile::Deferred(_), _) => "direct_inventory_deferred_quote_hash",
                (Profile::Shares, true) => "direct_inventory_share_adjustment_hash",
                (Profile::Shares, false) => "direct_inventory_share_quote_hash",
                (Profile::Returns, true) => "direct_inventory_return_adjustment_hash",
                (Profile::Returns, false) => "direct_inventory_return_quote_hash",
                (Profile::Wallet, true) => "direct_inventory_adjustment_hash",
                (Profile::Wallet, false) => "direct_inventory_quote_hash",
            };
            (format!("use finance_inventory_hook::{function};"), format!("require {function}() == expected;"), 14)
        }
        QuoteDelivery::Child { code, dependency_index } => {
            let entry = match (profile, adjustment) {
                (Profile::Deferred(_), _) => "deferred_child",
                (Profile::Shares, true) => "share_adjustment_child",
                (Profile::Shares, false) => "share_child",
                (Profile::Returns, true) => "return_adjustment_child",
                (Profile::Returns, false) => "return_child",
                (Profile::Wallet, true) => "adjustment_child",
                (Profile::Wallet, false) => "child",
            };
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
        QuoteDelivery::Receipt { code } => {
            let operation = match profile {
                Profile::Deferred(_) => "inventory_deferred_operation_hash",
                Profile::Shares => "inventory_share_operation_hash",
                Profile::Returns => "inventory_return_operation_hash",
                Profile::Wallet => "inventory_operation_hash",
            };
            let receipt_index = if profile == Profile::Shares && adjustment { "if stock_change { 15 } else { 14 }" } else { "14" };
            (
            format!("use finance_inventory_hook::{operation};"),
            format!(
                "let receipt = source::output({receipt_index});\n    ckb::require_cell_type_script_hash_type(receipt, {}, 4);\n    ckb::require_cell_type_args32(receipt, own.0);\n    require ckb::cell_data_size(receipt) == 113;\n    require ckb::cell_data_blake2b_span(receipt, 0, 32) == ckb::hash_data_packed({operation}());\n    require ckb::cell_data_blake2b_span(receipt, 32, 81) == expected;",
                literal(&code),
            ),
            15,
            )
        }
    }
}
