//! Bind both quotes to the inputs of a real pool replacement and price its fees.

use super::*;
use crate::finance_assurance::inventory_returns::observed_inputs;

const DONOR_FUNDING: &str = "multi-batch-fund-competing-donor";
const INIT_POSITION: usize = 3;
const BATCH_FIRST_POSITION: usize = 24;

fn point(tx: &packed::RawTransaction, slot: u32) -> packed::OutPoint {
    packed::OutPoint::new(tx.calc_tx_hash(), slot)
}

pub(super) fn check_tips(funding: &Value, donation: &Value, stale: &Value, reference: &Value) -> Result<()> {
    let height = |commit: &Value| -> Result<u64> {
        let height =
            commit["block_number"].as_str().and_then(|value| value.strip_prefix("0x")).context("missing commitment height")?;
        Ok(u64::from_str_radix(height, 16)?)
    };
    let funded = &funding["commitment"];
    let donated = &donation["commitment"];
    let funding_height = height(funded)?;
    let donation_height = height(donated)?;
    let stale_height = stale["block_number"].as_u64().context("missing retired quote height")?;
    let rebuilt_height = reference["block_number"].as_u64().context("missing re-quote height")?;
    ensure!(
        funded["status"] == "committed"
            && donated["status"] == "committed"
            && hex_field(funded, "block_hash")?.len() == 32
            && hex_field(donated, "block_hash")?.len() == 32
            && funding_height <= stale_height
            && stale_height < donation_height
            && donation_height <= rebuilt_height
            && (funding_height != stale_height || funded["block_hash"] == stale["block_hash"])
            && (donation_height != rebuilt_height || donated["block_hash"] == reference["block_hash"]),
        "quote references do not bracket the committed pool replacement"
    );
    Ok(())
}

fn require_inputs(
    raw: &packed::RawTransaction,
    actual: &[Cell],
    start: usize,
    origin: &packed::RawTransaction,
    slots: &[u32],
) -> Result<()> {
    for (index, &slot) in slots.iter().enumerate() {
        let i = start + index;
        let input = raw.inputs().get(i).context("missing donation predecessor")?;
        ensure!(
            input.previous_output() == point(origin, slot) && actual.get(i) == Some(&output(origin, slot as usize)?),
            "donation input {i} differs from its committed pool or funding predecessor"
        );
    }
    Ok(())
}

fn donation(
    cases: &BTreeMap<&str, &Value>,
    prior: &packed::RawTransaction,
    settled: &packed::RawTransaction,
    inputs: &[Cell],
) -> Result<[u128; 2]> {
    let lookup = |name| -> Result<_> {
        let case = *cases.get(name).with_context(|| format!("missing committed {name}"))?;
        ensure!(case["status"] == "node-committed", "{name} was not committed");
        Ok(case)
    };
    let donation = lookup(DONATION_CASE)?;
    let replace = signed(donation)?.raw();
    let funding = signed(lookup(DONOR_FUNDING)?)?.raw();
    let live = observed_inputs(&replace, donation)?;
    ensure!(live.len() == 6 && replace.outputs().len() == 6, "incorrect competing donation layout");
    require_inputs(&replace, &live, 0, prior, &[0, 1, 2])?;
    require_inputs(&replace, &live, 3, &funding, &[0, 2])?;
    require_inputs(settled, inputs, 0, &replace, &[0, 1, 2])?;
    let donor = live[3].0.lock();
    let change = output(&replace, 5)?;
    ensure!(
        donor != inputs[6].0.lock()
            && live[5].0.lock() == donor
            && live[5].0.type_().is_none()
            && live[5].1.is_empty()
            && change.0.lock() == donor
            && change.0.type_().is_none()
            && change.1.is_empty()
            && u64::from(live[5].0.capacity()).checked_sub(u64::from(change.0.capacity())) == Some(100_000_000),
        "competing donation lacked separate signer and fee funding"
    );

    let old = &live[0];
    let new = &inputs[0];
    ensure!(
        old.0 == new.0
            && old.1.len() == 504
            && new.1.len() == 504
            && old.1[..304] == new.1[..304]
            && old.1[336..432] == new.1[336..432]
            && old.1[464..496] == new.1[464..496]
            && word(&old.1, 496)?.checked_add(1) == Some(word(&new.1, 496)?),
        "competing donation changed pool price, principal, tick root or unrelated liabilities"
    );
    let liquidity = reserve_amount(&old.1[224..])?;
    ensure!((1..=MAX_AMOUNT).contains(&liquidity), "competing donation requires bounded active liquidity");
    let mut growth = [0; 2];
    for (side, amount) in [7, 11u128].into_iter().enumerate() {
        let refund = output(&replace, 3 + side)?;
        let wallet = &live[3 + side];
        let before = &live[1 + side];
        let after = &inputs[1 + side];
        let asset = before.0.type_().to_opt().context("missing donation asset Type")?;
        let fees = 304 + side * 16;
        let counter = 432 + side * 16;
        growth[side] = (amount << 64) / liquidity;
        ensure!(
            before.0 == after.0
                && before.1.len() == 112
                && after.1.len() == 112
                && before.1[16..] == after.1[16..]
                && reserve_amount(&before.1)?.checked_add(amount) == Some(reserve_amount(&after.1)?)
                && wallet.0.lock() == donor
                && refund.0 == wallet.0
                && wallet.0.type_() == before.0.type_()
                && value(&refund.0, &refund.1, &asset)?.checked_add(amount) == Some(value(&wallet.0, &wallet.1, &asset)?)
                && reserve_amount(&old.1[fees..])?.checked_add(amount) == Some(reserve_amount(&new.1[fees..])?)
                && reserve_amount(&old.1[counter..])?.checked_add(growth[side]) == Some(reserve_amount(&new.1[counter..])?),
            "competing donation did not fund exact fees from its own wallet"
        );
    }
    Ok(growth)
}

