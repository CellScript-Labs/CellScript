//! Reconcile native fee Recipes and their signed state, vaults and wallet balances.

use super::super::{
    claim_swap_batch::compare_recipe,
    delegated_settlement::{reserve_amount, word},
    inventory_returns::observed_inputs,
    ordered_settlement::{output, signed, witness, Cell, MAX_AMOUNT},
};
use anyhow::{ensure, Context, Result};
use ckb_types::{core::Capacity, packed};
use serde_json::{json, Value};

pub(super) const SOURCE: &str = "finance_node/fee_treasury/recipe.rs";
const PROTOCOL_AMOUNTS: usize = 136;
const EXTENSION_AMOUNTS: usize = 144;
const SCALE: u128 = 10_000;
const FEE: u128 = 100_000_000;

#[derive(Clone, Copy)]
enum Operation {
    Initialise,
    Rate,
    Swap,
    Collect,
    Prefund,
    Withdraw,
}

impl Operation {
    fn from_case(name: &str) -> Option<Self> {
        match name {
            "fee-treasury-initialise" => Some(Self::Initialise),
            "fee-treasury-governed-rate-update" => Some(Self::Rate),
            "fee-treasury-partial-collection" | "fee-treasury-final-collection" => Some(Self::Collect),
            "fee-extension-prefund-independent-vaults" => Some(Self::Prefund),
            "fee-extension-withdraw-owned-liability" => Some(Self::Withdraw),
            name if ["fee-treasury-ckb-", "fee-treasury-token-", "fee-extension-ckb-", "fee-extension-token-"]
                .iter()
                .any(|prefix| name.starts_with(prefix)) =>
            {
                Some(Self::Swap)
            }
            _ => None,
        }
    }

    fn projection(self, extension: bool) -> (&'static str, usize, usize, usize, usize) {
        let extra = usize::from(extension);
        match self {
            Self::Initialise => ("initialise-governed-pool", 4 + extra, 1, 4, 12 + extra * 3),
            Self::Rate => ("update-fee-rate", 1, 1, 2, 2),
            Self::Swap => ("settle-governed-swap", 3 + extra, 5 + extra, 10 + extra * 4, 10 + extra * 4),
            Self::Collect => ("collect-protocol-fees", 2, 2, 4, 6),
            Self::Prefund => ("prefund-extension-treasury", 2, 2, 6, 6),
            Self::Withdraw => ("withdraw-extension-treasury", 2, 2, 6, 6),
        }
    }
}

pub(super) fn check_pair(name: &str, dev: &Value, arc: &Value, extension: bool) -> Result<bool> {
    let Some(operation) = Operation::from_case(name) else {
        return Ok(false);
    };
    let (root, types, locks, inputs_count, outputs_count) = operation.projection(extension);
    ensure!(dev["status"] == "node-committed" && dev["recipe"]["definition"]["roots"] == json!([root]), "{name}: missing fee Recipe");
    compare_recipe(dev, arc, name, types, locks)?;
    let tx = signed(dev)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, dev)?;
    let outputs = (0..raw.outputs().len()).map(|index| output(&raw, index)).collect::<Result<Vec<_>>>()?;
    ensure!(inputs.len() == inputs_count && outputs.len() == outputs_count, "{name}: incompatible signed fee Cells");
    let capacity = |cells: &[Cell]| cells.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    ensure!(capacity(&inputs).checked_sub(capacity(&outputs)) == Some(FEE), "{name}: signed capacity does not reconcile with the fee");
    match operation {
        Operation::Initialise => {
            let reserve = pair(&outputs[1..3])?;
            let provider_before = pair(&inputs[2..4])?;
            let provider_after = pair(&outputs[3..5])?;
            ensure!(
                (0..2).all(|side| provider_before[side] == provider_after[side] + reserve[side])
                    && reserve == [amount(&outputs[0].1, 208)?, amount(&outputs[0].1, 224)?]
                    && amount(&outputs[0].1, 240)? == (reserve[0] * reserve[1]).isqrt()
                    && amount(&outputs[6].1, 0)? == 1000
                    && amount(&outputs[5].1, 0)? + 1000 == amount(&outputs[0].1, 240)?
                    && treasury(&outputs[9..12], PROTOCOL_AMOUNTS)? == [0; 2],
                "{name}: native pool genesis does not reconcile with the signed reserves and shares"
            );
            if extension {
                ensure!(treasury(&outputs[12..15], EXTENSION_AMOUNTS)? == [0; 2], "{name}: extension opened with a liability");
            }
        }
        Operation::Rate => {
            let (before, after) = (&inputs[1].1, &outputs[0].1);
            ensure!(
                before.len() == 144
                    && after.len() == 144
                    && before[..72] == after[..72]
                    && before[96..] == after[96..]
                    && word(before, 72)?.checked_add(1) == Some(word(after, 72)?)
                    && [word(after, 80)?, word(after, 88)?] == [75, 125],
                "{name}: signed rate-state change differs from the fixture"
            );
        }
        Operation::Swap => swap(name, &tx, &inputs, &outputs, extension)?,
        Operation::Collect | Operation::Prefund | Operation::Withdraw => {
            let protocol = matches!(operation, Operation::Collect);
            let offset = if protocol { PROTOCOL_AMOUNTS } else { EXTENSION_AMOUNTS };
            let old = treasury(&inputs[1..4], offset)?;
            let new = treasury(&outputs[..3], offset)?;
            let wallet = if protocol { [0; 2] } else { pair(&inputs[4..6])? };
            let paid = pair(&outputs[3..5])?;
            ensure!(
                (0..2).all(|side| wallet[side] + old[side] == paid[side] + new[side]),
                "{name}: signed treasury and wallet balances do not reconcile"
            );
        }
    }
    Ok(true)
}

