//! Build and confirm a protocol fee withdrawal into asset-backed Claims.

use super::*;
use crate::backed_claims::{observe_vault, ClaimPrograms, Position};

type Witnesses = Vec<packed::WitnessArgs>;

pub(super) struct Payee<'a, 'p> {
    pub(super) beneficiary: &'a mut Wallet,
    pub(super) governor: &'a mut Wallet,
    pub(super) claims: Option<&'a mut FeeClaims<'p>>,
}

pub(super) struct FeeClaims<'a> {
    custody: ClaimPrograms<'a>,
    vaults: [Position; 2],
    tickets: Vec<(usize, packed::OutPoint)>,
}

pub(super) struct Deposit {
    first_output: usize,
    paid: [u64; 2],
}

impl Deposit {
    pub(super) fn first_ticket(&self) -> usize {
        self.first_output + 2 * self.paid.iter().filter(|amount| **amount > 0).count()
    }
}

impl<'a> FeeClaims<'a> {
    pub(super) fn open(
        node: &mut Backend,
        programs: &'a Programs,
        (assets, seeds): (&[packed::Script; 2], &mut [packed::OutPoint; 2]),
        beneficiary: &mut Wallet,
        budget: CommitBudget,
    ) -> Result<Option<Self>> {
        let Some(claims) = programs.claims.as_ref().filter(|program| program.entry == "verify_reserve_deposit") else {
            return Ok(None);
        };
        let custody = ClaimPrograms { asset: &programs.asset, reserve: &programs.reserve, lock: &programs.state_lock, claims };
        let mut vaults = Vec::with_capacity(2);
        for ((asset, seed), label) in assets.iter().zip(seeds).zip(["range-fee-open-claim-a", "range-fee-open-claim-b"]) {
            let origin = beneficiary.funding()?;
            let layout = custody.deployment(node.network_domain).open(asset, &origin, 0).context("fee Claim deployment scope")?;
            let mut outputs = custody.vault_cells(&layout, asset, 0, 0)?.to_vec();
            // Preserve the signed wallet asset so even an empty reserve
            // joins an existing Asset Type group.
            outputs.extend([node.refresh(seed)?, cell(node.owner(beneficiary.key), None, vec![])]);
            let tx = node.build(&[origin, seed.clone()], outputs, 3, vec![witness(claims, 0, 0, false)?])?;
            let candidate = fee_recipe::claim(node, programs, fee_recipe::ClaimOperation::Open, tx)?;
            let points = fee_recipe::commit(node, programs, candidate, label, &budget)?;
            *seed = points[2].clone();
            let position =
                Position { asset: asset.clone(), layout, points: [points[0].clone(), points[1].clone()], supply: 0, revision: 0 };
            observe_vault(node, &position)?;
            vaults.push(position);
        }
        let [a, b] = vaults.try_into().ok().context("expected two fee Claim vaults")?;
        Ok(Some(Self { custody, vaults: [a, b], tickets: Vec::new() }))
    }

    pub(super) fn append_deposit(
        &self,
        node: &Backend,
        holder: u8,
        paid: [u64; 2],
        (inputs, outputs, witnesses): (&mut Vec<packed::OutPoint>, &mut Vec<Cell>, &mut Witnesses),
    ) -> Result<Deposit> {
        let deposit = Deposit { first_output: outputs.len(), paid };
        let mut tickets = Vec::new();
        for (vault, amount) in self.vaults.iter().zip(paid).filter(|(_, amount)| *amount != 0) {
            let input = inputs.len();
            let output = outputs.len();
            let args = witness(self.custody.claims, input, output, true)?;
            write_witness(witnesses, input, args.clone())?;
            let amount = u128::from(amount);
            inputs.extend(vault.points.clone());
            let supply = vault.supply.checked_add(amount).context("fee Claim supply overflow")?;
            outputs.extend(self.custody.vault_cells(&vault.layout, &vault.asset, supply, vault.revision + 1)?);
            tickets.push((self.custody.ticket(node, &vault.layout, holder, amount)?, args));
        }
        for (ticket, args) in tickets {
            write_witness(witnesses, outputs.len(), args)?;
            outputs.push(ticket);
        }
        Ok(deposit)
    }

