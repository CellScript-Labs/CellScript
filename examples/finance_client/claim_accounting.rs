//! Off-chain inventory and supply estimates for one-to-one backed claims.

use ckb_types::{packed::OutPoint, prelude::*};
use std::collections::{BTreeMap, BTreeSet};

pub type ScriptHash = [u8; 32];
pub const MAX_OPERATIONS: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Asset {
    NativeCkb,
    Typed(ScriptHash),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClaimId {
    pub network: [u8; 32],
    pub custody: ScriptHash,
    pub asset: Asset,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VaultBalances {
    pub assets: u128,
    pub claim_backing: u128,
    pub pool_principal: u128,
    pub lp_fees: u128,
    pub protocol_fees: u128,
    pub extension_fees: u128,
    pub refunds: u128,
}

impl VaultBalances {
    pub fn unallocated(self) -> Option<u128> {
        [self.claim_backing, self.pool_principal, self.lp_fees, self.protocol_fees, self.extension_fees, self.refunds]
            .into_iter()
            .try_fold(self.assets, u128::checked_sub)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vault {
    pub claim: ClaimId,
    pub balances: VaultBalances,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holding {
    pub owner: ScriptHash,
    pub claim: ClaimId,
    pub amount: u128,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimFragment {
    pub out_point: OutPoint,
    pub holding: Holding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalletAsset {
    pub network: [u8; 32],
    pub owner: ScriptHash,
    pub asset: Asset,
    pub amount: u128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Deposit,
    Transfer { recipient: ScriptHash },
    SettleIntoPrincipal,
    Redeem,
    RedeemTo { recipient: ScriptHash },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Operation {
    pub owner: ScriptHash,
    pub claim: ClaimId,
    pub amount: u128,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepError {
    UnknownVault,
    ZeroAmount,
    InsufficientWallet,
    InsufficientClaim,
    Arithmetic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimError {
    OperationCount(usize),
    DuplicateVault,
    UnfundedVault,
    DuplicateHolding,
    DuplicateFragment,
    DuplicateWallet,
    HoldingWithoutVault,
    SupplyMismatch,
    Arithmetic,
    Step { index: usize, cause: StepError },
    ClosingSnapshotMismatch,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    pub operation: Operation,
    pub before: VaultBalances,
    pub after: VaultBalances,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    vaults: BTreeMap<ClaimId, VaultBalances>,
    claims: BTreeMap<(ClaimId, ScriptHash), u128>,
    wallets: BTreeMap<([u8; 32], Asset, ScriptHash), u128>,
    pub steps: Vec<Transition>,
}

impl Estimate {
    pub fn vaults(&self) -> impl Iterator<Item = Vault> + '_ {
        self.vaults.iter().map(|(&claim, &balances)| Vault { claim, balances })
    }

    pub fn holdings(&self) -> impl Iterator<Item = Holding> + '_ {
        self.claims.iter().map(|(&(claim, owner), &amount)| Holding { owner, claim, amount })
    }

    pub fn wallets(&self) -> impl Iterator<Item = WalletAsset> + '_ {
        self.wallets.iter().map(|(&(network, asset, owner), &amount)| WalletAsset { network, owner, asset, amount })
    }

    /// Compare a closing snapshot for the same set of wallets and vaults.
    pub fn reconcile(&self, vaults: &[Vault], holdings: &[Holding], wallets: &[WalletAsset]) -> Result<(), ClaimError> {
        let observed = Self::opening(vaults, holdings, wallets)?;
        if observed.vaults == self.vaults && observed.claims == self.claims && observed.wallets == self.wallets {
            Ok(())
        } else {
            Err(ClaimError::ClosingSnapshotMismatch)
        }
    }

    fn opening(vaults: &[Vault], holdings: &[Holding], wallets: &[WalletAsset]) -> Result<Self, ClaimError> {
        let mut state = Self { vaults: BTreeMap::new(), claims: BTreeMap::new(), wallets: BTreeMap::new(), steps: Vec::new() };
        for &Vault { claim, balances } in vaults {
            if balances.unallocated().is_none() {
                return Err(ClaimError::UnfundedVault);
            }
            if state.vaults.insert(claim, balances).is_some() {
                return Err(ClaimError::DuplicateVault);
            }
        }
        let mut supply = BTreeMap::<ClaimId, u128>::new();
        for &Holding { owner, claim, amount } in holdings {
            if !state.vaults.contains_key(&claim) {
                return Err(ClaimError::HoldingWithoutVault);
            }
            if state.claims.insert((claim, owner), amount).is_some() {
                return Err(ClaimError::DuplicateHolding);
            }
            let total = supply.entry(claim).or_default();
            *total = total.checked_add(amount).ok_or(ClaimError::Arithmetic)?;
        }
        if state.vaults.iter().any(|(claim, balances)| supply.get(claim).copied().unwrap_or(0) != balances.claim_backing) {
            return Err(ClaimError::SupplyMismatch);
        }
        for &WalletAsset { network, owner, asset, amount } in wallets {
            if state.wallets.insert((network, asset, owner), amount).is_some() {
                return Err(ClaimError::DuplicateWallet);
            }
        }
        state.claims.retain(|_, amount| *amount != 0);
        state.wallets.retain(|_, amount| *amount != 0);
        Ok(state)
    }

    fn apply(&mut self, operation: Operation) -> Result<(), StepError> {
        let Operation { owner, claim, amount, action } = operation;
        if amount == 0 {
            return Err(StepError::ZeroAmount);
        }
        let vault = self.vaults.get_mut(&claim).ok_or(StepError::UnknownVault)?;
        let before = *vault;
        let holding = (claim, owner);
        let wallet = (claim.network, claim.asset, owner);
        match action {
            Action::Deposit => {
                debit(&mut self.wallets, wallet, amount).ok_or(StepError::InsufficientWallet)?;
                credit(&mut self.claims, holding, amount)?;
                vault.assets = add(vault.assets, amount)?;
                vault.claim_backing = add(vault.claim_backing, amount)?;
            }
            Action::Transfer { recipient } => {
                debit(&mut self.claims, holding, amount).ok_or(StepError::InsufficientClaim)?;
                credit(&mut self.claims, (claim, recipient), amount)?;
            }
            Action::SettleIntoPrincipal => {
                debit(&mut self.claims, holding, amount).ok_or(StepError::InsufficientClaim)?;
                vault.claim_backing -= amount;
                vault.pool_principal = add(vault.pool_principal, amount)?;
            }
            Action::Redeem | Action::RedeemTo { .. } => {
                let recipient = match action {
                    Action::RedeemTo { recipient } => recipient,
                    _ => owner,
                };
                debit(&mut self.claims, holding, amount).ok_or(StepError::InsufficientClaim)?;
                vault.claim_backing -= amount;
                vault.assets -= amount;
                credit(&mut self.wallets, (claim.network, claim.asset, recipient), amount)?;
            }
        }
        self.steps.push(Transition { operation, before, after: *vault });
        Ok(())
    }
}

/// Aggregate separate observed Cells for a claim holder into one balance row.
pub fn sum_fragments(fragments: &[ClaimFragment]) -> Result<Vec<Holding>, ClaimError> {
    let mut seen = BTreeSet::new();
    let mut holdings = BTreeMap::<(ClaimId, ScriptHash), u128>::new();
    for fragment in fragments {
        let Holding { owner, claim, amount } = fragment.holding;
        if !seen.insert((claim.network, fragment.out_point.as_slice())) {
            return Err(ClaimError::DuplicateFragment);
        }
        let total = holdings.entry((claim, owner)).or_default();
        *total = total.checked_add(amount).ok_or(ClaimError::Arithmetic)?;
    }
    Ok(holdings.into_iter().map(|((claim, owner), amount)| Holding { owner, claim, amount }).collect())
}

fn add(left: u128, right: u128) -> Result<u128, StepError> {
    left.checked_add(right).ok_or(StepError::Arithmetic)
}

fn credit<K: Ord>(balances: &mut BTreeMap<K, u128>, key: K, amount: u128) -> Result<(), StepError> {
    let balance = balances.entry(key).or_default();
    *balance = add(*balance, amount)?;
    Ok(())
}

fn debit<K: Ord>(balances: &mut BTreeMap<K, u128>, key: K, amount: u128) -> Option<()> {
    let left = balances.get(&key)?.checked_sub(amount)?;
    if left == 0 {
        balances.remove(&key);
    } else {
        balances.insert(key, left);
    }
    Some(())
}

pub fn estimate(
    vaults: &[Vault],
    holdings: &[Holding],
    wallets: &[WalletAsset],
    operations: &[Operation],
) -> Result<Estimate, ClaimError> {
    if !(1..=MAX_OPERATIONS).contains(&operations.len()) {
        return Err(ClaimError::OperationCount(operations.len()));
    }
    let mut state = Estimate::opening(vaults, holdings, wallets)?;
    for (index, &operation) in operations.iter().enumerate() {
        state.apply(operation).map_err(|cause| ClaimError::Step { index, cause })?;
    }
    Ok(state)
}
