//! Reconcile pool genesis and share holdings across the existing paired fixtures.

use super::*;

const SOURCE: &str = "finance_node/share_holdings_recipe.rs";
const ROUTE_POOL: &str = "initialise-authentic-route-pool";
const NATIVE_POOL: &str = "native-pool-initialise-real-reserves";
const MERGE: &str = "portfolio-merge-share-cells";

pub(in crate::finance_assurance) fn check(developer: &Value, architect: &Value) -> Result<()> {
    if !developer["application_compiled_source_hashes"][SOURCE].is_string() {
        return Ok(());
    }
    use ordinary_recipe::{PORTFOLIO_REINCLUSION, PORTFOLIO_TRANSFER};
    let required: &[(&str, usize)] = match developer["selected_lane"].as_str() {
        Some("pool-route" | "route-hook-child" | "route-hook-receipt") => &[(ROUTE_POOL, 2)],
        Some("complete" | "complete-c4") => &[(ROUTE_POOL, 2), ("actual-c1-pool-initialisation", 1)],
        Some("backed-claims") => &[("claims-create-authentic-constant-product-pool", 1)],
        Some("claim-swap-batch") => &[("claim-swap-initialise-and-provide", 4)],
        Some("native-pool" | "native-pool-storage") => &[(NATIVE_POOL, 1)],
        Some("authorized-pool-migration") => &[("initialise-pool-with-migration-policy", 3)],
        Some("signed-intent" | "wallet-deadlines") => &[("bootstrap-live-pool-for-the-matched-intent-paths", 1)],
        Some("lp-portfolio") => &[(PORTFOLIO_TRANSFER, 1), (PORTFOLIO_REINCLUSION, 1), (MERGE, 1)],
        _ => return Ok(()),
    };
    let mut counts = BTreeMap::new();
    let mut transfer = None;
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing pool or share case name")?;
        if !required.iter().any(|(expected, _)| name == *expected) {
            continue;
        }
        ensure!(dev["status"] == "node-committed", "{name}: missing commitment");
        compare_case(dev, arc, name)?;
        let tx = validate_signed(dev)?;
        *counts.entry(name).or_insert(0) += 1;
        if name == PORTFOLIO_REINCLUSION {
            let (first_dev, first_arc) = transfer.context("missing first share transfer inclusion")?;
            ordinary_recipe::check_reinclusion(first_dev, dev)?;
            ordinary_recipe::check_reinclusion(first_arc, arc)?;
            continue;
        }
        let raw = tx.raw();
        let inputs = observed_inputs(&raw, dev)?;
        let outputs = (0..raw.outputs().len()).map(|index| output(&raw, index)).collect::<Result<Vec<_>>>()?;
        if matches!(name, PORTFOLIO_TRANSFER | MERGE) {
            let merged = name == MERGE;
            let root = if merged { "merge-shares" } else { "transfer-shares" };
            ensure!(dev["recipe"]["definition"]["roots"] == json!([root]), "{name}: wrong LP holdings Recipe");
            super::super::claim_swap_batch::compare_recipe(dev, arc, name, 1, 0)?;
            check_holdings(merged, &inputs, &outputs)?;
            if !merged {
                transfer = Some((dev, arc));
            }
        } else {
            ensure!(dev["recipe"]["definition"]["roots"] == json!(["initialise-pool"]), "{name}: wrong pool genesis Recipe");
            super::super::claim_swap_batch::compare_recipe(dev, arc, name, 1, 1)?;
            ordinary_recipe::check_genesis(&inputs, &outputs, name == NATIVE_POOL)?;
        }
    }
    for &(name, count) in required {
        ensure!(counts.get(name) == Some(&count), "{name}: incomplete pool or share Recipe coverage");
    }
    Ok(())
}

fn check_holdings(merged: bool, inputs: &[Cell], outputs: &[Cell]) -> Result<()> {
    let (source, other_holding, funding, retained, recipient, change) = match (merged, inputs, outputs) {
        (false, [source, funding], [retained, recipient, change]) => (source, None, funding, retained, Some(recipient), change),
        (true, [source, added, funding], [combined, change]) => (source, Some(added), funding, combined, None, change),
        _ => anyhow::bail!("share holdings Recipe has the wrong signed Cell layout"),
    };
    let owner = source.0.lock();
    ensure!(
        retained.0.lock() == owner && funding.0.lock() == owner && change.0.lock() == owner,
        "share change went to a different holder"
    );
    let read = |cell: &Cell| -> Result<u128> {
        ensure!(
            !cell.0.type_().is_none() && cell.0.type_() == source.0.type_() && cell.1.get(16..) == source.1.get(16..),
            "share transfer or merge changed the LP identity"
        );
        lp_migration::amount(&cell.1)
    };
    let available = read(source)?;
    let remainder = read(retained)?;
    if let Some(recipient) = recipient {
        let paid = read(recipient)?;
        ensure!(
            paid == 2400 && recipient.0.lock() != owner && available == paid + remainder,
            "share transfer does not conserve ownership"
        );
    }
    if let Some(other) = other_holding {
        ensure!(other.0.lock() == owner && available + read(other)? == remainder, "merge changed the holder or the share total");
    }
    Ok(())
}
