//! Bind each mixed route path to its quoted pool and wallet Cells.

use super::{Cell, Deployments, PathQuote, Program};
use crate::{
    protocol,
    recipe_builder::{group_entry, RecipeBuilder},
};
use anyhow::{Context, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};
use ckb_types::packed;

pub(super) const ROOT: &str = "mixed-pool-route";
pub(super) const WALLET: &str = "wallet";
pub(super) const STATE: &str = "state";
pub(super) const FIXED_RESULT: &str = "fixed-proceeds";
pub(super) const RANGE_RESULT: &str = "range-proceeds";
const RECEIPT: &str = "receipt";

pub(super) struct PathRoles {
    pub(super) fixed: String,
    pub(super) range: String,
    pub(super) path: String,
    receipt: String,
    payouts: String,
    fixed_first: bool,
}

impl PathRoles {
    pub(super) fn new(index: usize, quote: &PathQuote) -> Self {
        Self {
            fixed: format!("fixed-{index}"),
            range: format!("range-{index}"),
            path: format!("path-{index}"),
            receipt: format!("receipt-{index}"),
            payouts: format!("payouts-{index}"),
            fixed_first: quote.legs[0].tick_root.is_none(),
        }
    }

    pub(super) fn bind_fixed(
        &self,
        recipe: &mut RecipeBuilder<'_>,
        program: &Program,
        pool: &protocol::Pool,
        outputs: &[Cell; 3],
    ) -> Result<()> {
        recipe.action(
            &self.fixed,
            RecipeAction {
                inputs: reserve_ports(),
                outputs: reserve_ports(),
                results: vec![FIXED_RESULT.into()],
                requires: (!self.fixed_first).then(|| RecipeRole::new(&self.range, RANGE_RESULT)).into_iter().collect(),
                entry: Some(group_entry(program, Input, STATE, &pool.controller)?),
                ..Default::default()
            },
            pool.points.iter().cloned(),
            outputs.iter().cloned(),
        )
    }

    pub(super) fn bind_range(&self, recipe: &mut RecipeBuilder<'_>, programs: &Deployments<'_>, cells: RangeCells<'_>) -> Result<()> {
        let RangeCells { inputs, reserves, receipt, payouts } = cells;
        let mut ports = reserve_ports();
        ports.push("payment".into());
        let (successor, _) = reserves.first().context("missing concentrated pool successor")?;
        let pool_type = successor.type_().to_opt().context("concentrated successor has no Type Script")?;
        recipe.action(
            &self.range,
            RecipeAction {
                inputs: ports,
                outputs: reserve_ports(),
                results: vec![RANGE_RESULT.into()],
                requires: self.fixed_first.then(|| RecipeRole::new(&self.fixed, FIXED_RESULT)).into_iter().collect(),
                entry: Some(group_entry(&programs.range.pool, Input, STATE, &pool_type)?),
                ..Default::default()
            },
            inputs.iter().cloned(),
            reserves.iter().cloned(),
        )?;
        let receipt_type = receipt.0.type_().to_opt().context("concentrated receipt has no Type Script")?;
        let receipt_role = RecipeRole::new(&self.receipt, RECEIPT);
        recipe.action(
            &self.receipt,
            RecipeAction {
                outputs: vec![RECEIPT.into()],
                requires: vec![RecipeRole::new(&self.range, STATE)],
                entry: Some(group_entry(&programs.range.swap, Output, RECEIPT, &receipt_type)?),
                ..Default::default()
            },
            [],
            [receipt.clone()],
        )?;
        recipe.action(
            &self.payouts,
            RecipeAction {
                outputs: payouts.iter().map(|(port, _)| (*port).into()).collect(),
                requires: vec![receipt_role.clone()],
                ..Default::default()
            },
            [],
            payouts.iter().map(|(_, cell)| cell.clone()),
        )?;
        recipe.action(
            &self.path,
            RecipeAction {
                results: vec!["settlement".into()],
                children: vec![self.range.clone(), self.receipt.clone(), self.payouts.clone()],
                requires: vec![
                    RecipeRole::new(&self.fixed, FIXED_RESULT),
                    RecipeRole::new(&self.range, RANGE_RESULT),
                    receipt_role,
                    RecipeRole::new(&self.payouts, "payout"),
                ],
                ..Default::default()
            },
            [],
            [],
        )
    }
}

pub(super) struct RangeCells<'a> {
    pub(super) inputs: &'a [packed::OutPoint],
    pub(super) reserves: &'a [Cell],
    pub(super) receipt: &'a Cell,
    pub(super) payouts: &'a [(&'static str, Cell)],
}

fn reserve_ports() -> Vec<String> {
    [STATE, "reserve-a", "reserve-b"].map(str::to_owned).into()
}
