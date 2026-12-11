//! Reconcile signed concentrated extension adjustments and their physical reserves.

use super::*;
use crate::crypto::ckb_blake2b256;

const LIMIT: u128 = 1_000_000_000_000;
type Cell = (packed::CellOutput, Vec<u8>);

pub(super) struct Ledger {
    pub(super) pool: packed::Byte32,
    tip: [packed::OutPoint; 3],
    cells: [Cell; 3],
    pub(super) assets: [packed::Script; 2],
    pub(super) balance: [u128; 2],
}

impl Ledger {
    pub(super) fn open(case: &Value, policy: &Policy, programs: &Value) -> Result<Self> {
        let tx = signed(case)?;
        let raw = tx.raw();
        ensure!(raw.inputs().len() == 3 && raw.outputs().len() == 9, "incorrect extension origin");
        require_policy(&raw, policy)?;
        coordinates(&tx, 5, 0, 5)?;
        let pool = output(&raw, 0)?;
        let pool_type = pool.0.type_().to_opt().context("untyped extension pool")?;
        let pool_hash = pool_type.calc_script_hash();
        let cells = vault_cells(&raw, 5)?;
        let ty = cells[0].0.type_().to_opt().context("missing extension Type")?;
        let owner = cells[0].0.lock();
        let data = &cells[0].1;
        let [a, b] =
            [1, 2].map(|index| -> Result<_> { output(&raw, index)?.0.type_().to_opt().context("missing governed pool asset") });
        let assets = [a?, b?];
        let treasury = policy.treasury.context("missing extension treasury terms")?;
        ensure!(
            data.len() == 280
                && data[..32] == *pool_hash.as_slice()
                && data[32..64] == policy.network
                && ty.hash_type().as_slice() == [4]
                && ty.args().raw_data().as_ref() == pool_hash.as_slice()
                && programs["concentrated-extension"] == hex0x(ty.code_hash().as_slice())
                && owner.hash_type().as_slice() == [4]
                && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
                && owner != policy.output.lock()
                && owner.calc_script_hash().as_slice() != treasury.beneficiary
                && programs["reserve"] == hex0x(&data[128..160])
                && programs["concentrated-position"] == hex0x(&data[160..192])
                && programs["concentrated-swap"] == hex0x(&data[192..224])
                && word(data, 224)? == 10
                && word(data, 232)? == 12
                && data[240..] == [0; 40],
            "incorrect extension scope, reserves, fee limits or authority"
        );
        for (side, asset) in assets.iter().enumerate() {
            let (reserve, reserve_data) = &cells[side + 1];
            let asset_hash = asset.calc_script_hash();
            let lock = reserve.lock();
            let offset = 64 + side * 32;
            ensure!(
                data[offset..offset + 32] == *asset_hash.as_slice()
                    && reserve.type_().to_opt().as_ref() == Some(asset)
                    && reserve_data.len() == 112
                    && reserve_amount(reserve_data)? == 0
                    && reserve_data[16..48] == *ty.calc_script_hash().as_slice()
                    && reserve_data[48..80] == *owner.calc_script_hash().as_slice()
                    && reserve_data[80..112] == *asset_hash.as_slice()
                    && lock.code_hash().as_slice() == &data[128..160]
                    && lock.hash_type().as_slice() == [4]
                    && lock.args().raw_data().as_ref() == ckb_blake2b256(&reserve_data[16..])?,
                "incorrect opening extension reserve"
            );
        }
        Ok(Self { pool: pool_hash, tip: points(&raw, 5), cells, assets, balance: [0; 2] })
    }