    pub(super) fn confirm_deposit(&mut self, node: &mut Backend, deposit: Deposit, points: &[packed::OutPoint]) -> Result<()> {
        for (lane, (asset, amount)) in deposit.paid.into_iter().enumerate().filter(|(_, amount)| *amount != 0).enumerate() {
            let vault = &mut self.vaults[asset];
            let first = deposit.first_output + lane * 2;
            vault.continue_at(&points[first..first + 2], vault.supply + u128::from(amount));
            observe_vault(node, vault)?;
            let ticket = points[deposit.first_ticket() + lane].clone();
            ensure!(value(node, &ticket)? == u128::from(amount));
            self.tickets.push((asset, ticket));
        }
        Ok(())
    }

    pub(super) fn redeem(
        mut self,
        node: &mut Backend,
        programs: &Programs,
        beneficiary: &mut Wallet,
        budget: CommitBudget,
    ) -> Result<Vec<Value>> {
        let mut redemptions = Vec::new();
        for (asset, mut ticket) in std::mem::take(&mut self.tickets) {
            let opening = value(node, &ticket)?;
            let installments = if opening > 1 { vec![1, opening - 1] } else { vec![opening] };
            for amount in installments {
                let vault = &mut self.vaults[asset];
                let prior = vault.supply;
                let supply = prior.checked_sub(amount).context("redemption exceeds fee Claim backing")?;
                let remaining = value(node, &ticket)?.checked_sub(amount).context("redemption exceeds fee Claim")?;
                let owner = node.owner(beneficiary.key);
                let mut outputs = self.custody.vault_cells(&vault.layout, &vault.asset, supply, vault.revision + 1)?.to_vec();
                outputs.push(token_cell(self.custody.asset, node, &vault.asset, beneficiary.key, amount)?);
                let mut residual = if remaining == 0 {
                    cell(owner.clone(), None, vec![])
                } else {
                    self.custody.ticket(node, &vault.layout, beneficiary.key, remaining)?
                };
                residual.0 = residual.0.as_builder().capacity(u64::from(node.refresh(&ticket)?.0.capacity())).build();
                outputs.push(residual);
                let expected = outputs.clone();
                outputs.push(cell(owner, None, vec![]));
                let inputs = [vault.points[0].clone(), vault.points[1].clone(), ticket, beneficiary.funding()?];
                let args = witness(self.custody.claims, 0, 0, false)?;
                let tx = node.build(&inputs, outputs, 4, vec![args.clone(), packed::WitnessArgs::default(), args])?;
                let label = format!("range-fee-redeem-claim-{}", redemptions.len() + 1);
                let candidate = fee_recipe::claim(node, programs, fee_recipe::ClaimOperation::Redeem, tx)?;
                let points = fee_recipe::commit(node, programs, candidate, &label, &budget)?;
                for (point, output) in points.iter().zip(expected) {
                    ensure!(node.refresh(point)? == output, "fee Claim redemption diverged from the signed output");
                }
                vault.continue_at(&points[..2], supply);
                observe_vault(node, vault)?;
                ticket = points[3].clone();
                redemptions.push(
                    json!({"asset":asset,"paid":amount,"remaining_ticket":remaining,"opening_supply":prior,"closing_supply":supply}),
                );
            }
        }
        ensure!(self.vaults.iter().all(|vault| vault.supply == 0), "protocol fee Claim debt remains after redemption");
        Ok(redemptions)
    }
}

fn witness(program: &Program, input: usize, output: usize, reserve_funded: bool) -> Result<packed::WitnessArgs> {
    program.witness(&[Arg::U64(u64::try_from(input)?), Arg::U64(u64::try_from(output)?), Arg::U64(u64::from(reserve_funded))])
}

fn write_witness(witnesses: &mut Witnesses, index: usize, args: packed::WitnessArgs) -> Result<()> {
    witnesses.resize(witnesses.len().max(index + 1), packed::WitnessArgs::default());
    ensure!(witnesses[index].as_slice() == packed::WitnessArgs::default().as_slice(), "overlapping fee Claim witness at {index}");
    witnesses[index] = args;
    Ok(())
}
