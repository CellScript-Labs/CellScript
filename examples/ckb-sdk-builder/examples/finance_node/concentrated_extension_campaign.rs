//! Generated mixed wallet/Claim campaigns for both extension architectures.

use super::*;
use crate::concentrated_extension_pair::ClaimOrder;
use crate::concentrated_pool::PositionCell;
use extension_claims::Funding;
use extension_pair::Participants;
use serde::Deserialize;
use std::{
    io::Write,
    process::{Command, Stdio},
};

const STOCK: u128 = 1_000_000;
const CLAIM_STOCK: u128 = 4000;

pub(crate) const ORACLE: &str = include_str!("../../../../tests/support/finance_extension_campaign.mjs");

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Adjustment {
    Charge,
    Rebate,
}

#[derive(Clone, Copy, Deserialize)]
struct Order {
    left: bool,
    exact_input: bool,
    amount: u64,
    cap: u64,
    limit: u64,
    adjustment: Adjustment,
    value: u128,
}

impl Order {
    fn quote(self) -> Result<(Request, SwapTerms)> {
        let direction = if self.left { Direction::AToB } else { Direction::BToA };
        let amount = if self.exact_input {
            Amount::ExactInput { gross: self.amount, minimum_output: self.cap }
        } else {
            Amount::ExactOutput { output: self.amount, maximum_input: self.cap }
        };
        let adjustment = match self.adjustment {
            Adjustment::Charge => ExtensionAdjustment::Charge(self.value),
            Adjustment::Rebate => ExtensionAdjustment::Rebate(self.value),
        };
        Ok((
            Request {
                direction,
                amount,
                fee_bps: 0,
                step_limit: STEPS,
                price_limit: range::price_at_tick(self.limit).context("campaign price limit")?,
            },
            SwapTerms { adjustment, maximum_wallet_debit: 200, ..Default::default() },
        ))
    }
}

#[derive(Deserialize)]
struct Round {
    update: Option<[u64; 2]>,
    orders: [Order; 2],
    claim_order: usize,
}

fn reference(root: &Path, seed: u64) -> Result<Value> {
    let support = root.join("tests/support");
    let entry = support.join("finance_extension_campaign.mjs");
    ensure!(
        fs::read(&entry)? == ORACLE.as_bytes()
            && fs::read(support.join("finance_concentrated_reference_math.mjs"))?
                == crate::concentrated_campaign::REFERENCE_MATH.as_bytes(),
        "mixed extension reference source differs from the application"
    );
    let mut process = Command::new("node").arg(entry).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    process.stdin.take().context("missing extension model stdin")?.write_all(seed.to_string().as_bytes())?;
    let output = process.wait_with_output()?;
    ensure!(output.status.success(), "extension campaign model: {}", String::from_utf8_lossy(&output.stderr));
    Ok(serde_json::from_slice(&output.stdout)?)
}

struct CampaignScope<'a> {
    pool: &'a Pool,
    positions: [packed::OutPoint; 2],
    actors: [u8; 4],
}

