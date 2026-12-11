//! Replay constant-product LP migrations from signed reserve and share Cells.

use super::*;
use cellscript::protocol_bundle::recipe::{Recipe, RecipeRole};

pub(super) const FUNDED: &[&str] = &["atomic-withdraw-redeposit", "atomic-withdraw-rebalance-redeposit"];
pub(super) const REPEATED: &[&str] = &[
    "same-pool-migration-with-a-to-b-rebalance",
    "same-pool-migration-without-rebalance",
    "same-pool-migration-with-b-to-a-rebalance",
];
pub(super) const TARGET: &[&str] = &[
    "target-migration-swaps-b-for-a-and-deposits",
    "target-migration-deposits-without-a-swap",
    "target-migration-swaps-a-for-b-and-exits-source",
];
pub(super) const POLICY: &[&str] = &["migration-policy-authorized-swap", "migration-policy-authorized-skip-and-exit"];

pub(super) fn cases(lane: &str) -> impl Iterator<Item = &'static str> {
    let sets: &[&[&str]] = match lane {
        "liquidity-migration" => &[FUNDED, REPEATED, TARGET],
        "authorized-pool-migration" => &[POLICY],
        _ => &[],
    };
    sets.iter().flat_map(|set| set.iter().copied())
}

pub(super) fn amount(data: &[u8]) -> Result<u128> {
    let value = reserve_amount(data)?;
    ensure!(value <= MAX_AMOUNT, "migration amount exceeds the accounting profile");
    Ok(value)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Pool {
    pub(super) reserves: [u128; 2],
    pub(super) shares: u128,
    pub(super) fee: u128,
}

impl Pool {
    pub(super) fn read(cell: &Cell) -> Result<Self> {
        let data = &cell.1;
        ensure!(data.len() == 264, "wrong migration pool state layout");
        let pool = Self {
            reserves: [amount(&data[208..])?, amount(&data[224..])?],
            shares: amount(&data[240..])?,
            fee: word(data, 192)?.into(),
        };
        ensure!(
            pool.reserves.iter().all(|&value| value > 0) && pool.shares >= 1000 && pool.fee < 10_000,
            "invalid migration pool state"
        );
        Ok(pool)
    }

    pub(super) fn withdraw(&mut self, burn: u128) -> Result<[u128; 2]> {
        ensure!(burn > 0 && burn <= self.shares - 1000, "invalid LP amount for withdrawal");
        let proceeds = self.reserves.map(|reserve| reserve * burn / self.shares);
        self.shares -= burn;
        for (reserve, paid) in self.reserves.iter_mut().zip(proceeds) {
            *reserve -= paid;
        }
        Ok(proceeds)
    }

    fn rebalance(&mut self, sold: usize, gross: u128, offered: &mut [u128; 2]) -> Result<u128> {
        ensure!((1..=offered[sold]).contains(&gross), "swap exceeds available principal");
        let bought = 1 - sold;
        let effective = gross * (10_000 - self.fee);
        let output = self.reserves[bought] * effective / (self.reserves[sold] * 10_000 + effective);
        ensure!(output > 0, "migration swap has no proceeds");
        self.reserves[sold] += gross;
        self.reserves[bought] -= output;
        offered[sold] -= gross;
        offered[bought] += output;
        Ok(output)
    }

    pub(super) fn deposit(&mut self, funds: &mut [u128; 2]) -> Result<u128> {
        let [a, b] = self.reserves;
        let minted = (funds[0] * self.shares / a).min(funds[1] * self.shares / b);
        ensure!(minted > 0, "migration mints no LP shares");
        for (reserve, amount) in self.reserves.iter_mut().zip(funds) {
            let used = (*reserve * minted).div_ceil(self.shares);
            *amount = amount.checked_sub(used).context("deposit exceeds the remaining principal")?;
            *reserve += used;
        }
        self.shares += minted;
        Ok(minted)
    }
}

pub(super) fn successor(before: &Cell, after: &Cell, expected: Pool) -> Result<()> {
    ensure!(
        Pool::read(after)? == expected
            && before.0.lock() == after.0.lock()
            && before.0.type_() == after.0.type_()
            && before.1[..208] == after.1[..208]
            && word(&before.1, 256)?.checked_add(1) == Some(word(&after.1, 256)?),
        "signed migration pool does not match the calculated successor"
    );
    Ok(())
}

fn require(recipe: &Recipe, action: &str, producer: &str, port: &str) -> Result<()> {
    ensure!(
        recipe.actions.get(action).is_some_and(|action| action.requires.contains(&RecipeRole::new(producer, port))),
        "migration Recipe {action} does not require {producer}.{port}"
    );
    Ok(())
}

fn read_pair(cells: &[Cell], slots: [usize; 2]) -> Result<[u128; 2]> {
    let [a, b] = slots.map(|index| amount(&cells[index].1));
    Ok([a?, b?])
}

fn share_value(cell: &Cell) -> Result<u128> {
    if cell.0.type_().is_none() {
        ensure!(cell.1.is_empty(), "unexpected exited share payload");
        return Ok(0);
    }
    amount(&cell.1)
}

pub(super) fn check(case: &str, dev: &Value, arc: &Value, tx: &packed::Transaction) -> Result<()> {
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, dev)?;
    let outputs = (0..raw.outputs().len()).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    let recipe: Recipe = serde_json::from_value(dev["recipe"]["definition"].clone()).context("missing migration Recipe")?;
    ensure!(recipe.roots == ["liquidity-migration"], "unexpected migration Recipe root");
    if FUNDED.contains(&case) {
        let swap = case == FUNDED[1];
        super::super::claim_swap_batch::compare_recipe(dev, arc, case, 2, 2 + usize::from(swap))?;
        ensure!(dev["migration"] == arc["migration"], "paired funded migration amount differs");
        return funded(&recipe, &inputs, &outputs, &dev["migration"], swap);
    }

    let repeated = REPEATED.contains(&case);
    super::super::claim_swap_batch::compare_recipe(dev, arc, case, if repeated { 1 } else { 2 }, if repeated { 1 } else { 2 })?;
    let record = if repeated { "same_pool_migration" } else { "target_migration" };
    ensure!(dev[record] == arc[record], "paired migration balances differ");
    let witness = super::super::ordered_settlement::witness(tx, 0)?;
    let proof = witness.output_type().to_opt().context("missing signed migration plan")?.raw_data();
    let [source, holder, minted, refund, change] = if repeated {
        ensure!(inputs.len() == 5 && outputs.len() == 7 && proof.len() == 80, "unexpected repeated migration layout");
        [0, 4, 5, 3, 6]
    } else {
        let length = if POLICY.contains(&case) { 88 } else { 80 };
        ensure!(inputs.len() == 8 && outputs.len() == 11 && proof.len() == length, "unexpected target migration layout");
        [0, 7, 7, 8, 10]
    };
    ensure!(outputs[change].1 == ckb_blake2b256(&proof)?, "the signed migration commitment differs");
    let selector = usize::try_from(word(&proof, 8)?)?;
    let burn = u128::from(word(&proof, 16)?);
    let mut from = Pool::read(&inputs[source])?;
    let mut available = from.withdraw(burn)?;
    let branch = if selector == 0 { "skip" } else { "rebalance" };
    require(&recipe, branch, if repeated { "withdrawal" } else { "source" }, "principal")?;
    require(&recipe, if repeated { "deposit" } else { "destination" }, branch, "proceeds")?;
    let mut into = if repeated {
        from
    } else {
        successor(&inputs[0], &outputs[0], from)?;
        let a = &inputs[0].1[32..64];
        let b = &inputs[0].1[64..96];
        let target = &inputs[3].1;
        let pool = Pool::read(&inputs[3])?;
        if target[32..64] == *b {
            ensure!(target[64..96] == *a, "destination has different migration currencies");
            available.swap(0, 1);
        } else {
            ensure!(target[32..64] == *a && target[64..96] == *b, "destination has different migration currencies");
        }
        pool
    };
    let minimum_a = u128::from(word(&proof, 24)?);
    let minimum_b = u128::from(word(&proof, 32)?);
    let paid = Pool::read(&inputs[source])?.reserves.map(|reserve| reserve * burn / (from.shares + burn));
    ensure!(paid[0] >= minimum_a && paid[1] >= minimum_b, "withdrawal is below the signed minimum");
    if selector > 0 {
        ensure!(selector <= 2, "invalid signed migration amount branch");
        let quoted = into.rebalance(selector - 1, word(&proof, 40)?.into(), &mut available)?;
        ensure!(quoted >= u128::from(word(&proof, 48)?), "swap is below the signed minimum");
    }
    let new = into.deposit(&mut available)?;
    ensure!(
        new >= u128::from(word(&proof, 56)?) && read_pair(&outputs, [refund, refund + 1])? == available,
        "minted shares or refunds differ from the migration plan"
    );
    let remaining = share_value(&inputs[holder])?.checked_sub(burn).context("migration exceeds held shares")?;
    if repeated {
        successor(&inputs[0], &outputs[0], into)?;
        ensure!(share_value(&outputs[minted])? == remaining + new, "wrong same-pool share carry");
    } else {
        successor(&inputs[3], &outputs[3], into)?;
        ensure!(
            share_value(&outputs[6])? == remaining && share_value(&outputs[minted])? == new,
            "wrong source remainder or destination shares"
        );
    }
    Ok(())
}

