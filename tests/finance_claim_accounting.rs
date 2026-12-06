#[path = "../examples/finance_client/claim_accounting.rs"]
mod claim_accounting;

use claim_accounting::{
    estimate, Action, Asset, ClaimError, ClaimId, Holding, Operation, StepError, Vault, VaultBalances, WalletAsset,
};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const CHAIN: [u8; 32] = [1; 32];
const ALICE: [u8; 32] = [2; 32];
const BOB: [u8; 32] = [3; 32];
const NATIVE: ClaimId = ClaimId { network: CHAIN, asset: Asset::NativeCkb, custody: [4; 32] };
const TOKEN: ClaimId = ClaimId { network: CHAIN, asset: Asset::Typed([5; 32]), custody: [6; 32] };

fn wallet(owner: [u8; 32], claim: ClaimId, amount: u128) -> WalletAsset {
    WalletAsset { network: claim.network, owner, asset: claim.asset, amount }
}

fn operation(claim: ClaimId, owner: [u8; 32], action: Action, amount: u128) -> Operation {
    Operation { owner, claim, amount, action }
}

#[derive(Deserialize)]
struct Reference {
    transitions: Vec<[String; 3]>,
    claims: Vec<(u8, u8, String)>,
    wallets: Vec<(u8, u8, String)>,
}

