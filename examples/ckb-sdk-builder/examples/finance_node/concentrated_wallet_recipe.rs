//! Project funded genesis and ordered wallet settlements onto their signed Cells.

use super::{Backend, Programs, TransactionView};
use crate::{recipe_builder::ComparedCandidate, recipe_draft::Draft};
use anyhow::{ensure, Result};
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};

const POOL: &[&str] = &["state", "reserve-a", "reserve-b"];
const ASSETS: &[&str] = &["asset-a", "asset-b"];

pub(super) enum WalletFunding {
    SelfFunded,
    Sponsored(usize),
}

pub(super) fn settle(
    node: &Backend,
    programs: &Programs,
    operations: &[&str],
    funding: WalletFunding,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    ensure!(!operations.is_empty(), "ordered wallet Recipe needs at least one operation");
    let mut draft = Draft::new(node, reference);
    let mut preceding = None;
    for (index, operation) in operations.iter().enumerate() {
        let name = format!("operation-{index:02}-{operation}");
        draft.place(
            &name,
            &[],
            &[],
            RecipeAction { requires: preceding.into_iter().collect(), results: vec!["posting".into()], ..Default::default() },
        )?;
        preceding = Some(RecipeRole::new(name, "posting"));
    }

    let pool = draft.entry(&programs.pool, Input, 0, "state")?;
    draft.place(
        "pool",
        POOL,
        POOL,
        RecipeAction { entry: Some(pool), requires: preceding.into_iter().collect(), ..Default::default() },
    )?;
    let receipt = draft.entry(&programs.swap, Output, 0, "receipt")?;
    draft.place(
        "receipt",
        &[],
        &["receipt"],
        RecipeAction { entry: Some(receipt), requires: vec![RecipeRole::new("pool", "state")], ..Default::default() },
    )?;
    let (wallets, fee_inputs) = match funding {
        WalletFunding::SelfFunded => (1, &[][..]),
        WalletFunding::Sponsored(wallets) => (wallets, &["funding"][..]),
    };
    for wallet in 0..wallets {
        draft.place(
            &format!("wallet-{wallet}"),
            ASSETS,
            ASSETS,
            RecipeAction { requires: vec![RecipeRole::new("receipt", "receipt")], ..Default::default() },
        )?;
    }
    draft.place("fee", fee_inputs, &["change"], RecipeAction::default())?;
    draft.finish("settle-ordered-wallets", RecipeRole::new("fee", "change"))
}

pub(super) fn settle_two_pools(node: &Backend, programs: &Programs, reference: TransactionView) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    for (pool, receipt, wallet) in
        [("first-pool", "first-receipt", "first-wallet"), ("second-pool", "second-receipt", "second-wallet")]
    {
        let pool_entry = draft.entry(&programs.pool, Input, 0, "state")?;
        draft.place(pool, POOL, POOL, RecipeAction { entry: Some(pool_entry), ..Default::default() })?;
        let receipt_entry = draft.entry(&programs.swap, Output, 0, "receipt")?;
        draft.place(
            receipt,
            &[],
            &["receipt"],
            RecipeAction { entry: Some(receipt_entry), requires: vec![RecipeRole::new(pool, "state")], ..Default::default() },
        )?;
        draft.place(
            wallet,
            &["sold-asset"],
            &["payout", "residual"],
            RecipeAction { requires: vec![RecipeRole::new(receipt, "receipt")], ..Default::default() },
        )?;
    }
    draft.place("fee", &["funding"], &["change"], RecipeAction::default())?;
    draft.finish("settle-wallet-across-two-pools", RecipeRole::new("fee", "change"))
}

pub(super) fn funded_genesis(node: &Backend, programs: &Programs, reference: TransactionView) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    draft.place("origin", &["funding"], &[], RecipeAction::default())?;
    let pool = draft.entry(&programs.pool, Output, 0, "state")?;
    draft.place("pool", &[], POOL, RecipeAction { entry: Some(pool), ..Default::default() })?;
    let position = draft.entry(&programs.position, Output, 0, "position")?;
    draft.place(
        "position",
        &[],
        &["position"],
        RecipeAction { entry: Some(position), requires: vec![RecipeRole::new("pool", "state")], ..Default::default() },
    )?;
    draft.place(
        "wallet",
        ASSETS,
        &["asset-a", "asset-b", "change"],
        RecipeAction { requires: vec![RecipeRole::new("position", "position")], ..Default::default() },
    )?;
    draft.finish("funded-pool-genesis", RecipeRole::new("wallet", "change"))
}
