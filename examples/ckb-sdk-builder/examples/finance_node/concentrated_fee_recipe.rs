//! Compose the existing fee, custody and Claim transitions with Recipe.

use super::{extension, extension_claims, fee_vault, submit_signed, Backend, CommitBudget, Program, Programs, TransactionView};
use crate::{concentrated_extension_pair::ClaimOrder, recipe_builder::ComparedCandidate, recipe_draft::Draft};
use anyhow::Result;
use cellscript::protocol_bundle::{
    recipe::{RecipeAction, RecipeRole},
    ProtocolCellLocation::{Input, Output},
};
use ckb_types::packed;

const STATE: &[&str] = &["state", "reserve-a", "reserve-b"];
const CLAIM: &[&str] = &["state", "backing"];
const ASSETS: &[&str] = &["asset-a", "asset-b"];

pub(super) fn commit(
    node: &mut Backend,
    programs: &Programs,
    candidate: ComparedCandidate,
    label: &str,
    budget: &CommitBudget,
) -> Result<Vec<packed::OutPoint>> {
    let installed = programs.all();
    let prepared = candidate.prepare(node, &installed)?;
    let bundle_hash = prepared.report["offline_report"]["bundle_hash"].clone();
    let (signed, signing) = candidate.sign(node, &installed, &prepared)?;
    let (signed, admission) = submit_signed(node, prepared, signed, signing, budget)?;
    let points = node.complete_submitted(&signed, label, admission)?;
    candidate.recipe.record_settlement(node, bundle_hash)?;
    Ok(points)
}

fn change(draft: &mut Draft<'_>, fee_inputs: &[&str]) -> Result<RecipeRole> {
    draft.place("fee", fee_inputs, &["change"], RecipeAction::default())?;
    Ok(RecipeRole::new("fee", "change"))
}

fn state(draft: &mut Draft<'_>, name: &str, program: &Program, ports: &[&str], requires: Vec<RecipeRole>) -> Result<RecipeRole> {
    let entry = draft.entry(program, Input, 0, "state")?;
    draft.place(name, ports, ports, RecipeAction { entry: Some(entry), requires, ..Default::default() })?;
    Ok(RecipeRole::new(name, "state"))
}

fn open_state(draft: &mut Draft<'_>, name: &str, program: &Program, outputs: &[&str], requires: Vec<RecipeRole>) -> Result<()> {
    let entry = draft.entry(program, Output, 0, "state")?;
    draft.place(name, &[], outputs, RecipeAction { entry: Some(entry), requires, ..Default::default() })
}

pub(super) fn policy(node: &Backend, program: &Program, update: bool, reference: TransactionView) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    let (root, fee_inputs) = if update {
        state(&mut draft, "policy", program, &["state"], Vec::new())?;
        ("update-range-fee-policy", &["funding"][..])
    } else {
        draft.place("governor", &["origin"], &[], RecipeAction::default())?;
        open_state(&mut draft, "policy", program, &["state"], Vec::new())?;
        ("open-range-fee-policy", &[][..])
    };
    let change = change(&mut draft, fee_inputs)?;
    draft.finish(root, change)
}

pub(super) fn genesis(
    node: &Backend,
    programs: &Programs,
    custody: Option<&Program>,
    policy: packed::CellDep,
    excluded_claim: Option<packed::OutPoint>,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    draft.place("origin", &["funding"], &[], RecipeAction::default())?;
    open_state(&mut draft, "pool", &programs.pool, STATE, Vec::new())?;
    draft.place("wallet", ASSETS, ASSETS, RecipeAction::default())?;
    if let Some(custody) = custody {
        open_state(&mut draft, "fee-custody", custody, STATE, vec![RecipeRole::new("pool", "state")])?;
    }
    let change = change(&mut draft, &[])?;
    draft.finish_with_dependencies("open-governed-range-pool", change, |deps| {
        deps.filter(|dep| excluded_claim.as_ref() != Some(&dep.out_point())).chain([policy]).collect()
    })
}

pub(super) enum Custody {
    PoolOnly,
    IndependentDeposit,
    Extension,
    ClaimExtension,
}

