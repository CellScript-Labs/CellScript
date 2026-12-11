//! Reconcile standalone Claim and native wallet Recipe roles with signed settlement evidence.

use super::*;

pub(super) const CLAIM_SOURCE: &str = "finance_node/claim_lifecycle_recipe.rs";
pub(super) const POOL_SOURCE: &str = "finance_node/native_pool_recipe.rs";

pub(super) fn check_case_counts(report: &Value, lane: &str, claim: bool, pool: bool) -> Result<()> {
    let expected: &[(&str, usize)] = match (lane, claim, pool) {
        ("backed-claims", true, _) => &[
            ("claims-open-empty-authentic-vault", 2),
            ("claims-deposit-real-asset-and-mint", 4),
            ("claims-transfer-part-of-a-holding", 1),
            ("claims-exchange-two-assets-across-vaults", 1),
            ("claims-redeem-and-refund-holder-capacity", 1),
            ("open-native-claim-vault", 1),
            ("deposit-native-ckb-and-issue-claims", 1),
            ("transfer-native-claim-to-a-second-holder", 1),
            ("partially-redeem-native-claim", 1),
            ("close-native-claim-and-refund-storage", 2),
        ],
        ("native-pool", true, true) => &[
            ("native-pool-a-for-b-exact-input", 1),
            ("native-pool-a-for-b-exact-output", 1),
            ("native-pool-b-for-a-exact-input", 1),
            ("native-pool-b-for-a-exact-output", 1),
            ("native-pool-lp-deposit", 1),
            ("native-pool-lp-withdrawal", 2),
            ("claims-open-empty-authentic-vault", 1),
            ("claims-deposit-real-asset-and-mint", 1),
            ("open-native-claim-vault", 1),
            ("deposit-native-ckb-and-issue-claims", 1),
        ],
        _ => return Ok(()),
    };
    let cases = report["cases"].as_array().context("missing standalone Recipe cases")?;
    for &(name, count) in expected {
        ensure!(
            cases
                .iter()
                .filter(|case| case["case"] == name && case["status"] == "node-committed" && !case["recipe"].is_null())
                .count()
                == count,
            "{lane}: expected {count} committed {name} Recipes"
        );
    }
    Ok(())
}

pub(super) fn check(name: &str, compiled: &Value, independent: &Value, check_claim: bool, check_pool: bool) -> Result<()> {
    let (types, locks, claim_actions, cycles) = match name {
        "claims-open-empty-authentic-vault" | "open-native-claim-vault" if check_claim => (1, 0, &["open-vault"][..], 7_000_000),
        "claims-deposit-real-asset-and-mint" | "deposit-native-ckb-and-issue-claims" if check_claim => {
            (2, 0, &["mint-claim"][..], 7_000_000)
        }
        "claims-transfer-part-of-a-holding" | "transfer-native-claim-to-a-second-holder" if check_claim => {
            (1, 0, &["transfer-claim"][..], 7_000_000)
        }
        "claims-exchange-two-assets-across-vaults" if check_claim => (4, 0, &["redeem-claim", "redeem-claim-1"][..], 7_000_000),
        "claims-redeem-and-refund-holder-capacity" | "partially-redeem-native-claim" | "close-native-claim-and-refund-storage"
            if check_claim =>
        {
            (2, 0, &["redeem-claim"][..], 7_000_000)
        }
        "native-pool-a-for-b-exact-input"
        | "native-pool-a-for-b-exact-output"
        | "native-pool-b-for-a-exact-input"
        | "native-pool-b-for-a-exact-output"
            if check_pool =>
        {
            (0, 1, &[][..], 5_000_000)
        }
        "native-pool-lp-deposit" | "native-pool-lp-withdrawal" if check_pool => (1, 1, &[][..], 5_000_000),
        _ => return Ok(()),
    };
    super::super::claim_swap_batch::compare_recipe(compiled, independent, name, types, locks)?;
    let recipe = &compiled["recipe"]["definition"];
    let actions = &recipe["actions"];
    if claim_actions.is_empty() {
        ensure!(recipe["roots"] == json!(["native-pool-operation"]), "{name}: wrong pool Recipe root");
        let wallet_uses = actions["wallet"]["requires"].as_array().context("missing wallet proceeds bindings")?;
        ensure!(
            wallet_uses.contains(&json!({"action":"pool","port":"state"}))
                && (types == 0
                    || wallet_uses
                        .iter()
                        .any(|role| role["action"] == "liquidity-shares" && matches!(role["port"].as_str(), Some("share" | "burn")))),
            "{name}: wallet proceeds omit the pool or LP result"
        );
    } else {
        let mut root = claim_actions.to_vec();
        root.push("fee");
        ensure!(
            recipe["roots"] == json!(["claim-settlement"]) && actions["claim-settlement"]["children"] == json!(root),
            "{name}: Claim Recipe has the wrong required actions"
        );
        for &action in claim_actions {
            let body = format!("{action}-cells");
            let required = &actions[action]["requires"];
            let expected = match action {
                "open-vault" => "vault",
                "mint-claim" => "ticket",
                "transfer-claim" => "recipient-ticket",
                _ => "payout",
            };
            ensure!(required == &json!([{"action":body,"port":expected}]), "{name}: missing Claim action result");
        }
    }
    for record in [compiled, independent] {
        let pool = &record["node_admission"]["tx_pool"];
        let measured = pool.get("cycles").unwrap_or(&pool["tx_pool_cycles"]);
        ensure!(
            (1..=cycles).contains(&number(measured)?)
                && number(&record["transaction_bytes"])? <= 8192
                && number(&record["witness_bytes"])? <= 1024,
            "{name}: standalone Recipe exceeds its transaction budget"
        );
    }
    Ok(())
}
