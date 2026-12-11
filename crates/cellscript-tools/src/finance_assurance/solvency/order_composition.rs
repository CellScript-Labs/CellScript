//! Reconcile exact pool proceeds, shared maker credits and order successors.

use super::*;
use cellscript::protocol_bundle::{
    recipe::{Recipe, RecipeRole},
    ProtocolCellLocation, ProtocolScriptRole,
};

const FUND_DIRECT: &str = "actual-a-only-settlement-intent-funding";
const DIRECT: &str = "actual-direct-order-pool-settlement-with-zero-taker-b-input";
const RELEASE_DIRECT: &str = "actual-c1-authorizer-unwraps-all-residual-a-and-capacity";
const FUND_ALLOCATION: &str = "actual-buyer-funds-authenticated-allocation-plan";
const SHARE: &str = "actual-two-orders-share-one-aggregate-maker-payment";
const SHARE_MAXIMUM: &str = "actual-four-row-allocation-two-shared-payments-at-32-cells";
const RELEASE_ALLOCATION: &str = "actual-stale-allocation-authorizer-refunds-every-original-cell";

pub(super) const CASE_COUNTS: &[(&str, usize)] = &[
    (FUND_DIRECT, 1),
    (DIRECT, 1),
    (RELEASE_DIRECT, 1),
    (FUND_ALLOCATION, 3),
    (SHARE, 1),
    (SHARE_MAXIMUM, 1),
    (RELEASE_ALLOCATION, 1),
];

fn quantity(data: &[u8], offset: usize) -> Result<u128> {
    let size = reserve_amount(data.get(offset..).context("missing order composition amount")?)?;
    ensure!(size <= MAX_AMOUNT, "order composition amount exceeds the bounded profile");
    Ok(size)
}

fn asset(cell: &Cell) -> Result<packed::Script> {
    cell.0.type_().to_opt().context("missing settlement asset")
}

pub(super) fn fill(before: [&Cell; 2], after: [&Cell; 2]) -> Result<[u128; 2]> {
    let [state, escrow] = before;
    let [next, remainder] = after;
    let [prior, successor] = [&state.1, &next.1];
    ensure!(
        prior.len() == 320
            && successor.len() == 320
            && prior[..280] == successor[..280]
            && state.0 == next.0
            && word(prior, 312)?.checked_add(1) == Some(word(successor, 312)?)
            && escrow.0 == remainder.0
            && escrow.1.get(16..) == remainder.1.get(16..),
        "order transition changed the order, price, or escrow Cell identity"
    );
    let from = quantity(prior, 280)?;
    let to = quantity(successor, 280)?;
    let sold = to.checked_sub(from).context("order fill went backward")?;
    let n = quantity(prior, 224)?;
    let d = quantity(prior, 240)?;
    ensure!(sold > 0 && n > 0 && d > 0 && to <= quantity(prior, 256)?, "invalid cumulative order fill");
    let due = (to * n).div_ceil(d);
    let previous = (from * n).div_ceil(d);
    ensure!(
        quantity(prior, 296)? == previous
            && quantity(successor, 296)? == due
            && quantity(&escrow.1, 0)? == quantity(&remainder.1, 0)? + sold,
        "order entitlement or delivered escrow differs from signed price and fill"
    );
    Ok([sold, due - previous])
}

fn verify_funding(recipe: &Recipe, dev: &Value, arc: &Value, funding: &Cell, deposit: &Cell, retained: Option<&Cell>) -> Result<()> {
    let name = if retained.is_some() { "fund-allocation" } else { "fund-settlement" };
    let definition = recipe.actions.get(name).context("missing order funding Action")?;
    let entry = definition.entry.as_ref().context("missing funding entry")?;
    let recipe_asset = asset(funding)?;
    let plan = recipe.plan()?;
    ensure!(
        recipe.roots == [name]
            && entry.port == "asset"
            && entry.location == ProtocolCellLocation::Input
            && entry.script_role == ProtocolScriptRole::Type
            && entry.entry.name == "verify"
            && entry.script.code_hash == hex0x(recipe_asset.code_hash().as_slice())
            && entry.script.args == hex0x(recipe_asset.args().raw_data().as_ref())
            && recipe_asset == asset(deposit)?,
        "funding Recipe substituted the asset entry or deposit"
    );
    let rest = if let Some(retained) = retained {
        ensure!(
            asset(retained)? == recipe_asset && retained.0.lock() == funding.0.lock(),
            "allocation funding changed retained assets"
        );
        quantity(&retained.1, 0)?
    } else {
        0
    };
    ensure!(quantity(&funding.1, 0)? == quantity(&deposit.1, 0)? + rest, "funding amount differs from the signed Cells");
    let layout = serde_json::to_value(plan)?;
    for record in [dev, arc] {
        ensure!(
            record["recipe"]["layout"] == layout
                && record["recipe"]["bundle_hash"].is_null()
                && record["recipe"]["reference_signed_hash"] == record["serialized_transaction_hash"],
            "recorded funding Recipe differs from the signed transaction"
        );
    }
    Ok(())
}

