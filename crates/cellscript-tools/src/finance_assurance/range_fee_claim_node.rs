//! Replay Claim backing, holder authority and redemptions from signed Cells.

use super::*;
use crate::crypto::ckb_blake2b256;
use std::collections::VecDeque;

type Cell = (packed::CellOutput, Vec<u8>);

pub(super) struct Ledger {
    vaults: [Vault; 2],
    tickets: VecDeque<Ticket>,
}

struct Vault {
    tip: [packed::OutPoint; 2],
    cells: [Cell; 2],
    supply: u128,
    revision: u64,
}

struct Ticket {
    asset: usize,
    point: packed::OutPoint,
    cell: Cell,
}

impl Ledger {
    pub(super) fn open(cases: [&Value; 2], genesis: &Value, policy: &Policy, programs: &Value) -> Result<Self> {
        let pool = signed(genesis)?.raw();
        let [a, b] =
            [1, 2].map(|index| -> Result<_> { output_cell(&pool, index)?.0.type_().to_opt().context("missing pool reserve asset") });
        let [a, b] = [a?, b?];
        ensure!(a != b, "fee Claim assets must be distinct");
        let [a, b] = cases
            .into_iter()
            .zip([a, b])
            .map(|(case, asset)| Vault::open(case, &asset, policy, programs))
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| anyhow::anyhow!("expected two Claim openings"))?;
        Ok(Self { vaults: [a, b], tickets: VecDeque::new() })
    }

    pub(super) fn deposit(
        &mut self,
        tx: &packed::Transaction,
        inputs: &[Cell],
        first: usize,
        owner: &packed::Script,
        paid: [u128; 2],
    ) -> Result<()> {
        let raw = tx.raw();
        let count = paid.iter().filter(|amount| **amount > 0).count();
        ensure!(
            count > 0 && raw.inputs().len() == 4 + count * 2 && raw.outputs().len() == first + count * 3 + 1,
            "fee Claim collection has unexpected inputs or outputs"
        );
        for (lane, (asset, amount)) in paid.into_iter().enumerate().filter(|(_, amount)| *amount > 0).enumerate() {
            let vault = &mut self.vaults[asset];
            ensure!(
                inputs.get(asset + 1).is_some_and(|reserve| reserve.0.type_() == vault.cells[1].0.type_()),
                "fee Claim backing is not the actual collected asset"
            );
            let input = 4 + lane * 2;
            let output = first + lane * 2;
            let ticket_index = first + count * 2 + lane;
            require_coordinates(tx, input, input, output, true)?;
            require_coordinates(tx, ticket_index, input, output, true)?;
            let supply = vault.supply.checked_add(amount).context("fee Claim issuance overflow")?;
            vault.advance(&raw, inputs, input, output, supply)?;
            let ticket = output_cell(&raw, ticket_index)?;
            let vault_type = vault.cells[0].0.type_().to_opt().context("missing ClaimVault Type")?;
            let ticket_type = ticket.0.type_().to_opt().context("missing minted Claim Type")?;
            ensure!(
                ticket.0.lock() == *owner
                    && ticket_type.code_hash() == vault_type.code_hash()
                    && ticket_type.hash_type().as_slice() == [4]
                    && ticket_type.args().raw_data().as_ref() == vault_type.calc_script_hash().as_slice()
                    && ticket.1 == amount.to_le_bytes(),
                "fee payout minted the wrong Claim or recipient"
            );
            self.tickets.push_back(Ticket { asset, point: point(&raw, ticket_index), cell: ticket });
        }
        Ok(())
    }

    pub(super) fn redeem(&mut self, case: &Value, policy: &Policy) -> Result<Value> {
        let tx = signed(case)?;
        let raw = tx.raw();
        ensure!(raw.inputs().len() == 4 && raw.outputs().len() == 5, "unexpected fee Claim redemption layout");
        let inputs = resolved_inputs(case, &raw)?;
        let ticket = self.tickets.pop_front().context("no live fee Claim to redeem")?;
        let Ticket { asset, point: prior_point, cell: prior_ticket } = ticket;
        ensure!(
            raw.inputs().get(2).context("missing Claim input")?.previous_output() == prior_point && inputs[2] == prior_ticket,
            "redemption used a different issued Claim"
        );
        let owner = prior_ticket.0.lock();
        let terms = policy.treasury.context("missing beneficiary terms")?;
        ensure!(
            owner.calc_script_hash().as_slice() == terms.beneficiary
                && owner.hash_type().as_slice() == [4]
                && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
                && inputs[3].0.lock() == owner
                && inputs[3].0.type_().is_none()
                && inputs[3].1.is_empty()
                && witness_args(&tx, 2)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
            "fee Claim holder did not sign the redemption"
        );
        require_coordinates(&tx, 0, 0, 0, false)?;
        require_coordinates(&tx, 2, 0, 0, false)?;
        let payment = output_cell(&raw, 2)?;
        let vault = &mut self.vaults[asset];
        let paid = reserve_amount(&payment.1)?;
        let opening = vault.supply;
        let amount = reserve_amount(&prior_ticket.1)?;
        let remaining = amount.checked_sub(paid).context("redemption exceeds ticket amount")?;
        let closing = opening.checked_sub(paid).context("redemption exceeds fee Claim supply")?;
        let residual = output_cell(&raw, 3)?;
        ensure!(
            paid > 0
                && payment.0.lock() == owner
                && payment.0.type_() == vault.cells[1].0.type_()
                && payment.1.len() == 16
                && residual.0.lock() == owner
                && residual.0.capacity() == prior_ticket.0.capacity(),
            "redemption changed the paid asset, owner or Claim capacity refund"
        );
        if remaining == 0 {
            ensure!(residual.0.type_().is_none() && residual.1.is_empty(), "fully redeemed Claim must return plain capacity");
        } else {
            ensure!(residual.0 == prior_ticket.0 && residual.1 == remaining.to_le_bytes(), "incorrect fee Claim residual");
            self.tickets.push_front(Ticket { asset, point: point(&raw, 3), cell: residual });
        }
        vault.advance(&raw, &inputs, 0, 0, closing)?;
        Ok(json!({"asset":asset,"paid":paid,"remaining_ticket":remaining,"opening_supply":opening,"closing_supply":closing}))
    }

    pub(super) fn closed(&self) -> bool {
        self.tickets.is_empty() && self.vaults.iter().all(|vault| vault.supply == 0)
    }
}