    pub(super) fn manage(&mut self, case: &Value, wallet: &Value, slots: [u32; 2], closing: [u128; 2]) -> Result<Value> {
        let tx = signed(case)?;
        let raw = tx.raw();
        let prior_wallet = signed(wallet)?.raw();
        ensure!(raw.inputs().len() == 6 && raw.outputs().len() == 6, "incorrect extension management layout");
        coordinates(&tx, 0, 0, 0)?;
        signature(&tx, 0)?;
        let inputs = resolved_inputs(case, &raw)?;
        let owner = self.cells[0].0.lock();
        let opening = self.balance;
        let mut wallet = [0; 2];
        for asset in 0..2 {
            let (before, data) = &inputs[3 + asset];
            let (after, change) = output(&raw, 3 + asset)?;
            ensure!(
                raw.inputs().get(3 + asset).context("missing extension wallet input")?.previous_output()
                    == packed::OutPoint::new(prior_wallet.calc_tx_hash(), slots[asset])
                    && output(&prior_wallet, slots[asset] as usize)? == inputs[3 + asset]
                    && *before == after
                    && before.lock() == owner
                    && before.type_().to_opt().as_ref() == Some(&self.assets[asset])
                    && data.len() == 16
                    && change.len() == 16,
                "extension management altered the signed wallet asset, capacity or role"
            );
            wallet[asset] = reserve_amount(&change)?;
            ensure!(
                reserve_amount(data)?.checked_add(opening[asset]) == wallet[asset].checked_add(closing[asset]),
                "extension management does not conserve the signed wallet balance"
            );
        }
        self.advance(&raw, &inputs, (0, 0), closing)?;
        Ok(json!({"opening":opening,"closing":closing,"wallet":wallet}))
    }

    pub(super) fn trade(
        &mut self,
        tx: &packed::Transaction,
        inputs: &[Cell],
        sold: usize,
        proof: &[u8],
        claim: Option<&mut claims::Ledger>,
        route: &Value,
    ) -> Result<(u128, Value)> {
        let raw = tx.raw();
        let (pool, receipt_slot, holder, vault_input, vault_output) = if claim.is_some() { (3, 7, 2, 6, 9) } else { (0, 3, 3, 5, 6) };
        let pool_type = inputs[pool].0.type_().to_opt().context("extension spent an untyped pool")?;
        let receipt = output(&raw, receipt_slot)?.0.type_().to_opt().context("extension receipt missing")?;
        let vault = &self.cells[0].1;
        let pool_input = raw.inputs().get(pool).context("missing extension pool predecessor")?.previous_output();
        let receipt_args = ckb_blake2b256(&[self.pool.as_slice(), pool_input.as_slice()].concat())?;
        ensure!(
            pool_type.calc_script_hash() == self.pool
                && receipt.code_hash().as_slice() == &vault[192..224]
                && receipt.hash_type().as_slice() == [4]
                && receipt.args().raw_data().as_ref() == receipt_args
                && inputs[holder].0.lock() != self.cells[0].0.lock()
                && inputs[holder].0.lock().hash_type().as_slice() == [4]
                && hex0x(inputs[holder].0.lock().code_hash().as_slice()) == SIGNING_CODE
                && proof.get(24..32) == Some(b"CSEXT1\0\0"),
            "extension adjustment is outside the signed pool, trader or receipt scope"
        );
        signature(tx, holder)?;
        signature(tx, vault_input)?;
        coordinates(tx, vault_input, vault_input as u64, vault_output as u64)?;
        let gross = u128::from(word(proof, 56)?);
        let amount = u128::from(word(proof, 40)?);
        let cap = u128::from(word(proof, 48)?);
        let opening = self.balance;
        let mut closing = opening;
        let (charge, rebate) = match word(proof, 32)? {
            0 if amount == 0 => (0, 0),
            1 if amount > 0 && amount <= u128::from(word(vault, 224)?) => (amount, 0),
            2 if amount > 0 && amount <= u128::from(word(vault, 232)?) => (0, amount),
            _ => anyhow::bail!("invalid signed extension adjustment"),
        };
        closing[sold] = opening[sold]
            .checked_add(charge)
            .and_then(|value| value.checked_sub(rebate))
            .context("extension rebate exceeded the prior physical reserve")?;
        let upfront = gross.checked_add(charge).context("extension charge overflow")?;
        ensure!(gross > 0 && upfront <= cap && cap <= LIMIT && closing[sold] <= LIMIT, "extension exceeds the signed upfront cap");
        let mut observation = json!({"asset":sold,"opening":opening,"closing":closing,"upfront_debit":upfront,"rebate":rebate});
        if let Some(ledger) = claim {
            ensure!(inputs[1].0.type_().to_opt().as_ref() == Some(&self.assets[sold]), "Claim backed by the wrong sold asset");
            observation["claim"] = ledger.spend_extension(tx, inputs, sold, upfront, rebate, false)?;
        } else {
            let wallet = reserve_amount(&inputs[holder].1)?;
            let refund = reserve_amount(&output(&raw, 5)?.1)?;
            ensure!(
                wallet <= LIMIT
                    && refund <= LIMIT
                    && wallet.checked_sub(upfront).and_then(|amount| amount.checked_add(rebate)) == Some(refund)
                    && inputs[holder].0.type_().to_opt().as_ref() == Some(&self.assets[sold]),
                "extension paid the wrong wallet refund"
            );
            observation["wallet_opening"] = json!(wallet);
            observation["wallet_closing"] = json!(refund);
        }
        if !route.is_null() {
            let funding = reserve_amount(&inputs[holder].1)?;
            let refund =
                funding.checked_sub(upfront).and_then(|amount| amount.checked_add(rebate)).context("invalid route funding")?;
            ensure!(
                route["cells"] == json!(self.tip.each_ref().map(|point| hex0x(point.as_slice())))
                    && route["revision"] == word(vault, 240)?
                    && hex_field(route, "payer")? == inputs[holder].0.lock().calc_script_hash().as_slice()
                    && route["opening"] == json!(opening)
                    && route["closing"] == json!(closing)
                    && route["upfront_debit"] == json!(upfront)
                    && route["rebate"] == json!(rebate)
                    && route["funding"] == json!(funding)
                    && route["refund"] == json!(refund)
                    && hex_field(route, "command")? == proof[24..56],
                "live extension route differs from signed custody, adjustment, or funding"
            );
        }
        self.advance(&raw, inputs, (vault_input, vault_output), closing)?;
        Ok((gross, observation))
    }