pub(super) fn swap(
    node: &Backend,
    programs: &Programs,
    custody: Custody,
    policy: packed::CellDep,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    let claim_funded = matches!(custody, Custody::ClaimExtension);
    let mut requires = vec![fee_quote(&mut draft)?];
    if claim_funded {
        requires.push(claim_funding(&mut draft, programs)?);
    }
    let pool = state(&mut draft, "pool", &programs.pool, STATE, requires)?;
    let extension = matches!(custody, Custody::Extension | Custody::ClaimExtension);
    let mut receipt_requires = vec![pool.clone()];
    if extension || matches!(custody, Custody::IndependentDeposit) {
        receipt_requires.push(RecipeRole::new("fee-custody", "state"));
    }
    receipt(&mut draft, programs, receipt_requires)?;
    draft.place(
        "wallet",
        if claim_funded { &[] } else { &["sold-asset", "funding"] },
        if claim_funded { &["rebate"] } else { &["payout", "asset-change"] },
        RecipeAction { requires: vec![RecipeRole::new("receipt", "swap")], ..Default::default() },
    )?;
    match custody {
        Custody::PoolOnly => {}
        Custody::IndependentDeposit => {
            state(&mut draft, "fee-custody", fee_vault::program(programs)?, STATE, vec![pool])?;
        }
        Custody::Extension | Custody::ClaimExtension => {
            state(&mut draft, "fee-custody", extension::vault_program(programs)?, STATE, vec![pool])?;
        }
    }
    let change = change(&mut draft, if claim_funded { &["funding"] } else { &[] })?;
    draft.finish_with_dependencies("settle-governed-range-swap", change, |deps| deps.chain([policy]).collect())
}

fn fee_quote(draft: &mut Draft<'_>) -> Result<RecipeRole> {
    draft.place("fee-quote", &[], &[], RecipeAction { results: vec!["rate".into()], ..Default::default() })?;
    Ok(RecipeRole::new("fee-quote", "rate"))
}

fn claim_funding(draft: &mut Draft<'_>, programs: &Programs) -> Result<RecipeRole> {
    let claims = extension_claims::terms(programs)?.claims;
    let vault = state(draft, "claim-debit", claims, CLAIM, Vec::new())?;
    let entry = draft.entry(claims, Input, 0, "ticket")?;
    draft.place(
        "claim-funding",
        &["ticket"],
        &["payout", "residual"],
        RecipeAction { entry: Some(entry), requires: vec![vault.clone(), RecipeRole::new("receipt", "swap")], ..Default::default() },
    )?;
    Ok(vault)
}

pub(super) fn pair(
    node: &Backend,
    programs: &Programs,
    claim: Option<ClaimOrder>,
    policy: packed::CellDep,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    let rate = fee_quote(&mut draft)?;
    let debit = claim.map(|_| claim_funding(&mut draft, programs)).transpose()?;
    let mut preceding = rate.clone();
    for (index, name) in ["first-leg", "second-leg"].into_iter().enumerate() {
        let mut requires = vec![preceding];
        if index == 1 {
            requires.push(rate.clone());
        }
        if let Some(role) = debit.as_ref().filter(|_| claim.is_some_and(|position| position.index() == index)) {
            requires.push(role.clone());
        }
        draft.place(name, &[], &[], RecipeAction { results: vec!["quote".into()], requires, ..Default::default() })?;
        preceding = RecipeRole::new(name, "quote");
    }
    let pool = state(&mut draft, "pool", &programs.pool, STATE, vec![preceding])?;
    receipt(&mut draft, programs, vec![pool.clone(), RecipeRole::new("fee-custody", "state")])?;
    let paid = || RecipeAction { requires: vec![RecipeRole::new("receipt", "swap")], ..Default::default() };
    let root = if debit.is_some() {
        draft.place("wallet", ASSETS, ASSETS, paid())?;
        draft.place("claim-rebate", &[], &["rebate"], paid())?;
        "settle-mixed-range-extension-pair"
    } else {
        draft.place("first-wallet", ASSETS, ASSETS, paid())?;
        draft.place("second-wallet", ASSETS, ASSETS, paid())?;
        "settle-wallet-range-extension-pair"
    };
    state(&mut draft, "fee-custody", extension::vault_program(programs)?, STATE, vec![pool])?;
    let change = change(&mut draft, &["funding"])?;
    draft.finish_with_dependencies(root, change, |deps| deps.chain([policy]).collect())
}

