//! Recompute the quoted price limit and bind it to the signed receipt.

use super::super::read_report;
use anyhow::{ensure, Context, Result};
use cellscript::fixed_cell_builder::{fixed_cell_contracts, FixedCellContract};
use ckb_types::{packed, prelude::*};
use serde_json::Value;
use std::path::Path;

const Q32: u128 = 1 << 32;
const BPS: u128 = 10_000;

pub(super) fn check_recovery(report: &Value, swaps: &[Value]) -> Result<()> {
    let idle = &report["concentrated_pools"]["price_history"];
    let [first, second] = idle["pools"].as_array().context("missing restarted price histories")?.as_slice() else {
        anyhow::bail!("expected price checkpoints for two pools");
    };
    let rollback_height = number(idle, "rollback_height")?;
    for pool in [first, second] {
        let recovery = &pool["checkpoint_recovery"];
        let seed = &recovery["seed"];
        let initial = &recovery["first"];
        let rollback = &recovery["rollback"];
        let replacement = &recovery["replacement"];
        ensure!(
            seed["resumed_from"].is_null()
                && seed["checkpoint_written"] == true
                && initial["resumed_from"] == rollback["resumed_from"]
                && replacement["resumed_from"] == rollback["resumed_from"]
                && number(&rollback["resumed_from"], "height")? == rollback_height
                && number(rollback, "future_checkpoints")? == 1
                && number(rollback, "fetched_blocks")? == 1
                && number(replacement, "replaced_checkpoints")? == 1
                && recovery["clean_samples_match"] == true,
            "missing verified price history rollback or reinclusion"
        );
        for step in [seed, initial, rollback, replacement] {
            ensure!(cache_healthy(step), "price checkpoint storage reported errors");
        }
    }
    for swap in swaps {
        let policy = &swap["price_policy"];
        let step = &policy["checkpoint_recovery"];
        let height = number(policy, "tip_height")?;
        let anchor = number(&step["resumed_from"], "height")?;
        ensure!(
            cache_healthy(step)
                && step["checkpoint_written"] == true
                && height.checked_sub(anchor).and_then(|span| span.checked_add(1)) == step["fetched_blocks"].as_u64(),
            "wallet price policy did not use a bounded checkpoint suffix"
        );
    }
    Ok(())
}

fn cache_healthy(recovery: &Value) -> bool {
    recovery["cache_errors"].as_array().is_some_and(Vec::is_empty)
}

pub(super) fn check(
    developer_dir: &Path,
    architect_dir: &Path,
    developer: &Value,
    architect: &Value,
    developer_swaps: &[Value],
    architect_swaps: &[Value],
) -> Result<()> {
    let layout = |directory: &Path| -> Result<FixedCellContract> {
        let metadata = read_report(&directory.join("artifacts/concentrated-swap.elf.meta.json"))?;
        fixed_cell_contracts(&serde_json::from_value(metadata)?)?.remove("SwapReceipt").context("missing SwapReceipt layout")
    };
    let (developer_layout, architect_layout) = (layout(developer_dir)?, layout(architect_dir)?);
    for (index, (dev, arc)) in developer_swaps.iter().zip(architect_swaps).enumerate() {
        check_swap(developer, dev, index, &developer_layout)?;
        check_swap(architect, arc, index, &architect_layout)?;
        for field in ["direction", "currencies", "predecessor", "tick_root", "discount_bps", "bound"] {
            ensure!(dev["price_policy"][field] == arc["price_policy"][field], "price policy {field} differs across assurance modes");
        }
    }
    Ok(())
}

fn number(value: &Value, name: &str) -> Result<u64> {
    value[name].as_u64().with_context(|| format!("missing price observation {name}"))
}