    pub(super) fn pair(
        &mut self,
        tx: &packed::Transaction,
        inputs: &[Cell],
        sold: [usize; 2],
        proof: &[u8],
        (pool_input, receipt_output, vault_input, vault_output): (usize, usize, usize, usize),
    ) -> Result<([u128; 2], [u128; 2])> {
        let raw = tx.raw();
        let pool_before = raw.inputs().get(pool_input).context("missing pair Pool input")?.previous_output();
        let receipt = output(&raw, receipt_output)?.0.type_().to_opt().context("missing pair receipt")?;
        let receipt_args = ckb_blake2b256(&[self.pool.as_slice(), pool_before.as_slice()].concat())?;
        let vault = &self.cells[0].1;
        ensure!(
            inputs[pool_input].0.type_().to_opt().is_some_and(|script| script.calc_script_hash() == self.pool)
                && receipt.code_hash().as_slice() == &vault[192..224]
                && receipt.hash_type().as_slice() == [4]
                && receipt.args().raw_data().as_ref() == receipt_args
                && proof.get(152..160) == Some(b"CPAIR1\0\0"),
            "pair receipt is outside the extension vault scope"
        );
        coordinates(tx, vault_input, vault_input as u64, vault_output as u64)?;
        signature(tx, vault_input)?;
        let mut close = self.balance;
        let mut upfront = [0; 2];
        let mut rebate = [0; 2];
        for (order, asset) in sold.into_iter().enumerate() {
            let offset = 160 + 32 * order;
            let amount = u128::from(word(proof, offset + 8)?);
            let maximum = u128::from(word(proof, offset + 16)?);
            let gross = u128::from(word(proof, offset + 24)?);
            let (charge, refund) = match word(proof, offset)? {
                0 if amount == 0 => (0, 0),
                1 if amount > 0 && amount <= u128::from(word(vault, 224)?) => (amount, 0),
                2 if amount > 0 && amount <= u128::from(word(vault, 232)?) => (0, amount),
                _ => anyhow::bail!("invalid signed pair extension adjustment"),
            };
            close[asset] = close[asset]
                .checked_add(charge)
                .and_then(|balance| balance.checked_sub(refund))
                .context("pair rebate lacks prefunding at its position in the order")?;
            upfront[order] = gross.checked_add(charge).context("pair debit overflow")?;
            rebate[order] = refund;
            ensure!(
                gross > 0 && upfront[order] <= maximum && maximum <= LIMIT && close[asset] <= LIMIT,
                "pair extension exceeds the signed debit or reserve limit"
            );
        }
        self.advance(&raw, inputs, (vault_input, vault_output), close)?;
        Ok((upfront, rebate))
    }