fn decimal(value: &Value) -> Result<u128> {
    let value: u128 = value.as_str().context("missing recorded migration amount")?.parse()?;
    ensure!(value <= MAX_AMOUNT, "recorded migration amount exceeds the accounting profile");
    Ok(value)
}

fn funded(recipe: &Recipe, inputs: &[Cell], outputs: &[Cell], reported: &Value, swap: bool) -> Result<()> {
    let (target, output) = if swap { (9, 12) } else { (5, 7) };
    ensure!(inputs.len() == target + 6 && outputs.len() == output + 7, "unexpected funded migration layout");
    let branch = if swap { "rebalance" } else { "skip" };
    require(recipe, branch, "withdrawal", "principal")?;
    require(recipe, "destination", branch, "proceeds")?;
    require(recipe, "destination-shares", "destination", "pool")?;
    let burn = decimal(&reported["burned_shares"])?;
    let mut source = Pool::read(&inputs[0])?;
    let mut principal = source.withdraw(burn)?;
    successor(&inputs[0], &outputs[0], source)?;
    ensure!(read_pair(outputs, [3, 4])? == principal, "withdrawn principal differs from signed payouts");
    let mut gross = 0;
    if swap {
        let mut market = Pool::read(&inputs[5])?;
        gross = Pool::read(&outputs[7])?.reserves[1].checked_sub(market.reserves[1]).context("rebalance input went backward")?;
        let received = market.rebalance(1, gross, &mut principal)?;
        successor(&inputs[5], &outputs[7], market)?;
        ensure!(
            received == amount(&outputs[10].1)? && amount(&inputs[8].1)? == gross + amount(&outputs[11].1)?,
            "rebalance payout or prefunded remainder differs"
        );
    }
    let prefunding = [principal[0], principal[1] + gross];
    ensure!(
        prefunding == [decimal(&reported["gross_token_prefunding"][0])?, decimal(&reported["gross_token_prefunding"][1])?],
        "funded migration quote differs from signed principal"
    );
    let available = principal;
    let mut destination = Pool::read(&inputs[target])?;
    let minted = destination.deposit(&mut principal)?;
    successor(&inputs[target], &outputs[output], destination)?;
    ensure!(
        share_value(&inputs[4])? == share_value(&outputs[5])? + burn
            && share_value(&outputs[output + 5])? == minted
            && minted == decimal(&reported["minted_shares"])?,
        "funded migration LP balances differ from the signed Cells"
    );
    let before = read_pair(inputs, [target + 4, target + 5])?;
    let after = read_pair(outputs, [output + 3, output + 4])?;
    for side in 0..2 {
        ensure!(
            before[side].checked_sub(after[side]) == Some(available[side] - principal[side])
                && principal[side] == decimal(&reported["returned"][side])?,
            "destination funding or refund differs from the signed Cells"
        );
    }
    Ok(())
}