fn receipt(draft: &mut Draft<'_>, programs: &Programs, requires: Vec<RecipeRole>) -> Result<()> {
    let entry = draft.entry(&programs.swap, Output, 0, "swap")?;
    draft.place("receipt", &[], &["swap"], RecipeAction { entry: Some(entry), requires, ..Default::default() })
}

pub(super) enum CollectionPayout {
    Wallet,
    Claims([u64; 2]),
}

pub(super) fn collect(
    node: &Backend,
    programs: &Programs,
    independent: bool,
    payout: CollectionPayout,
    policy: packed::CellDep,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    let source = if independent { fee_vault::program(programs)? } else { &programs.pool };
    let treasury = state(&mut draft, "treasury", source, STATE, Vec::new())?;
    let settlement = if independent {
        treasury
    } else {
        receipt(&mut draft, programs, vec![treasury])?;
        RecipeRole::new("receipt", "swap")
    };
    draft.place("beneficiary", &["funding"], &[], RecipeAction::default())?;
    match payout {
        CollectionPayout::Wallet => {
            draft.place("payment", &[], ASSETS, RecipeAction { requires: vec![settlement], ..Default::default() })?;
        }
        CollectionPayout::Claims(paid) => {
            let claims = extension_claims::terms(programs)?.claims;
            let mut mints = Vec::new();
            for ((vault, mint), paid) in [("claim-vault-a", "claim-mint-a"), ("claim-vault-b", "claim-mint-b")].into_iter().zip(paid) {
                if paid != 0 {
                    mints.push((mint, state(&mut draft, vault, claims, CLAIM, vec![settlement.clone()])?));
                }
            }
            for (mint, vault) in mints {
                let entry = draft.entry(claims, Output, 0, "ticket")?;
                draft.place(
                    mint,
                    &[],
                    &["ticket"],
                    RecipeAction { entry: Some(entry), requires: vec![vault], ..Default::default() },
                )?;
            }
        }
    }
    let change = change(&mut draft, &[])?;
    draft.finish_with_dependencies("collect-governed-range-fees", change, |deps| deps.chain([policy]).collect())
}

pub(super) fn manage(node: &Backend, programs: &Programs, deposit: bool, reference: TransactionView) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    let custody = state(&mut draft, "extension-vault", extension::vault_program(programs)?, STATE, Vec::new())?;
    draft.place("wallet", ASSETS, ASSETS, RecipeAction { requires: vec![custody], ..Default::default() })?;
    let change = change(&mut draft, &["funding"])?;
    let root = if deposit { "prefund-range-extension-vault" } else { "withdraw-range-extension-vault" };
    draft.finish(root, change)
}

pub(super) enum ClaimOperation {
    Open,
    Deposit,
    Redeem,
}

pub(super) fn claim(
    node: &Backend,
    programs: &Programs,
    operation: ClaimOperation,
    reference: TransactionView,
) -> Result<ComparedCandidate> {
    let mut draft = Draft::new(node, reference);
    let program = extension_claims::terms(programs)?.claims;
    let root = match operation {
        ClaimOperation::Open => {
            draft.place("origin", &["origin"], &[], RecipeAction::default())?;
            open_state(&mut draft, "claim-vault", program, CLAIM, Vec::new())?;
            draft.place("wallet", &["funding"], &["retained"], RecipeAction::default())?;
            "open-range-fee-claim"
        }
        ClaimOperation::Deposit => {
            let backed = state(&mut draft, "claim-vault", program, CLAIM, Vec::new())?;
            let entry = draft.entry(program, Output, 0, "ticket")?;
            draft.place(
                "deposit",
                &["asset"],
                &["ticket", "retained"],
                RecipeAction { entry: Some(entry), requires: vec![backed], ..Default::default() },
            )?;
            "fund-range-fee-claim"
        }
        ClaimOperation::Redeem => {
            let backed = state(&mut draft, "claim-vault", program, CLAIM, Vec::new())?;
            let entry = draft.entry(program, Input, 0, "ticket")?;
            draft.place(
                "redemption",
                &["ticket"],
                &["payout", "residual"],
                RecipeAction { entry: Some(entry), requires: vec![backed], ..Default::default() },
            )?;
            "redeem-range-fee-claim"
        }
    };
    let change = change(&mut draft, if matches!(operation, ClaimOperation::Open) { &[] } else { &["funding"] })?;
    draft.finish(root, change)
}