pub(super) fn check(case: &str, dev: &Value, arc: &Value, transaction: &packed::Transaction) -> Result<()> {
    ensure!(dev["recipe"]["definition"] == arc["recipe"]["definition"], "paired order Recipe differs");
    let recipe: Recipe = serde_json::from_value(dev["recipe"]["definition"].clone()).context("missing order composition Recipe")?;
    let raw = transaction.raw();
    let inputs = observed_inputs(&raw, dev)?;
    let outputs = (0..raw.outputs().len()).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    match case {
        FUND_DIRECT | FUND_ALLOCATION => {
            ensure!(inputs.len() == 2 && outputs.len() == if case == FUND_DIRECT { 4 } else { 6 }, "unexpected funding extent");
            if case == FUND_DIRECT {
                verify_funding(&recipe, dev, arc, &inputs[1], &outputs[2], None)?;
            } else {
                verify_funding(&recipe, dev, arc, &inputs[0], &outputs[3], Some(&outputs[4]))?;
            }
        }
        RELEASE_DIRECT | RELEASE_ALLOCATION => {
            super::super::claim_swap_batch::compare_recipe(dev, arc, case, 0, 1)?;
            let (name, slot) = if case == RELEASE_DIRECT { ("release-settlement", 1) } else { ("release-allocation", 3) };
            let plan = recipe.plan()?;
            let original = &inputs[plan.input_index(name, "asset")?];
            let payout = &outputs[plan.output_index(name, "asset")?];
            let wallet = &inputs[plan.input_index(name, "authorizer")?].0.lock();
            ensure!(
                recipe.roots == [name] && asset(original)? == asset(payout)? && original.1 == payout.1 && payout.0.lock() == *wallet,
                "release changed the asset, amount or recipient"
            );
            if case == RELEASE_ALLOCATION {
                ensure!(inputs.len() == 5 && outputs.len() == 5, "unexpected allocation release extent");
                for (before, after) in inputs[..4].iter().zip(&outputs[..4]) {
                    ensure!(
                        before.0.capacity() == after.0.capacity()
                            && before.0.type_() == after.0.type_()
                            && before.1 == after.1
                            && after.0.lock() == *wallet,
                        "allocation release did not return an original Cell"
                    );
                }
            } else {
                ensure!(plan.input_index(name, "asset")? == slot, "direct settlement release changed its custody slot");
            }
        }
        DIRECT => {
            super::super::claim_swap_batch::compare_recipe(dev, arc, case, 0, 3)?;
            direct(&recipe, &inputs, &outputs)?;
        }
        SHARE | SHARE_MAXIMUM => {
            super::super::claim_swap_batch::compare_recipe(dev, arc, case, 0, 3)?;
            shared(&recipe, &inputs, &outputs, case == SHARE_MAXIMUM)?;
        }
        _ => anyhow::bail!("unknown order composition {case}"),
    }
    Ok(())
}

