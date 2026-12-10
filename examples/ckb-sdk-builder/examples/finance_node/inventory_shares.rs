//! Independent providers contribute stock and accrued fee backing for fungible LP shares.

use super::*;
use cellscript::fixed_cell_builder::fixed_cell_contracts;

pub(super) const INVESTOR: u8 = 0x67;
pub(super) const MINIMUM: u64 = 1000;
pub(super) const UNITS_PER_INITIAL_B: u64 = 1000;

pub(super) struct Programs {
    pub(super) share: Program,
    pub(super) minimum: Program,
}

impl Programs {
    pub(super) fn cell(&self, pool: &packed::Script, lock: packed::Script, amount: u64) -> Result<Cell> {
        let pool_id = pool.calc_script_hash();
        let controller = pool.code_hash();
        let scope = hash([pool_id.as_slice(), controller.as_slice()].concat());
        let data = self.share.data(
            "ShareData",
            &[
                ("amount", u128::from(amount).to_le_bytes().to_vec()),
                ("pool", pool_id.as_slice().to_vec()),
                ("pool_code", controller.as_slice().to_vec()),
            ],
        )?;
        Ok(cell(lock, Some(self.share.script(&scope)), data))
    }
}

pub(super) struct Funding {
    pub(super) founder: packed::OutPoint,
    pub(super) investor_cells: [packed::OutPoint; 3],
    pub(super) transfer: packed::OutPoint,
}

pub(super) struct Movement {
    pub(super) shares: u64,
    pub(super) a_limit: u64,
    pub(super) prior: Option<packed::OutPoint>,
    pub(super) config: Vec<u8>,
    pub(super) successor: Cell,
}

struct ShareQuote {
    supply: u64,
    stock: u64,
    fees: [u128; 2],
}

fn quote(supply: u64, stock: u64, fees: [u128; 2], shares: u64, mint: bool) -> Result<ShareQuote> {
    ensure!(supply >= MINIMUM && stock != 0 && shares != 0, "share quote needs funded inventory and positive units");
    let next = if mint {
        supply.checked_add(shares).context("share supply overflow")?
    } else {
        supply.checked_sub(shares).filter(|&supply| supply >= MINIMUM).context("burn would consume minimum shares")?
    };
    let amount = |balance: u128| {
        let product = balance * u128::from(shares);
        if mint {
            product.div_ceil(supply.into())
        } else {
            product / u128::from(supply)
        }
    };
    Ok(ShareQuote { supply: next, stock: u64::try_from(amount(stock.into()))?, fees: fees.map(amount) })
}

fn supply(program: &Program, data: &[u8]) -> Result<u64> {
    let layouts = fixed_cell_contracts(&program.metadata)?;
    let layout = layouts.get("InventoryShareConfig").context("missing inventory share configuration codec")?;
    let fields = layout.decode_fields(data)?;
    Ok(u64::from_le_bytes((*fields.get("total_shares").context("missing inventory supply")?).try_into()?))
}

fn config_with_supply(program: &Program, data: &[u8], supply: u64) -> Result<Vec<u8>> {
    let layouts = fixed_cell_contracts(&program.metadata)?;
    let layout = layouts.get("InventoryShareConfig").context("missing inventory share configuration codec")?;
    let mut fields =
        layout.decode_fields(data)?.into_iter().map(|(name, bytes)| (name.to_owned(), bytes.to_vec())).collect::<Vec<_>>();
    let field = fields.iter_mut().find(|(name, _)| name == "total_shares").context("missing inventory supply")?;
    field.1 = supply.to_le_bytes().to_vec();
    let fields = fields.iter().map(|(name, bytes)| (name.as_str(), bytes.clone())).collect::<Vec<_>>();
    program.data("InventoryShareConfig", &fields)
}

fn amount(node: &Backend, point: &packed::OutPoint) -> Result<u128> {
    let data = &node.live.get(point).context("missing live share Cell")?.1;
    ensure!(data.len() == 80, "unexpected share layout");
    Ok(u128::from_le_bytes(data[..16].try_into()?))
}