fn reference(vaults: &[Vault], wallets: &[WalletAsset], operations: &[Operation]) -> Reference {
    let asset_id = |asset| u8::from(asset != Asset::NativeCkb);
    let requests = operations
        .iter()
        .map(|op| {
            let (action, receiver) = match op.action {
                Action::Deposit => ("deposit", 0),
                Action::Transfer { recipient } => ("transfer", recipient[0]),
                Action::SettleIntoPrincipal => ("settle", 0),
                Action::Redeem => ("redeem", 0),
                Action::RedeemTo { recipient } => ("redeem_to", recipient[0]),
            };
            json!([op.claim.custody[0], op.owner[0], action, op.amount.to_string(), receiver])
        })
        .collect::<Vec<_>>();
    let vaults = vaults
        .iter()
        .map(|vault| {
            let accounts = vault.balances;
            let fees = accounts.lp_fees + accounts.protocol_fees + accounts.extension_fees + accounts.refunds;
            json!([
                vault.claim.custody[0],
                asset_id(vault.claim.asset),
                accounts.assets.to_string(),
                accounts.pool_principal.to_string(),
                fees.to_string(),
                accounts.claim_backing.to_string()
            ])
        })
        .collect::<Vec<_>>();
    let wallets =
        wallets.iter().map(|entry| json!([asset_id(entry.asset), entry.owner[0], entry.amount.to_string()])).collect::<Vec<_>>();
    let input = json!({ "vaults": vaults, "wallets": wallets, "claims": [], "operations": requests });
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/finance_claim_model.mjs");
    let mut node = Command::new("node").arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    node.stdin.take().unwrap().write_all(&serde_json::to_vec(&input).unwrap()).unwrap();
    let output = node.wait_with_output().unwrap();
    assert!(output.status.success());
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn two_assets_and_two_holders_match_independent_inventory_journal() {
    let native = VaultBalances { assets: 1000, pool_principal: 700, lp_fees: 13, protocol_fees: 4, refunds: 10, ..Default::default() };
    let token = VaultBalances { assets: 4000, pool_principal: 2000, protocol_fees: 90, extension_fees: 12, ..Default::default() };
    let vaults = [Vault { claim: NATIVE, balances: native }, Vault { claim: TOKEN, balances: token }];
    let wallets = [wallet(ALICE, NATIVE, 90), wallet(BOB, TOKEN, 800)];
    let operations = [
        operation(NATIVE, ALICE, Action::Deposit, 90),
        operation(NATIVE, ALICE, Action::Transfer { recipient: BOB }, 35),
        operation(TOKEN, BOB, Action::Deposit, 400),
        operation(TOKEN, BOB, Action::Transfer { recipient: ALICE }, 125),
        operation(TOKEN, ALICE, Action::SettleIntoPrincipal, 100),
        operation(NATIVE, BOB, Action::Redeem, 20),
        operation(TOKEN, ALICE, Action::RedeemTo { recipient: BOB }, 25),
        operation(NATIVE, ALICE, Action::SettleIntoPrincipal, 30),
    ];
    let expected = reference(&vaults, &wallets, &operations);
    let actual = estimate(&vaults, &[], &wallets, &operations).unwrap();
    assert_eq!(
        actual
            .steps
            .iter()
            .map(|step| [step.after.assets, step.after.pool_principal, step.after.claim_backing].map(|item| item.to_string()))
            .collect::<Vec<_>>(),
        expected.transitions
    );
    let closing_vaults = actual.vaults().collect::<Vec<_>>();
    let expected_claims = expected
        .claims
        .into_iter()
        .map(|(id, owner, amount)| Holding {
            owner: [owner; 32],
            claim: if id == NATIVE.custody[0] { NATIVE } else { TOKEN },
            amount: amount.parse().unwrap(),
        })
        .collect::<Vec<_>>();
    let expected_wallets = expected
        .wallets
        .into_iter()
        .map(|(asset, owner, amount)| wallet([owner; 32], if asset == 0 { NATIVE } else { TOKEN }, amount.parse().unwrap()))
        .collect::<Vec<_>>();
    actual.reconcile(&closing_vaults, &expected_claims, &expected_wallets).unwrap();
    assert_eq!(actual.holdings().map(|record| record.amount).sum::<u128>(), 315);
    assert_eq!(actual.wallets().find(|record| record.owner == ALICE && record.asset == Asset::NativeCkb), None);
    assert_eq!(closing_vaults[0].balances.pool_principal, 730);
    assert_eq!(closing_vaults[1].balances.pool_principal, 2100);
    assert_eq!(closing_vaults[0].balances.lp_fees, native.lp_fees);
    assert_eq!(closing_vaults[0].balances.unallocated(), native.unallocated());
    assert_eq!(closing_vaults[1].balances.unallocated(), token.unallocated());
}

#[test]
fn principal_and_claim_backing_cannot_spend_the_same_inventory() {
    let mut vault =
        Vault { claim: NATIVE, balances: VaultBalances { assets: 100, pool_principal: 90, claim_backing: 20, ..Default::default() } };
    let initial = Holding { owner: ALICE, claim: NATIVE, amount: 20 };
    let redeem = operation(NATIVE, ALICE, Action::Redeem, 20);
    assert_eq!(estimate(&[vault], &[initial], &[], &[redeem]), Err(ClaimError::UnfundedVault));
    vault.balances.assets = 110;
    assert_eq!(estimate(&[vault], &[], &[], &[redeem]), Err(ClaimError::SupplyMismatch));
    let settle = operation(NATIVE, ALICE, Action::SettleIntoPrincipal, 20);
    assert_eq!(
        estimate(&[vault], &[initial], &[], &[settle, redeem]),
        Err(ClaimError::Step { index: 1, cause: StepError::InsufficientClaim })
    );
    let paid = estimate(&[vault], &[initial], &[], &[redeem]).unwrap();
    let mut fabricated = paid.vaults().collect::<Vec<_>>();
    fabricated[0].balances.assets += 20;
    assert_eq!(paid.reconcile(&fabricated, &[], &paid.wallets().collect::<Vec<_>>()), Err(ClaimError::ClosingSnapshotMismatch));
}

#[test]
fn matching_assets_stay_distinct_across_custodies_chains_and_wallets() {
    let other_custody = ClaimId { custody: [9; 32], ..TOKEN };
    let other_chain = ClaimId { network: [10; 32], ..TOKEN };
    let mut vaults = [TOKEN, other_custody, other_chain].map(|claim| Vault { claim, balances: VaultBalances::default() });
    vaults[0].balances.assets = 20;
    vaults[0].balances.claim_backing = 20;
    let claims = [Holding { owner: ALICE, claim: TOKEN, amount: 20 }];
    let wallets = [wallet(ALICE, TOKEN, 55)];
    let error = |cause| Err(ClaimError::Step { index: 0, cause });
    let redeem = operation(other_custody, ALICE, Action::Redeem, 1);
    assert_eq!(estimate(&vaults, &claims, &wallets, &[redeem]), error(StepError::InsufficientClaim));
    let redeem = operation(TOKEN, BOB, Action::Redeem, 1);
    assert_eq!(estimate(&vaults, &claims, &wallets, &[redeem]), error(StepError::InsufficientClaim));
    let deposit = operation(other_chain, ALICE, Action::Deposit, 5);
    assert_eq!(estimate(&vaults, &claims, &wallets, &[deposit]), error(StepError::InsufficientWallet));
}

#[test]
fn distinct_observed_fragments_merge_without_counting_an_outpoint_twice() {
    use ckb_types::{packed::OutPoint, prelude::*};
    use claim_accounting::{sum_fragments, ClaimFragment};

    let a =
        ClaimFragment { out_point: OutPoint::new([80; 32].pack(), 0), holding: Holding { owner: ALICE, claim: TOKEN, amount: 45 } };
    let b =
        ClaimFragment { out_point: OutPoint::new([80; 32].pack(), 1), holding: Holding { owner: ALICE, claim: TOKEN, amount: 55 } };
    let balances = sum_fragments(&[a.clone(), b]).unwrap();
    assert_eq!(balances, [Holding { owner: ALICE, claim: TOKEN, amount: 100 }]);
    assert_eq!(sum_fragments(&[a.clone(), a]), Err(ClaimError::DuplicateFragment));

    let vault = Vault { claim: TOKEN, balances: VaultBalances { assets: 100, claim_backing: 100, ..Default::default() } };
    let redemption = operation(TOKEN, ALICE, Action::Redeem, 100);
    let expected = estimate(&[vault], &balances, &[], &[redemption]).unwrap();
    assert_eq!(expected.holdings().count(), 0);
    assert_eq!(expected.wallets().next().unwrap().amount, 100);
}