fn amount(data: &[u8], offset: usize) -> Result<u128> {
    let amount = reserve_amount(data.get(offset..).context("missing fee amount")?)?;
    ensure!(amount <= MAX_AMOUNT, "fee amount exceeds the native pool profile");
    Ok(amount)
}

fn pair(cells: &[Cell]) -> Result<[u128; 2]> {
    let [native, token] = cells else {
        anyhow::bail!("expected native and token balances");
    };
    let available = u64::from(native.0.capacity())
        .checked_sub(native.0.occupied_capacity(Capacity::bytes(native.1.len())?)?.as_u64())
        .context("native fee Cell lacks occupied capacity")?;
    ensure!(u128::from(available) <= MAX_AMOUNT, "native fee amount exceeds the pool profile");
    Ok([available.into(), amount(&token.1, 0)?])
}

fn treasury(cells: &[Cell], balance_offset: usize) -> Result<[u128; 2]> {
    let [state, native, _] = cells else {
        anyhow::bail!("expected a treasury state and two vaults");
    };
    let balance = pair(&cells[1..])?;
    ensure!(
        balance == [amount(&state.1, balance_offset)?, amount(&state.1, balance_offset + 16)?] && amount(&native.1, 0)? == balance[0],
        "treasury liability differs from the two signed vault balances"
    );
    Ok(balance)
}

fn swap(name: &str, tx: &packed::Transaction, inputs: &[Cell], outputs: &[Cell], extension: bool) -> Result<()> {
    let sold = usize::from(name.contains("-token-"));
    let bought = 1 - sold;
    let exact_output = name.contains("-exact-output");
    let old = pair(&inputs[1..3])?;
    let new = pair(&outputs[1..3])?;
    for (reserves, state) in [(old, &inputs[0].1), (new, &outputs[0].1)] {
        ensure!(reserves == [amount(state, 208)?, amount(state, 224)?], "pool reserve cells differ from the signed state");
    }
    let rate = u128::from(word(&inputs[6].1, if exact_output { 88 } else { 80 })?);
    let share = u128::from(word(&inputs[7].1, 128)?);
    let gross = witness(tx, 0)?.output_type().to_opt().context("missing signed gross swap input")?.raw_data();
    let gross = u128::from(word(&gross, 8)?);
    ensure!(rate < SCALE && share <= SCALE && gross > 0 && gross <= MAX_AMOUNT && old[sold] > 0, "invalid fee calculation operands");
    let credit = (gross * rate / SCALE) * share / SCALE;
    ensure!(new[sold] == old[sold] + gross - credit, "{name}: pool deposit differs from gross input less protocol fee");

    let paid = old[bought].checked_sub(new[bought]).context("purchased reserve increased")?;
    let quote = |input| {
        let scaled = input * (SCALE - rate);
        old[bought] * scaled / (old[sold] * SCALE + scaled)
    };
    ensure!(
        if exact_output { quote(gross - 1) < paid && quote(gross) >= paid } else { quote(gross) == paid },
        "{name}: signed output differs from independent constant-product pricing"
    );

    let mut accrued = treasury(&inputs[7..10], PROTOCOL_AMOUNTS)?;
    accrued[sold] += credit;
    ensure!(treasury(&outputs[7..10], PROTOCOL_AMOUNTS)? == accrued, "{name}: protocol fee accrual differs");

    let (charged, rebated) = if extension {
        let adjustment = witness(tx, 10)?.output_type().to_opt().context("missing signed extension adjustment")?.raw_data();
        let amount = u128::from(word(&adjustment, 16)?);
        let (charge, rebate) = match word(&adjustment, 8)? {
            0 if amount == 0 => (0, 0),
            1 => (amount, 0),
            2 => (0, amount),
            _ => anyhow::bail!("unexpected fee adjustment kind"),
        };
        let mut balance = treasury(&inputs[10..13], EXTENSION_AMOUNTS)?;
        balance[sold] = (balance[sold] + charge).checked_sub(rebate).context("extension rebate exceeds backing")?;
        ensure!(treasury(&outputs[10..13], EXTENSION_AMOUNTS)? == balance, "{name}: extension vault balance differs");
        (charge, rebate)
    } else {
        (0, 0)
    };
    let input = pair(&inputs[4..6])?;
    let output = pair(&outputs[3..5])?;
    ensure!(
        input[sold] + rebated == output[sold] + gross + charged && input[bought] + paid == output[bought],
        "{name}: trader balances differ from the signed trade and its charges or rebates"
    );
    Ok(())
}