fn check_swap(report: &Value, swap: &Value, index: usize, layout: &FixedCellContract) -> Result<()> {
    let quote = &swap["price_policy"];
    let [start, end] = quote["window_millis"].as_array().context("missing price window")?.as_slice() else {
        anyhow::bail!("invalid price window coordinates");
    };
    let start = start.as_u64().context("missing price window start")?;
    let end = end.as_u64().context("missing price window end")?;
    let now = number(quote, "now_millis")?;
    let duration = end.checked_sub(start).context("reversed price window")?;
    ensure!(
        (1..=5_000).contains(&duration) && now.checked_sub(end).is_some_and(|age| age <= 60_000),
        "price window exceeded its freshness limits"
    );
    let latest = &quote["latest"];
    ensure!(
        quote["tip"].is_string()
            && number(quote, "tip_height")? >= number(latest, "height")?
            && latest["point"] == quote["predecessor"]
            && latest["tick_root"] == quote["tick_root"]
            && quote["strict_policy_rejected_before_signing"] == true,
        "missing price quote predecessor or pre-signing rejection"
    );
    let currencies = quote["currencies"].as_array().context("missing price quote assets")?;
    ensure!(
        currencies.len() == 2 && currencies.iter().all(Value::is_string) && currencies[0] != currencies[1],
        "invalid quote assets"
    );
    let reverse = index == 0;
    let direction = if reverse { "BToA" } else { "AToB" };
    ensure!(quote["direction"] == direction, "misoriented historical swap price");
    let price = window_price(quote, start, end, reverse)?;
    let input = u128::from(number(swap, "pay_in")?);
    let output = u128::from(number(swap, "receive")?);
    let discount = u128::from(number(quote, "discount_bps")?);
    ensure!(discount == 2_500 && output < (input * price).div_ceil(Q32), "strict wallet bound did not reject the quoted amounts");
    let rate = price * (BPS - discount);
    ensure!(rate > 0, "zero historical price");
    let (mode, specified, limit) = if reverse {
        let floor = (input * rate).div_ceil(Q32 * BPS);
        ensure!(
            floor > 1 && floor <= output && quote["bound"]["minimum_output"].as_u64().map(u128::from) == Some(floor),
            "incorrect historical exact-input floor"
        );
        (1, 100, floor)
    } else {
        let cap = output * Q32 * BPS / rate;
        ensure!(
            cap < 20 && input <= cap && quote["bound"]["maximum_input"].as_u64().map(u128::from) == Some(cap),
            "incorrect historical exact-output cap"
        );
        (2, 4, cap)
    };
    let case = report["cases"]
        .as_array()
        .context("missing node cases")?
        .iter()
        .find(|case| case["case"] == swap["case"])
        .context("missing signed historical price swap")?;
    ensure!(case["inputs"][0]["out_point"] == quote["predecessor"], "signed swap uses a different price predecessor");
    let tx = case["transaction"].as_str().context("missing signed price transaction")?;
    let tx = packed::Transaction::from_slice(&hex::decode(tx.trim_start_matches("0x"))?)?;
    let receipt = tx.raw().outputs_data().get(3).context("missing signed SwapReceipt output")?.raw_data();
    let fields = layout.decode_fields(&receipt)?;
    for (name, expected) in [("mode", mode), ("specified", specified), ("limit", limit as u64)] {
        ensure!(fields.get(name) == Some(&expected.to_le_bytes().as_slice()), "signed receipt has the wrong {name}");
    }
    Ok(())
}

fn window_price(quote: &Value, start: u64, end: u64, reverse: bool) -> Result<u128> {
    let samples = quote["samples"].as_array().context("missing priced samples")?;
    let mut total = 0;
    let mut weighted_price = 0;
    let mut weighted_depth = 0;
    let mut segments = 0;
    for (index, sample) in samples.iter().enumerate() {
        let since = number(sample, "median_millis")?;
        let until = if let Some(next) = samples.get(index + 1) {
            ensure!(
                number(sample, "revision")?.checked_add(1) == Some(number(next, "revision")?),
                "noncontiguous price observation revisions"
            );
            number(next, "median_millis")?
        } else {
            end
        };
        ensure!(until >= since && until <= end && until - since <= 180_000, "invalid price observation cadence");
        let millis = until.saturating_sub(since.max(start));
        if millis == 0 {
            continue;
        }
        let liquidity = number(sample, "active_liquidity")?;
        let square = u128::from(number(sample, "sqrt_price_q32")?).pow(2);
        ensure!(liquidity > 0 && square > 0, "window included unpriced liquidity");
        let price = if reverse { (1u128 << 96) / square } else { square / Q32 };
        let price = u64::try_from(price).context("historical price exceeds Q32 range")?;
        total += millis;
        weighted_price += u128::from(price) * u128::from(millis);
        weighted_depth += u128::from(liquidity) * u128::from(millis);
        segments += 1;
    }
    ensure!(total == end - start && segments == number(quote, "priced_segments")?, "price samples do not cover the window");
    let price = weighted_price / u128::from(total);
    ensure!(
        price == u128::from(number(quote, "price_out_per_in_q32")?)
            && weighted_depth / u128::from(total) == u128::from(number(quote, "mean_active_liquidity")?),
        "historical time integral differs"
    );
    Ok(price)
}