impl Vault {
    fn open(case: &Value, asset: &packed::Script, policy: &Policy, programs: &Value) -> Result<Self> {
        let tx = signed(case)?;
        let raw = tx.raw();
        ensure!(raw.inputs().len() == 2 && raw.outputs().len() == 4, "unexpected empty ClaimVault layout");
        require_coordinates(&tx, 0, 0, 0, false)?;
        let origin = raw.inputs().get(0).context("missing ClaimVault origin")?.previous_output();
        let inputs = resolved_inputs(case, &raw)?;
        let owner = inputs[0].0.lock();
        let beneficiary = policy.treasury.context("missing treasury beneficiary")?.beneficiary;
        ensure!(
            inputs[0].0.type_().is_none()
                && inputs[0].1.is_empty()
                && owner.calc_script_hash().as_slice() == beneficiary
                && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
                && owner.hash_type().as_slice() == [4]
                && witness_args(&tx, 0)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
            "ClaimVault opening lacks signed beneficiary funding"
        );
        ensure!(
            inputs[1] == output_cell(&raw, 2)?
                && inputs[1].0.type_().to_opt().as_ref() == Some(asset)
                && inputs[1].1.len() == 16
                && witness_args(&tx, 1)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
            "ClaimVault opening must preserve the signed wallet asset"
        );
        let cells = [output_cell(&raw, 0)?, output_cell(&raw, 1)?];
        let (state, data) = &cells[0];
        let (reserve, backing) = &cells[1];
        let ty = state.type_().to_opt().context("missing ClaimVault Type")?;
        let asset_hash = asset.calc_script_hash();
        let vault = ty.calc_script_hash();
        let controller = state.lock();
        let args = ckb_blake2b256(
            &[&1u64.to_le_bytes(), policy.network.as_slice(), asset_hash.as_slice(), origin.as_slice(), &0u64.to_le_bytes()].concat(),
        )?;
        ensure!(
            matches_script(&ty, &programs["claims"], &args)
                && matches_script(&controller, &programs["concentrated-state-lock"], vault.as_slice())
                && asset.hash_type().as_slice() == [4]
                && programs["asset"] == hex0x(asset.code_hash().as_slice())
                && data.len() == 88
                && data[..32] == policy.network
                && data[32..64] == *asset_hash.as_slice()
                && data[64..] == [0; 24]
                && reserve.type_().to_opt().as_ref() == Some(asset)
                && backing.len() == 112
                && backing[..16] == [0; 16]
                && backing[16..48] == *vault.as_slice()
                && backing[48..80] == *controller.calc_script_hash().as_slice()
                && backing[80..112] == *asset_hash.as_slice()
                && matches_script(&reserve.lock(), &programs["reserve"], &ckb_blake2b256(&backing[16..])?),
            "empty ClaimVault does not bind its origin, asset and physical reserve"
        );
        Ok(Self { tip: [point(&raw, 0), point(&raw, 1)], cells, supply: 0, revision: 0 })
    }

