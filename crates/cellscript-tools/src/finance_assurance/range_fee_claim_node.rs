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
    pub(super) fn open(cases: [&Value; 2], genesis: &Value, policy: &Policy, programs: &Value, extension: bool) -> Result<Self> {
        let pool = signed(genesis)?.raw();
        let [a, b] =
            [1, 2].map(|index| -> Result<_> { output_cell(&pool, index)?.0.type_().to_opt().context("missing pool reserve asset") });
        let [a, b] = [a?, b?];
        ensure!(a != b, "fee Claim assets must be distinct");
        let [a, b] = cases
            .into_iter()
            .zip([a, b])
            .map(|(case, asset)| Vault::open(case, &asset, policy, programs, extension))
            .collect::<Result<Vec<_>>>()?
            .try_into()
            .map_err(|_| anyhow::anyhow!("expected two Claim openings"))?;
        Ok(Self { vaults: [a, b], tickets: VecDeque::new() })
    }

    pub(super) fn fund_extension(&mut self, case: &Value, asset: usize, amount: u128, opening: &Value) -> Result<()> {
        let tx = signed(case)?;
        let raw = tx.raw();
        let origin = signed(opening)?.raw();
        let inputs = resolved_inputs(case, &raw)?;
        ensure!(inputs.len() == 4 && raw.outputs().len() == 5, "invalid Claim funding layout");
        let owner = inputs[2].0.lock();
        let wallet = output_cell(&raw, 3)?;
        ensure!(
            raw.inputs().get(2).context("missing Claim deposit input")?.previous_output() == point(&origin, 2)
                && inputs[2] == output_cell(&origin, 2)?
                && inputs[3].0.lock() == owner
                && inputs[3].0.type_().is_none()
                && inputs[3].1.is_empty()
                && signed_by(&tx, 2)?
                && wallet.0 == inputs[2].0
                && wallet.1.len() == 16
                && reserve_amount(&inputs[2].1)?.checked_sub(amount) == Some(reserve_amount(&wallet.1)?),
            "signed Claim deposit changed owner, asset or wallet balance"
        );
        require_coordinates(&tx, 0, 0, 0, None)?;
        require_coordinates(&tx, 2, 0, 0, None)?;
        let vault = &mut self.vaults[asset];
        vault.advance(&raw, &inputs, 0, 0, amount)?;
        let ticket = output_cell(&raw, 2)?;
        let parent = vault.cells[0].0.type_().to_opt().context("missing ClaimVault Type")?;
        let ty = ticket.0.type_().to_opt().context("missing new Claim Type")?;
        ensure!(
            ticket.0.lock() == owner
                && ty.code_hash() == parent.code_hash()
                && ty.hash_type().as_slice() == [4]
                && ty.args().raw_data().as_ref() == parent.calc_script_hash().as_slice()
                && ticket.1 == amount.to_le_bytes(),
            "incorrectly funded Claim ticket"
        );
        self.tickets.push_back(Ticket { asset, point: point(&raw, 2), cell: ticket });
        Ok(())
    }

    pub(super) fn spend_extension(
        &mut self,
        tx: &packed::Transaction,
        inputs: &[Cell],
        asset: usize,
        upfront: u128,
        rebate: u128,
        mixed: bool,
    ) -> Result<Value> {
        let raw = tx.raw();
        let index = self.tickets.iter().position(|ticket| ticket.asset == asset).context("missing live Claim for swap")?;
        let ticket = self.tickets.remove(index).context("missing Claim ticket")?;
        let owner = ticket.cell.0.lock();
        let (fee, refund) = if mixed { (11, 10) } else { (9, 8) };
        let fee_owner = if mixed { inputs[6].0.lock() } else { owner.clone() };
        ensure!(
            raw.inputs().get(2).context("missing spent Claim")?.previous_output() == ticket.point
                && inputs[2] == ticket.cell
                && inputs[fee].0.lock() == fee_owner
                && inputs[fee].0.type_().is_none()
                && inputs[fee].1.is_empty()
                && signed_by(tx, 2)?,
            "extension swap spent a different Claim or lacked its holder signature"
        );
        require_coordinates(tx, 0, 0, 0, None)?;
        require_coordinates(tx, 2, 0, 0, None)?;
        let opening = reserve_amount(&ticket.cell.1)?;
        let closing = opening.checked_sub(upfront).context("extension debit exceeds Claim")?;
        let vault = &mut self.vaults[asset];
        let backing_opening = vault.supply;
        let backing_closing = backing_opening.checked_sub(upfront).context("extension debit exceeds real Claim backing")?;
        let remaining = output_cell(&raw, 3)?;
        let returned = output_cell(&raw, refund)?;
        ensure!(
            remaining.0.lock() == owner
                && remaining.0.capacity() == ticket.cell.0.capacity()
                && if closing == 0 {
                    remaining.0.type_().is_none() && remaining.1.is_empty()
                } else {
                    remaining.0 == ticket.cell.0 && remaining.1 == closing.to_le_bytes()
                },
            "invalid residual Claim or returned capacity"
        );
        ensure!(
            returned.0.lock() == owner
                && if rebate == 0 {
                    returned.0.type_().is_none() && returned.1.is_empty()
                } else {
                    returned.0.type_() == vault.cells[1].0.type_() && returned.1 == rebate.to_le_bytes()
                },
            "Claim holder did not receive the real extension rebate"
        );
        vault.advance(&raw, inputs, 0, 0, backing_closing)?;
        if closing != 0 {
            self.tickets.push_back(Ticket { asset, point: point(&raw, 3), cell: remaining });
        }
        Ok(json!({"opening":opening,"closing":closing,"backing_opening":backing_opening,"backing_closing":backing_closing}))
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
            require_coordinates(tx, input, input, output, Some(true))?;
            require_coordinates(tx, ticket_index, input, output, Some(true))?;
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
        let beneficiary = policy.treasury.context("missing beneficiary terms")?.beneficiary;
        self.redeem_ticket(case, 0, &beneficiary, Some(false))
    }

    pub(super) fn redeem_extension(&mut self, case: &Value, asset: usize, holder: &packed::Script) -> Result<Value> {
        let index = self.tickets.iter().position(|ticket| ticket.asset == asset).context("no live extension Claim to redeem")?;
        self.redeem_ticket(case, index, holder.calc_script_hash().as_slice(), None)
    }

    fn redeem_ticket(&mut self, case: &Value, index: usize, holder: &[u8], from_reserve: Option<bool>) -> Result<Value> {
        let tx = signed(case)?;
        let raw = tx.raw();
        ensure!(raw.inputs().len() == 4 && raw.outputs().len() == 5, "unexpected fee Claim redemption layout");
        let inputs = resolved_inputs(case, &raw)?;
        let ticket = self.tickets.remove(index).context("no live fee Claim to redeem")?;
        let Ticket { asset, point: prior_point, cell: prior_ticket } = ticket;
        ensure!(
            raw.inputs().get(2).context("missing Claim input")?.previous_output() == prior_point && inputs[2] == prior_ticket,
            "redemption used a different issued Claim"
        );
        let owner = prior_ticket.0.lock();
        ensure!(
            owner.calc_script_hash().as_slice() == holder
                && owner.hash_type().as_slice() == [4]
                && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
                && inputs[3].0.lock() == owner
                && inputs[3].0.type_().is_none()
                && inputs[3].1.is_empty()
                && witness_args(&tx, 2)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
            "fee Claim holder did not sign the redemption"
        );
        require_coordinates(&tx, 0, 0, 0, from_reserve)?;
        require_coordinates(&tx, 2, 0, 0, from_reserve)?;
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
            self.tickets.insert(index, Ticket { asset, point: point(&raw, 3), cell: residual });
        }
        vault.advance(&raw, &inputs, 0, 0, closing)?;
        Ok(json!({"asset":asset,"paid":paid,"remaining_ticket":remaining,"opening_supply":opening,"closing_supply":closing}))
    }

    pub(super) fn closed(&self) -> bool {
        self.tickets.is_empty() && self.vaults.iter().all(|vault| vault.supply == 0)
    }
}

