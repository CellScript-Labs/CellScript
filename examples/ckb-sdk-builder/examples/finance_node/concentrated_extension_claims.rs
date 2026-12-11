//! Fund an extension-adjusted swap from an exact Claim reserve.

use super::*;
use crate::backed_claims::{observe_vault, ClaimPrograms, Position};

pub(super) struct Funding {
    vault: Position,
    pub(super) ticket: packed::OutPoint,
}

pub(super) fn terms(programs: &Programs) -> Result<ClaimPrograms<'_>> {
    Ok(ClaimPrograms {
        asset: &programs.asset,
        reserve: &programs.reserve,
        lock: &programs.state_lock,
        claims: programs.claims.as_ref().context("missing Claim program")?,
    })
}

impl Funding {
    pub(super) fn open(
        node: &mut Backend,
        programs: &Programs,
        asset: &packed::Script,
        origin: &mut packed::OutPoint,
        holder: &mut Wallet,
        (amount, side): (u128, &str),
        budget: &CommitBudget,
    ) -> Result<Self> {
        let custody = terms(programs)?;
        let (layout, opening) = custody.open_candidate(node, asset, holder, origin.clone())?;
        let points = fee_recipe::claim(node, programs, fee_recipe::ClaimOperation::Open, opening)?.submit(
            node,
            &programs.all(),
            &format!("range-extension-open-claim-{side}"),
            budget,
        )?;
        let mut vault =
            Position { asset: asset.clone(), layout, points: [points[0].clone(), points[1].clone()], supply: 0, revision: 0 };
        let (supply, deposit) = custody.deposit_candidate(node, &vault, holder, points[2].clone(), amount)?;
        let points = fee_recipe::claim(node, programs, fee_recipe::ClaimOperation::Deposit, deposit)?.submit(
            node,
            &programs.all(),
            &format!("range-extension-fund-claim-{side}"),
            budget,
        )?;
        vault.continue_at(&points, supply);
        observe_vault(node, &vault)?;
        *origin = points[3].clone();
        Ok(Self { vault, ticket: points[2].clone() })
    }

    pub(super) fn inputs(&self) -> [packed::OutPoint; 3] {
        [self.vault.points[0].clone(), self.vault.points[1].clone(), self.ticket.clone()]
    }

    pub(super) fn layout(&self) -> &crate::claim_cells::ClaimCells {
        &self.vault.layout
    }

    pub(super) fn backing(&self) -> u128 {
        self.vault.supply
    }

    pub(super) fn successor(&self, node: &Backend, programs: &Programs, holder: u8, debit: u128) -> Result<[Cell; 3]> {
        let custody = terms(programs)?;
        let closing = self.backing().checked_sub(debit).context("insufficient Claim backing")?;
        let remaining = value(node, &self.ticket)?.checked_sub(debit).context("insufficient Claim balance")?;
        let [state, reserve] = custody.vault_cells(&self.vault.layout, &self.vault.asset, closing, self.vault.revision + 1)?;
        let (output, data) = if remaining == 0 {
            cell(node.owner(holder), None, vec![])
        } else {
            custody.ticket(node, &self.vault.layout, holder, remaining)?
        };
        let capacity = node.live.get(&self.ticket).context("missing live Claim ticket")?.0.capacity();
        Ok([state, reserve, (output.as_builder().capacity(capacity).build(), data)])
    }

    pub(super) fn redeem(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        holder: &mut Wallet,
        label: &str,
        budget: &CommitBudget,
    ) -> Result<u128> {
        let amount = value(node, &self.ticket)?;
        ensure!(amount > 0 && amount == self.backing(), "missing fully backed campaign Claim");
        let [state, reserve, refund] = self.successor(node, programs, holder.key, amount)?;
        let payment = token_cell(&programs.asset, node, &self.vault.asset, holder.key, amount)?;
        let outputs = vec![state, reserve, payment, refund.clone(), cell(node.owner(holder.key), None, vec![])];
        let mut inputs = self.inputs().to_vec();
        inputs.push(holder.funding()?);
        let tx = node.build(&inputs, outputs, 4, terms(programs)?.witness(&[(0, 0, 0), (2, 0, 0)])?)?;
        let points =
            fee_recipe::claim(node, programs, fee_recipe::ClaimOperation::Redeem, tx)?.submit(node, &programs.all(), label, budget)?;
        self.vault.continue_at(&points, 0);
        observe_vault(node, &self.vault)?;
        ensure!(
            value(node, &points[2])? == amount && node.refresh(&points[3])? == refund,
            "Claim redemption differs from the exact payout or storage refund"
        );
        Ok(amount)
    }

    pub(super) fn confirm(&mut self, node: &mut Backend, points: &[packed::OutPoint], debit: u128) -> Result<()> {
        let closing = self.backing().checked_sub(debit).context("insufficient Claim backing")?;
        self.vault.continue_at(points, closing);
        self.ticket = points[3].clone();
        observe_vault(node, &self.vault)?;
        Ok(())
    }
}