fn shift_amount(program: &Program, tx: &TransactionView, slot: usize, value: u64) -> Result<TransactionView> {
    let mut all = tx.outputs_data().into_iter().map(|bytes| bytes.raw_data()).collect::<Vec<_>>();
    let current = all.get(slot).context("missing share output")?;
    let layouts = fixed_cell_contracts(&program.metadata)?;
    let layout = layouts.get("ShareData").context("missing share codec")?;
    let fields = layout.decode_fields(current)?;
    let data = program.data(
        "ShareData",
        &[
            ("amount", u128::from(value).to_le_bytes().to_vec()),
            ("pool", fields["pool"].to_vec()),
            ("pool_code", fields["pool_code"].to_vec()),
        ],
    )?;
    all[slot] = Bytes::from(data);
    Ok(tx.as_advanced_builder().set_outputs_data(all.into_iter().map(|bytes| bytes.pack()).collect::<Vec<_>>()).build())
}

fn share_candidate(
    node: &Backend,
    programs: &super::Programs,
    asset: &Program,
    pool: &Pool,
    trade: Trade,
    units: u64,
    prior: Option<packed::OutPoint>,
) -> Result<(Candidate, SettlementSuccessor)> {
    let mint = prior.is_none();
    let shared = programs.shares.as_ref().context("missing share program")?;
    let old = &node.live.get(&pool.points[11]).context("missing inventory share configuration")?.1;
    let starting = wallet_balances(node, pool)?;
    let ratio = quote(supply(&programs.controller, old)?, pool.state.inventory_b, [starting[4], starting[5]], units, mint)?;
    ensure!(ratio.stock == trade.specified, "signed stock differs from the pro-rata share quote");
    let mut adjustment = liquidity::adjustment(node, pool, trade)?;
    for (side, fee) in ratio.fees.into_iter().enumerate() {
        if mint {
            adjustment.balances[2 + side] = adjustment.balances[2 + side].checked_sub(fee).context("unfunded fee contribution")?;
            adjustment.balances[4 + side] += fee;
        } else {
            adjustment.balances[2 + side] += fee;
            adjustment.balances[4 + side] = adjustment.balances[4 + side].checked_sub(fee).context("unbacked fee payout")?;
        }
    }
    let owner = node.live.get(&pool.points[3]).context("missing investor wallet")?.0.lock();
    let mut successor = if let Some(input) = &prior {
        let remaining = amount(node, input)?.checked_sub(units.into()).context("share redemption exceeds ownership")?;
        let (spent, _) = node.live.get(input).context("missing spent share")?;
        let mut successor =
            if remaining == 0 { cell(owner, None, vec![]) } else { shared.cell(&pool.identity, owner, u64::try_from(remaining)?)? };
        successor.0 = successor.0.as_builder().capacity(spent.capacity()).build();
        successor
    } else {
        shared.cell(&pool.identity, owner, units)?
    };
    if mint {
        let occupied = successor.0.occupied_capacity(Capacity::bytes(successor.1.len())?)?;
        successor.0 = successor.0.as_builder().capacity(occupied.as_u64()).build();
    }
    let movement = Movement {
        shares: units,
        a_limit: u64::try_from(ratio.fees[0])?,
        prior,
        config: config_with_supply(&programs.controller, old, ratio.supply)?,
        successor,
    };
    let next = (adjustment.curve, adjustment.state, adjustment.fields);
    let tx = build_execution(node, programs, asset, pool, trade, ExtensionAdjustment::None, adjustment, Some(movement))?;
    Ok((tx, next))
}