impl Vault {
    fn open(case: &Value, asset: &packed::Script, policy: &Policy, programs: &Value, extension: bool) -> Result<Self> {
        let tx = signed(case)?;
        let raw = tx.raw();
        ensure!(raw.inputs().len() == 2 && raw.outputs().len() == 4, "unexpected empty ClaimVault layout");
        require_coordinates(&tx, 0, 0, 0, (!extension).then_some(false))?;
        let origin = raw.inputs().get(0).context("missing ClaimVault origin")?.previous_output();
        let inputs = resolved_inputs(case, &raw)?;
        let owner = inputs[0].0.lock();
        let retained = usize::from(!extension);
        ensure!(
            hex0x(owner.code_hash().as_slice()) == SIGNING_CODE && owner.hash_type().as_slice() == [4] && signed_by(&tx, 0)?,
            "ClaimVault opening lacks a standard holder signature"
        );
        if extension {
            ensure!(
                inputs[1].0.lock() == owner && inputs[1].0.type_().is_none() && inputs[1].1.is_empty(),
                "ClaimVault opening lacks holder capacity funding"
            );
        } else {
            let beneficiary = policy.treasury.context("missing treasury beneficiary")?.beneficiary;
            ensure!(
                inputs[0].0.type_().is_none()
                    && inputs[0].1.is_empty()
                    && owner.calc_script_hash().as_slice() == beneficiary
                    && signed_by(&tx, 1)?,
                "ClaimVault opening lacks signed beneficiary funding"
            );
        }
        ensure!(
            inputs[retained] == output_cell(&raw, 2)?
                && inputs[retained].0.type_().to_opt().as_ref() == Some(asset)
                && inputs[retained].1.len() == 16,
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

fn require_coordinates(
    tx: &packed::Transaction,
    witness: usize,
    input: usize,
    output: usize,
    from_reserve: Option<bool>,
) -> Result<()> {
    let data = witness_args(tx, witness)?.input_type().to_opt().context("missing Claim entry witness")?.raw_data();
    ensure!(
        data.len() == if from_reserve.is_some() { 32 } else { 24 }
            && &data[..8] == b"CSARGv1\0"
            && word(&data, 8)? == u64::try_from(input)?
            && word(&data, 16)? == u64::try_from(output)?
            && from_reserve.is_none_or(|expected| word(&data, 24).ok() == Some(u64::from(expected))),
        "incorrect fee Claim witness coordinates"
    );
    Ok(())
}

fn signed_by(tx: &packed::Transaction, index: usize) -> Result<bool> {
    Ok(witness_args(tx, index)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65))
}