impl CampaignScope<'_> {
    fn observe(&self, node: &mut Backend, programs: &Programs, trader: &Trader, claims: &[Funding; 2]) -> Result<Value> {
        let restored = observe_ticks(node, programs, self.pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(restored.state == trader.state, "generated extension has a stale signed pool predecessor");
        let state = restored.balances;
        let extension = trader.extension.as_ref().context("missing campaign extension custody")?;
        extension.confirm(node, programs)?;
        let wallets = self.actors.map(|label| {
            let lock = node.owner(label);
            self.pool.key.assets.each_ref().map(|asset| {
                node.live
                    .values()
                    .filter(|(output, data)| {
                        output.lock() == lock && output.type_().to_opt().as_ref() == Some(asset) && data.len() == 16
                    })
                    .map(|(_, data)| u128::from_le_bytes(data.as_ref().try_into().expect("fixed asset balance")))
                    .sum::<u128>()
            })
        });
        let ticks = restored.index.initialized().collect::<std::collections::BTreeMap<_, _>>();
        let mut claimable = Vec::new();
        for point in &self.positions {
            let (output, data) = node.refresh(point)?;
            let script = output.type_().to_opt().context("missing live Position Type")?;
            ensure!(output.lock() == node.owner(self.actors[0]), "Position owner differs from campaign trader");
            let position = PositionCell::read(&programs.position.metadata, &output, &data, &script, script_hash(&self.pool.identity))
                .context("invalid campaign Position")?;
            let (opening, account) = position.fee_state().context("missing campaign Position fee state")?;
            let [lower, upper] = opening.boundaries;
            let bounds = TickRange::new(lower, upper, self.pool.key.spacing).context("invalid campaign Position bounds")?;
            let lower = ticks.get(&lower).context("missing lower Position boundary")?;
            let upper = ticks.get(&upper).context("missing upper Position boundary")?;
            let inside = bounds
                .inside_growth(state.tick, state.growth, lower.growth_outside, upper.growth_outside)
                .context("invalid campaign Position growth")?;
            claimable.push(account.accrue(opening.liquidity, inside, state.growth).context("invalid Position accrual")?.owed);
        }
        let backing = claims.each_ref().map(Funding::backing);
        for asset in 0..2 {
            let inventory = wallets.iter().map(|account| account[asset]).sum::<u128>()
                + backing[asset]
                + extension.balances[asset]
                + state.principal[asset]
                + state.position_fees[asset]
                + state.protocol_fees[asset];
            ensure!(inventory == STOCK, "campaign asset balances do not reconcile");
            ensure!(
                claimable.iter().map(|range| range[asset]).sum::<u128>() <= state.position_fees[asset],
                "campaign Position fees are unbacked"
            );
        }
        let ticks = ticks
            .iter()
            .map(|(tick, state)| json!({"tick":tick,"outside":state.growth_outside.map(|value|value.to_string())}))
            .collect::<Vec<_>>();
        Ok(json!({"price":state.price.to_string(),"tick":state.tick,"liquidity":state.liquidity,"revision":state.revision,
            "principal":state.principal,"lp":state.position_fees,"protocol":state.protocol_fees,"growth":state.growth.map(|value|value.to_string()),
            "orders_wallet":wallets[0],"claim_holder":wallets[1],"authority":wallets[2],"beneficiary":wallets[3],
            "backing":backing,"extension":extension.balances,"claimable":claimable,"ticks":ticks}))
    }
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    policy: &mut Policy,
    participants: Participants<'_>,
    (root, seed, positions): (&Path, u64, [packed::OutPoint; 2]),
) -> Result<Value> {
    let reference = reference(root, seed)?;
    let rounds = reference["rounds"].as_array().context("missing generated extension commands")?;
    let Participants { first, second, governor, beneficiary, mut authority, mut authority_holdings } = participants;
    let [mut a, mut b] = extension::fund_wallet(
        node,
        programs,
        pool,
        &mut first.wallet,
        &mut first.assets,
        (second.key, "range-extension-seed-claim-holder", CLAIM_STOCK + 1000),
        &BUDGET,
    )?;
    let mut claims = [
        Funding::open(node, programs, &pool.key.assets[0], &mut a, second, (CLAIM_STOCK, "a"), &BUDGET)?,
        Funding::open(node, programs, &pool.key.assets[1], &mut b, second, (CLAIM_STOCK, "b"), &BUDGET)?,
    ];
    let scope = CampaignScope { pool, positions, actors: [first.wallet.key, second.key, authority.key, beneficiary.key] };
    let accounts = scope.observe(node, programs, first, &claims)?;
    ensure!(accounts == reference["opening"], "generated extension opening differs from the reference: {accounts}");
    let plan = rounds.iter().map(|row| &row["command"]).collect::<Vec<_>>();
    node.records.push(json!({"case":"range-extension-campaign-opening","status":"matched","seed":reference["seed"],
        "plan":plan,"accounts":accounts}));
    let policy_program = programs.fee_policy.as_ref().context("missing campaign fee policy")?;
    for (index, expected) in rounds.iter().enumerate() {
        let command: Round = serde_json::from_value(expected["command"].clone())?;
        if let Some(rates) = command.update {
            policy.update(node, programs, policy_program, [governor, &mut first.wallet], rates)?;
        }
        let [a, b] = command.orders.map(Order::quote);
        let sold = usize::from(!command.orders[command.claim_order].left);
        let claim_order = if command.claim_order == 0 { ClaimOrder::First } else { ClaimOrder::Second };
        let label = format!("range-extension-campaign-pair-{index:02}");
        let effects = extension_pair::settle_mixed(
            node,
            programs,
            pool,
            first,
            (second.key, &mut claims[sold]),
            claim_order,
            ([a?, b?], Some(&label)),
        )
        .with_context(|| label.clone())?;
        ensure!(effects == expected["effect"], "{label}: signed extension effects differ from the reference: {effects}");
        let accounts = scope.observe(node, programs, first, &claims)?;
        ensure!(accounts == expected["accounts"], "{label}: signed extension accounts differ from the reference: {accounts}");
        node.records.push(json!({"case":"range-extension-campaign-posting","status":"matched","signed_case":label,
            "command":expected["command"],"effect":effects,"accounts":accounts}));
    }
    let vault = first.extension.as_mut().context("missing campaign extension vault")?;
    let withdrawn = vault.manage(node, programs, &mut authority, &mut authority_holdings, [0; 2], &BUDGET)?;
    let treasury =
        collect(node, programs, pool, policy, &mut first.state, Payee { beneficiary, governor, claims: None }, Collection::Final)?;
    let mut redeemed = [0; 2];
    for (side, claim) in claims.iter_mut().enumerate() {
        redeemed[side] = claim.redeem(node, programs, second, &format!("range-extension-campaign-redeem-{side}"), &BUDGET)?;
    }
    let accounts = scope.observe(node, programs, first, &claims)?;
    let closing = json!({"withdrawn":withdrawn["opening"],"collected":treasury["paid"],"redeemed":redeemed,"accounts":accounts});
    ensure!(closing == reference["closing"], "signed extension closure differs from the reference: {closing}");
    node.records.push(json!({"case":"range-extension-campaign-closing","status":"matched","closing":closing}));
    Ok(json!({"seed":reference["seed"],"pairs":rounds.len(),"verified_tick_history":true}))
}