pub(super) fn exercise(
    node: &mut Backend,
    programs: &super::Programs,
    asset: &Program,
    custody: &Program,
    route: Route,
) -> Result<Vec<[u128; 10]>> {
    use ExtensionAdjustment::{Charge, None, Rebate};
    let prefix = format!("inventory-shares-{}", route.name());
    let installed = programs.installed(asset, custody);
    let shared = programs.shares.as_ref().context("missing share deployment")?;
    let mut pool = genesis_with_permissions(node, programs, asset, custody, true, returns::ALL_RETURNS)?;
    let funding = pool.share_funding.take().context("missing funded providers")?;
    ensure!(amount(node, &funding.founder)? == 89_000, "genesis founder supply did not clear the minimum");
    let mut effects = Vec::new();
    for (label, trade, after) in [
        ("buy", Trade { mode: 10, specified: 10, limit: 180, extension: Charge(8) }, Rebate(1)),
        ("sell", Trade { mode: 2, specified: 5, limit: 73, extension: None }, Charge(1)),
    ] {
        let quote = returns::quote(&pool, trade, after)?;
        let candidate = swap_candidate(node, programs, asset, &pool, trade, after, quote)?;
        let result = (pool.curve, quote.next, quote_fields(quote)?);
        effects.push(confirm(node, &installed, &mut pool, &candidate, result, &format!("{prefix}-{label}"))?);
    }

    for (index, point) in [3, 4, 13].into_iter().zip(funding.investor_cells) {
        pool.points[index] = point;
    }
    let mint = Trade { mode: 20, specified: 43, limit: 47, extension: Charge(3) };
    let (candidate, next) = share_candidate(node, programs, asset, &pool, mint, 45_000, Option::None)?;
    let excess = shift_amount(&shared.share, &candidate.transaction, 14, 45_001)?;
    node.reject_one_of(&excess, &[&programs.controller, &shared.share], &format!("{prefix}-reject-excess-mint"), ASSERTION)?;
    let dilute = redirect(&candidate.transaction, 5, 3, asset)?;
    node.reject(&dilute, &programs.controller, &format!("{prefix}-reject-fee-dilution"), ASSERTION)?;
    effects.push(confirm(node, &installed, &mut pool, &candidate, next, &format!("{prefix}-mint"))?);
    let issued = pool.last_extra.clone().context("missing confirmed share mint")?;
    ensure!(amount(node, &issued)? == 45_000, "minted supply differs from the signed issue");

    let tx = node.build(
        &[issued, funding.transfer],
        vec![
            shared.cell(&pool.identity, node.owner(INVESTOR), 40_000)?,
            shared.cell(&pool.identity, node.owner(TRADER), 5_000)?,
            cell(node.owner(INVESTOR), Option::None, vec![]),
        ],
        2,
        vec![],
    )?;
    let excess = shift_amount(&shared.share, &tx, 1, 5_001)?;
    node.reject(&excess, &shared.share, &format!("{prefix}-reject-transfer-inflation"), ASSERTION)?;
    let split = submit_checked_with_budget(node, &installed, &tx, &format!("{prefix}-transfer"), &BUDGET)?;
    ensure!(amount(node, &split[0])? == 40_000 && amount(node, &split[1])? == 5_000, "share transfer did not conserve supply");
    let share_capacity = node.live.get(&split[0]).context("missing transferable share")?.0.capacity();

    let redeem = Trade { mode: 21, specified: 37, limit: 40, extension: Rebate(3) };
    let (candidate, next) = share_candidate(node, programs, asset, &pool, redeem, 40_000, Some(split[0].clone()))?;
    let unbacked = redirect(&candidate.transaction, 1, 3, asset)?;
    node.reject(&unbacked, &programs.controller, &format!("{prefix}-reject-sold-backing-withdrawal"), ASSERTION)?;
    effects.push(confirm(node, &installed, &mut pool, &candidate, next, &format!("{prefix}-redeem"))?);
    let refund = pool.last_extra.context("missing full-burn refund")?;
    let (output, data) = node.live.get(&refund).context("full-burn refund did not commit")?;
    ensure!(
        output.type_().is_none() && output.lock() == node.owner(INVESTOR) && output.capacity() == share_capacity && data.is_empty(),
        "completed share redemption failed to refund storage capacity"
    );
    ensure!(effects.last() == Some(&[135, 91, 199, 193, 5, 2, 1, 0, 11, 1]), "shared inventory ledger differs from the reference");
    Ok(effects)
}
