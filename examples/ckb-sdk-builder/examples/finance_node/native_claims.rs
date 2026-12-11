use super::*;
use crate::{claim_accounting::Asset, claim_cells::NativeClaimCells, native_capacity::measure};

const CKB: u64 = 100_000_000;

pub(super) struct NativeVault {
    layout: NativeClaimCells,
    pub(super) point: packed::OutPoint,
    pub(super) supply: u64,
    pub(super) revision: u64,
}

impl NativeVault {
    pub(super) fn state(&self, programs: &Programs, supply: u64, revision: u64) -> Result<Cell> {
        let output = self.layout.vault_output(supply.into()).context("native vault shape or amount")?;
        let data = programs.claims.data("ClaimVault", &self.layout.vault_fields(supply.into(), revision))?;
        Ok((output, data.into()))
    }

    pub(super) fn ticket(&self, node: &Backend, programs: &Programs, owner: u8, amount: u128) -> Result<Cell> {
        let data = programs.claims.data("ClaimData", &[("amount", amount.to_le_bytes().to_vec())])?;
        let mut ticket = cell(node.owner(owner), Some(self.layout.claim_type.clone()), data);
        let occupied = measured(&ticket)?.occupied;
        set_capacity(&mut ticket, occupied);
        Ok(ticket)
    }

    pub(super) fn continue_at(&mut self, node: &mut Backend, point: &packed::OutPoint, supply: u64) -> Result<()> {
        self.point = point.clone();
        self.revision += 1;
        self.supply = supply;
        let state = node.refresh(point)?;
        let capacity = measured(&state)?;
        ensure!(capacity.available == supply, "vault tradable capacity differs from claim supply");
        let declared = u128::from_le_bytes(state.1[64..80].try_into()?);
        let revision = u64::from_le_bytes(state.1[80..88].try_into()?);
        ensure!(declared == u128::from(supply) && revision == self.revision, "vault declaration differs from observed state");
        Ok(())
    }
}

pub(super) fn measured(cell: &Cell) -> Result<crate::native_capacity::CapacityAmounts> {
    measure(&cell.0, cell.1.len()).map_err(|error| anyhow::anyhow!("native claim capacity: {error:?}"))
}

pub(super) fn set_capacity(cell: &mut Cell, capacity: u64) {
    cell.0 = cell.0.clone().as_builder().capacity(capacity).build();
}

pub(super) fn fund_payment_storage(node: &mut Backend, holder: &mut Wallet, storage: u64) -> Result<packed::OutPoint> {
    let mut sponsor = cell(node.owner(holder.key), None, vec![]);
    set_capacity(&mut sponsor, storage);
    let funding_tx = node.build(&[holder.funding()?], vec![sponsor, cell(node.owner(holder.key), None, vec![])], 1, vec![])?;
    Ok(node.commit(&node.sign(&funding_tx)?, "prepare-native-claim-payment-storage")?[0].clone())
}

pub(super) fn redeem(
    node: &mut Backend,
    programs: &Programs,
    vault: &mut NativeVault,
    holder: &mut Wallet,
    recipient: u8,
    claim: &packed::OutPoint,
    removed: u64,
) -> Result<(Vec<packed::OutPoint>, u64)> {
    let mut payout = cell(node.owner(recipient), None, vec![]);
    let storage = measured(&payout)?.occupied;
    let sponsor = fund_payment_storage(node, holder, storage)?;
    set_capacity(&mut payout, storage.checked_add(removed).context("native claim payout overflow")?);
    let residual = value(node, claim)?.checked_sub(u128::from(removed)).context("native claim is too small")?;
    let mut change =
        if residual > 0 { vault.ticket(node, programs, holder.key, residual)? } else { cell(node.owner(holder.key), None, vec![]) };
    let claim_capacity = measured(&node.refresh(claim)?)?.total;
    set_capacity(&mut change, claim_capacity);
    let supply = vault.supply.checked_sub(removed).context("native vault is too small")?;
    let outputs = [vault.state(programs, supply, vault.revision + 1)?, payout, change];
    let inputs = [vault.point.clone(), claim.clone(), sponsor];
    let label = if residual > 0 { "partially-redeem-native-claim" } else { "close-native-claim-and-refund-storage" };
    let points = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: ClaimOperation::Redeem(Backing::Native), inputs: &inputs, outputs: &outputs }],
        &[holder.funding()?],
        cell(node.owner(holder.key), None, vec![]),
        label,
    )?;
    vault.continue_at(node, &points[0], supply)?;
    let paid = node.refresh(&points[1])?;
    let refund = node.refresh(&points[2])?;
    ensure!(paid.0.lock() == node.owner(recipient) && measured(&paid)?.available == removed, "incorrect confirmed native payout");
    ensure!(
        refund.0.lock() == node.owner(holder.key) && measured(&refund)?.total == claim_capacity,
        "incorrect confirmed claim capacity refund"
    );
    if residual > 0 {
        ensure!(value(node, &points[2])? == residual, "incorrect confirmed claim change");
    } else {
        ensure!(refund.0.type_().is_none() && refund.1.is_empty(), "closed native claim still has a typed output");
    }
    Ok((points, claim_capacity))
}

