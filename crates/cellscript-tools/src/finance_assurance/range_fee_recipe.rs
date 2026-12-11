//! Check fee Recipes against the signed range Cell layout and leg order.

use super::{claim_swap_batch::compare_recipe, delegated_settlement::word, ordered_settlement::signed, paired_cases};
use anyhow::{ensure, Context, Result};
use cellscript::protocol_bundle::recipe::{Recipe, RecipeRole};
use serde_json::{json, Value};

const SOURCE: &str = "finance_node/concentrated_fee_recipe.rs";

enum Settlement {
    OpenPolicy,
    UpdatePolicy,
    Genesis,
    Swap,
    Pair,
    MixedPair,
    Collect,
    Prefund,
    Withdraw,
    OpenClaim,
    FundClaim,
    RedeemClaim,
}

impl Settlement {
    fn from_case(name: &str) -> Option<Self> {
        Some(match name {
            "range-fee-open-policy" => Self::OpenPolicy,
            "range-fee-update-policy" => Self::UpdatePolicy,
            "range-fee-genesis" => Self::Genesis,
            "range-fee-initial-base"
            | "range-fee-exact-output-override"
            | "range-fee-updated-base"
            | "range-extension-exact-input-a"
            | "range-extension-exact-output-b" => Self::Swap,
            "range-extension-pair-opposite" | "range-extension-pair-ordered-backing" => Self::Pair,
            "range-mixed-extension-wallet-first" | "range-mixed-extension-claim-first" => Self::MixedPair,
            "range-treasury-partial-collection" | "range-treasury-single-asset-collection" | "range-treasury-final-collection" => {
                Self::Collect
            }
            "range-extension-prefund" => Self::Prefund,
            "range-extension-withdraw" => Self::Withdraw,
            "range-extension-open-claim-a" | "range-extension-open-claim-b" | "range-fee-open-claim-a" | "range-fee-open-claim-b" => {
                Self::OpenClaim
            }
            "range-extension-fund-claim-a" | "range-extension-fund-claim-b" => Self::FundClaim,
            name if name.starts_with("range-extension-campaign-pair-") => Self::MixedPair,
            name if name.starts_with("range-fee-redeem-claim-") || name.starts_with("range-extension-campaign-redeem-") => {
                Self::RedeemClaim
            }
            _ => return None,
        })
    }

    fn projection(&self, lane: &str, inputs: usize, outputs: usize) -> Result<(&'static str, usize)> {
        let external = matches!(lane, "concentrated-independent-treasury" | "concentrated-independent-claims");
        let paid_in_claims = matches!(lane, "concentrated-independent-claims" | "concentrated-protocol-claims");
        Ok(match self {
            Self::OpenPolicy => ("open-range-fee-policy", 1),
            Self::UpdatePolicy => ("update-range-fee-policy", 1),
            Self::Genesis => {
                ensure!(matches!(outputs, 6 | 9), "unexpected governed range genesis shape");
                ("open-governed-range-pool", 1 + usize::from(outputs == 9))
            }
            Self::Swap => {
                let types = match inputs {
                    5 => 2,
                    8 => 3,
                    10 => 5,
                    _ => anyhow::bail!("unexpected governed range swap shape"),
                };
                ("settle-governed-range-swap", types)
            }
            Self::Pair => ("settle-wallet-range-extension-pair", 3),
            Self::MixedPair => ("settle-mixed-range-extension-pair", 5),
            Self::Collect => {
                let mut types = if external { 1 } else { 2 };
                if paid_in_claims {
                    ensure!(matches!(inputs, 6 | 8), "unexpected fee Claim funding shape");
                    types += inputs - 4;
                }
                ("collect-governed-range-fees", types)
            }
            Self::Prefund => ("prefund-range-extension-vault", 1),
            Self::Withdraw => ("withdraw-range-extension-vault", 1),
            Self::OpenClaim => ("open-range-fee-claim", 1),
            Self::FundClaim => ("fund-range-fee-claim", 2),
            Self::RedeemClaim => ("redeem-range-fee-claim", 2),
        })
    }

    fn check_leg_order(&self, recipe: &Recipe, raw: &ckb_types::packed::RawTransaction, name: &str) -> Result<()> {
        if !matches!(self, Self::Pair | Self::MixedPair) {
            return Ok(());
        }
        let first = &recipe.actions.get("first-leg").context("missing first extension order")?.requires;
        let second = &recipe.actions.get("second-leg").context("missing second extension order")?.requires;
        ensure!(second.contains(&RecipeRole::new("first-leg", "quote")), "{name}: second order did not require the first order");
        if matches!(self, Self::MixedPair) {
            let receipt = raw.outputs_data().get(7).context("missing mixed receipt")?.raw_data();
            let mode = word(&receipt, 64)?;
            let claim_first = match mode {
                64..=67 => false,
                68..=71 => true,
                _ => anyhow::bail!("{name}: invalid mixed receipt funding mode"),
            };
            let debit = RecipeRole::new("claim-debit", "state");
            ensure!(
                first.contains(&debit) == claim_first && second.contains(&debit) != claim_first,
                "{name}: Recipe Claim debit differs from the signed leg order"
            );
        }
        Ok(())
    }
}

pub(super) fn check(developer: &Value, architect: &Value) -> Result<()> {
    if !developer["application_compiled_source_hashes"][SOURCE].is_string() {
        return Ok(());
    }
    let lane = developer["selected_lane"].as_str().context("missing fee Recipe lane")?;
    let mut checked = 0;
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("unnamed fee Recipe case")?;
        if let Some(operation) = Settlement::from_case(name) {
            let raw = signed(dev)?.raw();
            let (root, types) = operation.projection(lane, raw.inputs().len(), raw.outputs().len())?;
            ensure!(
                dev["status"] == "node-committed" && dev["recipe"]["definition"]["roots"] == json!([root]),
                "{name}: missing fee Recipe"
            );
            compare_recipe(dev, arc, name, types, 0)?;
            let recipe = serde_json::from_value(dev["recipe"]["definition"].clone())?;
            operation.check_leg_order(&recipe, &raw, name)?;
            checked += 1;
        }
    }
    ensure!(checked > 0, "{lane}: no paired range fee Recipes");
    eprintln!("checked {checked} paired range fee Recipes for {lane}");
    Ok(())
}