    fn advance(
        &mut self,
        raw: &packed::RawTransaction,
        inputs: &[Cell],
        (input, output): (usize, usize),
        close: [u128; 2],
    ) -> Result<()> {
        let next = vault_cells(raw, output)?;
        for (side, point) in self.tip.iter().enumerate() {
            ensure!(
                raw.inputs().get(input + side).is_some_and(|input| input.previous_output() == *point)
                    && inputs.get(input + side) == self.cells.get(side)
                    && self.cells[side].0 == next[side].0,
                "extension transition changed a real predecessor, Script or capacity"
            );
        }
        let before = &self.cells[0].1;
        let after = &next[0].1;
        ensure!(
            after.len() == 280
                && before[..240] == after[..240]
                && word(before, 240)?.checked_add(1) == Some(word(after, 240)?)
                && reserve_amount(&after[248..])? == close[0]
                && reserve_amount(&after[264..])? == close[1],
            "extension transition changes identity, caps or liability"
        );
        for (side, amount) in close.into_iter().enumerate() {
            let data = &next[side + 1].1;
            ensure!(
                data.len() == 112 && data[16..] == self.cells[side + 1].1[16..] && reserve_amount(data)? == amount,
                "extension transition differs from the physical reserve movement"
            );
        }
        self.tip = points(raw, output);
        self.cells = next;
        self.balance = close;
        Ok(())
    }
}

fn points(raw: &packed::RawTransaction, first: usize) -> [packed::OutPoint; 3] {
    [first, first + 1, first + 2].map(|index| packed::OutPoint::new(raw.calc_tx_hash(), index as u32))
}

fn vault_cells(raw: &packed::RawTransaction, first: usize) -> Result<[Cell; 3]> {
    Ok([output(raw, first)?, output(raw, first + 1)?, output(raw, first + 2)?])
}

fn output(raw: &packed::RawTransaction, index: usize) -> Result<Cell> {
    let output = raw.outputs().get(index).context("missing extension output")?;
    let data = raw.outputs_data().get(index).context("missing extension output data")?.raw_data().to_vec();
    Ok((output, data))
}

fn signature(tx: &packed::Transaction, index: usize) -> Result<()> {
    ensure!(
        witness_args(tx, index)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
        "extension standard signature missing"
    );
    Ok(())
}

pub(super) fn coordinates(tx: &packed::Transaction, slot: usize, input: u64, output: u64) -> Result<()> {
    let payload = witness_args(tx, slot)?.input_type().to_opt().context("missing extension entry")?.raw_data();
    ensure!(
        payload.len() == 24 && &payload[..8] == b"CSARGv1\0" && word(&payload, 8)? == input && word(&payload, 16)? == output,
        "unexpected extension witness coordinates"
    );
    Ok(())
}