pub(super) fn issue(
    node: &mut Backend,
    programs: &Programs,
    holder: &mut Wallet,
    origin: packed::OutPoint,
    added: u64,
) -> Result<(NativeVault, packed::OutPoint)> {
    let layout = programs.deployment(node.network_domain).open_native(&origin, 0).context("native class identity")?;
    let mut vault = NativeVault { layout, point: origin.clone(), supply: 0, revision: 0 };
    let outputs = [vault.state(programs, 0, 0)?];
    let opened = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: ClaimOperation::Open(Backing::Native), inputs: &[origin], outputs: &outputs }],
        &[],
        cell(node.owner(holder.key), None, vec![]),
        "open-native-claim-vault",
    )?;
    vault.point = opened[0].clone();

    let ticket = vault.ticket(node, programs, holder.key, added.into())?;
    let proposed = measured(&node.refresh(&opened[1])?)?.total;
    let residual = proposed.checked_sub(added + measured(&ticket)?.total).context("native deposit funding")?;
    let mut change = cell(node.owner(holder.key), None, vec![]);
    set_capacity(&mut change, residual);
    let outputs = [vault.state(programs, added, 1)?, ticket, change];
    let inputs = [vault.point.clone(), opened[1].clone()];
    let minted = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: ClaimOperation::Mint(Backing::Native), inputs: &inputs, outputs: &outputs }],
        &[holder.funding()?],
        cell(node.owner(holder.key), None, vec![]),
        "deposit-native-ckb-and-issue-claims",
    )?;
    vault.continue_at(node, &minted[0], added)?;
    Ok((vault, minted[1].clone()))
}

pub(super) fn run(node: &mut Backend, programs: &Programs, alice: &mut Wallet, bob: &mut Wallet) -> Result<()> {
    let [alice_key, bob_key] = [alice.key, bob.key];
    let origin = alice.funding()?;
    let added = 600 * CKB;
    let (mut vault, minted) = issue(node, programs, alice, origin, added)?;
    let occupied = measured(&node.refresh(&vault.point)?)?.occupied;
    let outputs =
        [vault.ticket(node, programs, alice.key, (400 * CKB).into())?, vault.ticket(node, programs, bob.key, (200 * CKB).into())?];
    let split = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: ClaimOperation::Transfer, inputs: &[minted], outputs: &outputs }],
        &[alice.funding()?],
        cell(node.owner(alice.key), None, vec![]),
        "transfer-native-claim-to-a-second-holder",
    )?;
    let (first, _) = redeem(node, programs, &mut vault, bob, alice_key, &split[1], 125 * CKB)?;
    let (second, refunded) = redeem(node, programs, &mut vault, bob, bob_key, &first[2], 75 * CKB)?;
    let (last, _) = redeem(node, programs, &mut vault, alice, alice_key, &split[0], 400 * CKB)?;
    ensure!(measured(&node.refresh(&vault.point)?)?.total == occupied, "zero-supply vault retains incorrect storage");

    let asset = vault.layout.identity();
    let [alice_hash, bob_hash] = [alice.key, bob.key].map(|key| hash(&node.owner(key)));
    let wallet = |owner, amount| WalletAsset { network: asset.network, asset: Asset::NativeCkb, owner, amount };
    let state = Vault { claim: asset, balances: VaultBalances::default() };
    let operations = [
        Operation { claim: asset, owner: alice_hash, amount: added.into(), action: Action::Deposit },
        Operation { claim: asset, owner: alice_hash, amount: (200 * CKB).into(), action: Action::Transfer { recipient: bob_hash } },
        Operation { claim: asset, owner: bob_hash, amount: (125 * CKB).into(), action: Action::RedeemTo { recipient: alice_hash } },
        Operation { claim: asset, owner: bob_hash, amount: (75 * CKB).into(), action: Action::Redeem },
        Operation { claim: asset, owner: alice_hash, amount: (400 * CKB).into(), action: Action::Redeem },
    ];
    let [first_paid, second_paid, last_paid] =
        [&first[1], &second[1], &last[1]].map(|point| -> Result<u128> { Ok(measured(&node.refresh(point)?)?.available.into()) });
    let payments = [wallet(alice_hash, first_paid? + last_paid?), wallet(bob_hash, second_paid?)];
    estimate(&[state], &[], &[wallet(alice_hash, added.into())], &operations)
        .and_then(|estimate| estimate.reconcile(&[state], &[], &payments))
        .map_err(|error| anyhow::anyhow!("native claim journal: {error:?}"))?;
    node.records.push(json!({"case":"native-claims-confirmed-capacity-journal","status":"matched","vault_storage":occupied,
        "supply":vault.supply,"claim_storage_refund":refunded,"payments":payments.map(|payment|payment.amount)}));
    Ok(())
}