fn direct(recipe: &Recipe, inputs: &[Cell], outputs: &[Cell]) -> Result<()> {
    ensure!(inputs.len() >= 9 && outputs.len() >= 10, "incomplete direct settlement");
    let actions = &recipe.actions;
    ensure!(
        recipe.roots == ["order-pool-settlement"]
            && actions["order"].requires == [RecipeRole::new("pool", "proceeds")]
            && actions["settlement"].requires == [RecipeRole::new("pool", "state"), RecipeRole::new("order", "maker-payment")],
        "direct Recipe is missing the pool proceeds or maker payment"
    );
    let [sold, due] = fill([&inputs[3], &inputs[4]], [&outputs[3], &outputs[4]])?;
    let x = quantity(&inputs[1].1, 0)?;
    let y = quantity(&inputs[2].1, 0)?;
    let gross = quantity(&outputs[1].1, 0)?.checked_sub(x).context("pool reserve did not receive the offered asset")?;
    let paid = y.checked_sub(quantity(&outputs[2].1, 0)?).context("pool reserve did not pay the requested asset")?;
    let fee = u128::from(word(&inputs[0].1, 192)?);
    ensure!(fee < 10_000 && gross > 0 && x > 0, "invalid direct swap fee or reserve");
    let scaled = gross * (10_000 - fee);
    ensure!(
        paid == y * scaled / (x * 10_000 + scaled)
            && paid >= due
            && quantity(&outputs[5].1, 0)? == paid
            && asset(&outputs[5])? == asset(&inputs[2])?
            && outputs[5].0.lock().calc_script_hash().as_slice() == &inputs[3].1[128..160]
            && asset(&inputs[6])? == asset(&outputs[7])?
            && quantity(&inputs[6].1, 0)? + sold == quantity(&outputs[7].1, 0)? + gross,
        "signed pool proceeds, maker payment or taker remainder differ"
    );
    Ok(())
}

fn shared(recipe: &Recipe, inputs: &[Cell], outputs: &[Cell], maximum: bool) -> Result<()> {
    let count = if maximum { 32 } else { 9 };
    let output_count = if maximum { 32 } else { 8 };
    ensure!(inputs.len() == count && outputs.len() == output_count, "unexpected shared allocation extent");
    let table = &inputs[0].1;
    ensure!(table.len() == 416 && word(table, 112)? == 2, "unexpected allocation table");
    let rows = if maximum { 4 } else { 2 };
    ensure!(
        word(table, 120)? == rows && word(table, 104)? == if maximum { 8 } else { 7 },
        "wrong allocation row count or change slot"
    );
    let plan = recipe.plan()?;
    let mut total = [0u128; 2];
    let mut actual = BTreeMap::<usize, u128>::new();
    let mut roles: [BTreeSet<RecipeRole>; 2] = std::array::from_fn(|_| BTreeSet::new());
    for row in table[192..].chunks_exact(56).take(usize::try_from(rows)?) {
        let order = (0..2).find(|index| row[..32] == table[128 + 32 * index..160 + 32 * index]).context("credit has no order")?;
        let slot = usize::try_from(word(row, 32)?)?;
        let role = RecipeRole::new("payments", format!("maker-{slot}"));
        ensure!(plan.output_index(&role.action, &role.port)? == slot, "credit is bound to a different output");
        let units = quantity(row, 40)?;
        let payment = &outputs[slot];
        ensure!(
            asset(payment)? == asset(&inputs[7])?
                && payment.0.lock().calc_script_hash().as_slice() == &inputs[1 + 3 * order].1[128..160],
            "shared payment has the wrong asset or maker"
        );
        roles[order].insert(role);
        total[order] += units;
        *actual.entry(slot).or_default() += units;
    }
    let mut sold = 0;
    for i in 0..2 {
        let [delivered, due] = fill([&inputs[1 + 3 * i], &inputs[2 + 3 * i]], [&outputs[2 * i], &outputs[2 * i + 1]])?;
        ensure!(
            due == total[i] && recipe.actions[&format!("order-{i}")].requires == roles[i].iter().cloned().collect::<Vec<_>>(),
            "shared payment credits differ from the signed order entitlement or Recipe result"
        );
        sold += delivered;
    }
    for (slot, amount) in actual {
        ensure!(quantity(&outputs[slot].1, 0)? == amount, "signed maker payment differs from the sum of its rows");
    }
    let bought = &outputs[plan.output_index("buyer", "bought")?];
    let retained = &outputs[plan.output_index("buyer", "retained")?];
    ensure!(
        recipe.roots == ["shared-order-allocation"]
            && quantity(&bought.1, 0)? == sold
            && asset(bought)? == asset(&inputs[2])?
            && asset(retained)? == asset(&inputs[7])?
            && bought.0.lock() == inputs[8].0.lock()
            && retained.0.lock() == inputs[8].0.lock()
            && quantity(&retained.1, 0)? + total.iter().sum::<u128>() == quantity(&inputs[7].1, 0)?,
        "signed buyer settlement differs from the shared credit table"
    );
    Ok(())
}