pub(super) fn check(
    cases: &BTreeMap<&str, &Value>,
    quote: &Value,
    settled: &packed::RawTransaction,
    inputs: &[Cell],
    tape: &[u8],
    end: usize,
) -> Result<()> {
    let opening = *cases.get(PREDECESSORS[0]).context("missing original quoted pool")?;
    let prior = signed(opening)?.raw();
    let replacement = &quote["retired"];
    let mut retired_points = settled.inputs().into_iter().map(|input| hex0x(input.previous_output().as_slice())).collect::<Vec<_>>();
    for (slot, prior_point) in retired_points[..3].iter_mut().enumerate() {
        *prior_point = hex0x(point(&prior, slot as u32).as_slice());
    }
    let retired = hex_field(replacement, "tape")?;
    ensure!(
        replacement["inputs"] == json!(retired_points)
            && retired.len() == tape.len()
            && retired[..end] == tape[..end]
            && retired != tape,
        "rebuilt Position batch changed its signed order or funding, or reused a retired tape"
    );
    let growth = donation(cases, &prior, settled, inputs)?;
    let position = &inputs[BATCH_FIRST_POSITION].1;
    let old = output(&prior, 0)?.1;
    ensure!(
        position.len() == 176
            && inputs[BATCH_FIRST_POSITION] == output(&prior, INIT_POSITION)?
            && (word(position, 64)?..word(position, 72)?).contains(&word(&old, 216)?)
            && position[96..128] == old[432..464],
        "first funding row does not start from the fee checkpoint of the original active Position"
    );
    let liquidity = reserve_amount(&position[80..])?;
    ensure!(liquidity == reserve_amount(&old[224..])?, "first Position does not account for all liquidity in the donation range");
    let retired = retired.get(end..end + FUNDING).context("missing retired Position funding proof")?;
    let current = tape.get(end..end + FUNDING).context("missing rebuilt Position funding proof")?;
    for (side, increment) in growth.into_iter().enumerate() {
        let checkpoint = 96 + 16 * side;
        let owed = 128 + 16 * side;
        let fraction = 160 + 8 * side;
        let old_fraction = word(position, fraction)?;
        let old_checkpoint = reserve_amount(&position[checkpoint..])?;
        let earned = increment
            .checked_mul(liquidity)
            .and_then(|value| value.checked_add(u128::from(old_fraction)))
            .context("competing donation exceeds the fee accrual domain")?;
        let old_owed = reserve_amount(&position[owed..])?;
        ensure!(
            reserve_amount(&retired[checkpoint..])? == old_checkpoint
                && Some(reserve_amount(&current[checkpoint..])?) == old_checkpoint.checked_add(increment)
                && reserve_amount(&retired[owed..])? == old_owed
                && Some(reserve_amount(&current[owed..])?) == old_owed.checked_add(earned >> 64)
                && word(retired, fraction)? == old_fraction
                && word(current, fraction)? == earned as u64,
            "retired or rebuilt funding proof differs from independently accrued Position fees"
        );
    }
    Ok(())
}