    fn advance(&mut self, raw: &packed::RawTransaction, inputs: &[Cell], input: usize, output: usize, supply: u128) -> Result<()> {
        for (offset, point) in self.tip.iter().enumerate() {
            ensure!(
                raw.inputs().get(input + offset).is_some_and(|candidate| candidate.previous_output() == *point)
                    && inputs.get(input + offset) == self.cells.get(offset),
                "wrong live fee Claim vault or reserve predecessor"
            );
        }
        let next = [output_cell(raw, output)?, output_cell(raw, output + 1)?];
        let prior = &self.cells[0].1;
        let state = &next[0].1;
        let backing = &next[1].1;
        let revision = self.revision.checked_add(1).context("ClaimVault revision overflow")?;
        ensure!(
            state.len() == 88
                && state[..64] == prior[..64]
                && state[64..80] == supply.to_le_bytes()
                && word(state, 80)? == revision
                && backing.len() == 112
                && backing[..16] == supply.to_le_bytes()
                && backing[16..] == self.cells[1].1[16..]
                && self.cells.iter().zip(&next).all(|(before, after)| before.0 == after.0),
            "ClaimVault supply or physical reserve differs from the signed delta"
        );
        self.tip = [point(raw, output), point(raw, output + 1)];
        self.cells = next;
        self.supply = supply;
        self.revision = revision;
        Ok(())
    }
}

fn point(raw: &packed::RawTransaction, index: usize) -> packed::OutPoint {
    packed::OutPoint::new(raw.calc_tx_hash(), index as u32)
}

fn output_cell(raw: &packed::RawTransaction, index: usize) -> Result<Cell> {
    Ok((
        raw.outputs().get(index).context("missing Claim output")?,
        raw.outputs_data().get(index).context("missing Claim output data")?.raw_data().to_vec(),
    ))
}

fn matches_script(script: &packed::Script, code: &Value, args: &[u8]) -> bool {
    *code == hex0x(script.code_hash().as_slice()) && script.hash_type().as_slice() == [4] && script.args().raw_data().as_ref() == args
}

fn require_coordinates(tx: &packed::Transaction, witness: usize, input: usize, output: usize, from_reserve: bool) -> Result<()> {
    let data = witness_args(tx, witness)?.input_type().to_opt().context("missing Claim entry witness")?.raw_data();
    ensure!(
        data.len() == 32
            && &data[..8] == b"CSARGv1\0"
            && word(&data, 8)? == u64::try_from(input)?
            && word(&data, 16)? == u64::try_from(output)?
            && word(&data, 24)? == u64::from(from_reserve),
        "incorrect fee Claim witness coordinates"
    );
    Ok(())
}
