//! Read funded route Recipe roles and reconstruct their signed balance movements.

use super::*;
use cellscript::protocol_bundle::{
    recipe::{Recipe, RecipeRole},
    ProtocolCellLocation, ProtocolEntryKind, ProtocolScriptRole,
};

pub(super) const FUND: &str = "fund-authenticated-x-only-route-intent";
pub(super) const INPUT: &str = "actual-two-distinct-pool-exact-input-route";
pub(super) const OUTPUT: &str = "actual-two-distinct-pool-exact-output-route";
pub(super) const UNWRAP: &str = "actual-route-authorizer-unwraps-residual-assets-and-capacity";
pub(super) const REFUND: &str = "route-hook-authorizer-recovers-the-rejected-intent";

pub(super) fn check(lane: &str, case: &str, dev: &Value, arc: &Value, tx: &packed::Transaction) -> Result<bool> {
    if !matches!(case, FUND | INPUT | OUTPUT | UNWRAP | REFUND) {
        return Ok(false);
    }
    let recipe: Recipe = serde_json::from_value(dev["recipe"]["definition"].clone()).context("missing funded route Recipe")?;
    let layout = recipe.plan()?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, dev)?;
    let outputs = (0..raw.outputs().len()).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    if case == FUND {
        let role = recipe.actions.get("fund-route").context("missing funding Action")?;
        let entry = role.entry.as_ref().context("missing funding entry")?;
        let asset = inputs.first().context("missing funding input")?.0.type_().to_opt().context("missing funded asset Type")?;
        let planned = serde_json::to_value(&layout)?;
        for record in [dev, arc] {
            ensure!(
                record["recipe"]["definition"] == dev["recipe"]["definition"]
                    && record["recipe"]["layout"] == planned
                    && record["recipe"]["bundle_hash"].is_null()
                    && record["recipe"]["reference_signed_hash"] == record["serialized_transaction_hash"],
                "funding Recipe layout or reference differs"
            );
        }
        ensure!(
            recipe.roots == ["fund-route"]
                && role.inputs == ["asset-in", "funding"]
                && role.outputs == ["asset-in", "capacity", "descriptor", "change"]
                && inputs.len() == 2
                && outputs.len() == 4
                && entry.location == ProtocolCellLocation::Input
                && entry.port == "asset-in"
                && entry.entry.kind == ProtocolEntryKind::Action
                && entry.entry.name == "verify"
                && entry.script_role == ProtocolScriptRole::Type
                && asset.hash_type().as_slice() == [4]
                && entry.script.hash_type == "data2"
                && entry.script.code_hash == hex0x(asset.code_hash().as_slice())
                && entry.script.args == hex0x(&asset.args().raw_data())
                && outputs[0].0.type_().to_opt().as_ref() == Some(&asset)
                && inputs[0].1 == outputs[0].1
                && outputs[0].0.lock() == outputs[2].0.lock(),
            "funding does not move the original asset into the described route custody"
        );
        return Ok(true);
    }
    if matches!(case, UNWRAP | REFUND) {
        super::super::claim_swap_batch::compare_recipe(dev, arc, case, 0, 1)?;
        let roles = if case == UNWRAP { &["asset-in", "asset-out"][..] } else { &["asset-in"][..] };
        ensure!(
            recipe.roots == ["release-route"] && inputs.len() == roles.len() + 3 && outputs.len() == roles.len() + 1,
            "release Recipe has unexpected custody Cells"
        );
        let authorizer = inputs[layout.input_index("release-route", "authorizer")?].0.lock();
        for port in roles {
            let prior = &inputs[layout.input_index("release-route", port)?];
            let payout = &outputs[layout.output_index("release-route", port)?];
            ensure!(
                prior.0.type_().is_some()
                    && prior.0.type_() == payout.0.type_()
                    && prior.1 == payout.1
                    && payout.0.lock() == authorizer,
                "release changed the holder's route asset or amount"
            );
        }
        return Ok(true);
    }

    let hooked = lane.starts_with("route-hook-");
    let receipt = lane == "route-hook-receipt";
    super::super::claim_swap_batch::compare_recipe(dev, arc, case, usize::from(receipt), 3)?;
    let actions = &recipe.actions;
    let mut requirements = vec![RecipeRole::new("pool-x", "state"), RecipeRole::new("pool-y", "proceeds")];
    if hooked {
        requirements.push(RecipeRole::new("hook", "approval"));
        let result = actions.get("hook").context("missing Hook result")?;
        ensure!(
            result.requires
                == [RecipeRole::new("pool-x", "state"), RecipeRole::new("pool-y", "state"), RecipeRole::new("manager", "change")]
                && if receipt {
                    result.outputs == ["approval"] && result.entry.as_ref().is_some_and(|entry| entry.port == "approval")
                } else {
                    result.results == ["approval"] && result.entry.is_none()
                },
            "Hook result does not bind both pool successors and the manager change"
        );
    }
    ensure!(
        recipe.roots == ["funded-route"]
            && actions.get("funded-route").is_some_and(|action| action.requires == [RecipeRole::new("settlement", "asset-out")])
            && actions.get("pool-y").is_some_and(|action| action.requires == [RecipeRole::new("pool-x", "proceeds")])
            && actions.get("settlement").is_some_and(|action| action.requires == requirements),
        "funded route omits a required settlement result"
    );
    let mode = u64::from(case == OUTPUT);
    let posting = super::super::route_hook::routed_posting(&inputs, &outputs, mode)?;
    for (field, value) in ["spent_x", "intermediate_y", "received_z"].into_iter().zip(posting.movement) {
        ensure!(
            dev["route_flows"][field] == value.to_string() && arc["route_flows"][field] == dev["route_flows"][field],
            "reported route movement differs from signed Cell balances"
        );
    }
    Ok(true)
}
