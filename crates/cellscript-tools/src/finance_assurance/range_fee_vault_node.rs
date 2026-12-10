//! Reconcile independent custody against actual signed node transactions.

use super::*;
use crate::{crypto::ckb_blake2b256, finance_assurance::delegated_settlement::value};

type Cell = (packed::CellOutput, Vec<u8>);

const FIRST_VAULT_OUTPUT: usize = 5;
const VAULT_STATE_BYTES: usize = 336;

pub(super) struct Vault {
    pub(super) pool: packed::Byte32,
    tip: [packed::OutPoint; 3],
    cells: [Cell; 3],
    pub(super) balances: [u128; 2],
}

fn output_cells(raw: &packed::RawTransaction, start: usize) -> Result<[Cell; 3]> {
    [start, start + 1, start + 2]
        .map(|index| -> Result<Cell> {
            let output = raw.outputs().get(index).context("missing custody output")?;
            let data = raw.outputs_data().get(index).context("missing custody output data")?.raw_data();
            Ok((output, data.to_vec()))
        })
        .into_iter()
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected three custody outputs"))
}

fn points(raw: &packed::RawTransaction, start: usize) -> [packed::OutPoint; 3] {
    let hash = raw.calc_tx_hash();
    [start, start + 1, start + 2].map(|index| packed::OutPoint::new(hash.clone(), index as u32))
}

fn balances(data: &[u8]) -> Result<[u128; 2]> {
    ensure!(data.len() == VAULT_STATE_BYTES, "unexpected protocol vault layout");
    Ok([reserve_amount(&data[304..])?, reserve_amount(&data[320..])?])
}

impl Vault {
    pub(super) fn open(case: &Value, policy: &Policy, programs: &Value) -> Result<Self> {
        let raw = signed(case)?.raw();
        let scope = policy.treasury.context("missing treasury terms")?;
        ensure!(raw.outputs().len() == 9, "missing origin pool and vault Cells");
        require_policy(&raw, policy)?;

        let pool = raw.outputs().get(0).context("missing opening pool")?;
        let pool_type = pool.type_().to_opt().context("missing pool Type")?;
        let pool_id = pool_type.calc_script_hash();
        let pool_data = raw.outputs_data().get(0).context("missing opening pool data")?.raw_data();
        let [state, a, b] = output_cells(&raw, FIRST_VAULT_OUTPUT)?;
        let (output, data) = &state;
        let ty = output.type_().to_opt().context("missing vault Type")?;
        let policy_type = policy.output.type_().to_opt().context("missing policy Type")?;
        let opening = balances(data)?;
        ensure!(
            opening == [0; 2]
                && word(data, 296)? == 0
                && pool_data.len() == 504
                && protocols(&pool_data)? == [0; 2]
                && word(&pool_data, 168)? == 3
                && word(&pool_data, 496)? == 0
                && data[..32] == *pool_id.as_slice()
                && data[32..64] == *policy_type.calc_script_hash().as_slice()
                && data[64..96] == policy.network
                && data[96..160] == pool_data[..64]
                && data[160..192] == scope.beneficiary
                && word(data, 288)? == word(&pool_data, 176)?
                && ty.args().raw_data().as_ref() == pool_id.as_slice()
                && ty.hash_type().as_slice() == [4]
                && programs["concentrated-fee-vault"] == hex0x(ty.code_hash().as_slice())
                && programs["concentrated-pool"] == hex0x(pool_type.code_hash().as_slice())
                && programs["reserve"] == hex0x(&data[192..224])
                && programs["concentrated-position"] == hex0x(&data[224..256])
                && programs["concentrated-swap"] == hex0x(&data[256..288]),
            "vault origin does not bind the exact pool, Assets, beneficiary and fee deployment"
        );
        let controller = output.lock();
        let vault_id = ty.calc_script_hash();
        ensure!(
            controller.args().raw_data().as_ref() == vault_id.as_slice()
                && controller.hash_type().as_slice() == [4]
                && pool.lock().code_hash() == controller.code_hash()
                && programs["concentrated-state-lock"] == hex0x(controller.code_hash().as_slice()),
            "vault Lock does not commit its exact Type"
        );
        for (asset, (reserve, stored)) in [(&a.0, &a.1), (&b.0, &b.1)].into_iter().enumerate() {
            let start = 96 + asset * 32;
            let reserve_type = reserve.type_().to_opt().context("missing vault reserve Type")?;
            ensure!(
                stored.len() == 112
                    && reserve_amount(stored)? == 0
                    && stored[16..48] == *vault_id.as_slice()
                    && stored[48..80] == *controller.calc_script_hash().as_slice()
                    && stored[80..112] == data[start..start + 32]
                    && reserve_type.calc_script_hash().as_slice() == &data[start..start + 32]
                    && reserve.lock().code_hash().as_slice() == &data[192..224]
                    && reserve.lock().hash_type().as_slice() == [4]
                    && reserve.lock().args().raw_data().as_ref() == ckb_blake2b256(&stored[16..])?,
                "incorrect empty vault reserve"
            );
        }
        Ok(Self { pool: pool_id, tip: points(&raw, FIRST_VAULT_OUTPUT), cells: [state, a, b], balances: opening })
    }

    pub(super) fn advance(
        &mut self,
        raw: &packed::RawTransaction,
        inputs: &[Cell],
        pair: (usize, usize),
        expected: [u128; 2],
    ) -> Result<()> {
        let (first_input, first_output) = pair;
        let raw_inputs = raw.inputs();
        for (offset, point) in self.tip.iter().enumerate() {
            let index = first_input + offset;
            ensure!(
                raw_inputs.get(index).is_some_and(|input| input.previous_output() == *point)
                    && inputs.get(index) == self.cells.get(offset),
                "settlement did not consume the previous live vault Cells"
            );
        }
        let next = output_cells(raw, first_output)?;
        let before = &self.cells[0].1;
        let after = &next[0].1;
        ensure!(
            balances(after)? == expected
                && before[..296] == after[..296]
                && word(before, 296)?.checked_add(1) == Some(word(after, 296)?)
                && self.cells.iter().zip(&next).all(|(before, after)| before.0 == after.0),
            "vault transition changes identity, capacity, revision or a fee balance"
        );
        for ((before, after), amount) in self.cells[1..].iter().zip(&next[1..]).zip(expected) {
            ensure!(
                after.1.len() == 112 && before.1[16..] == after.1[16..] && reserve_amount(&after.1)? == amount,
                "signed vault balance differs from the physical reserve"
            );
        }
        self.tip = points(raw, first_output);
        self.cells = next;
        self.balances = expected;
        Ok(())
    }

    pub(super) fn collect(
        &mut self,
        case: &Value,
        policy: &Policy,
        live_pool: &Value,
        ledger: Option<&mut claims::Ledger>,
    ) -> Result<Value> {
        let terms = policy.treasury.context("missing treasury terms")?;
        let tx = signed(case)?;
        let raw = tx.raw();
        require_policy(&raw, policy)?;
        ensure!(raw.inputs().len() >= 4 && raw.outputs().len() >= 6, "invalid vault collection layout");
        if ledger.is_none() {
            ensure!(raw.inputs().len() == 4 && raw.outputs().len() == 6, "invalid vault wallet collection layout");
        }
        let inputs = resolved_inputs(case, &raw)?;
        let (funding, data) = &inputs[3];
        let owner = funding.lock();
        require_beneficiary(&tx, funding, data, terms)?;
        let witness = witness_args(&tx, 0)?.input_type().to_opt().context("vault collection command absent")?.raw_data();
        ensure!(
            witness.len() == 56 && &witness[..8] == b"CSARGv1\0" && witness[8..40] == [0; 32],
            "wrong vault collection coordinates"
        );
        let paid = [word(&witness, 40)?, word(&witness, 48)?].map(u128::from);
        ensure!(paid != [0; 2], "vault collection requests no funds");
        let opening = self.balances;
        let mut closing = opening;
        if let Some(ledger) = ledger {
            ledger.deposit(&tx, &inputs, 3, &owner, paid)?;
        } else {
            for (asset, amount) in paid.into_iter().enumerate() {
                let payout = raw.outputs().get(3 + asset).context("missing beneficiary output")?;
                let payout_data = raw.outputs_data().get(3 + asset).context("missing beneficiary data")?.raw_data();
                let reserve = self.cells[1 + asset].0.type_().to_opt().context("missing reserve asset")?;
                ensure!(payout.lock() == owner && value(&payout, &payout_data, &reserve)? == amount, "wrong beneficiary payout");
            }
        }
        for (asset, amount) in paid.into_iter().enumerate() {
            closing[asset] = opening[asset].checked_sub(amount).context("vault collection exceeds backing")?;
        }
        self.advance(&raw, &inputs, (0, 0), closing)?;
        let pool = signed(live_pool)?.raw();
        let pool_data = pool.outputs_data().get(0).context("missing retained pool data")?.raw_data();
        let pool_out = pool.outputs().get(0).context("missing retained pool")?.type_().to_opt().context("retained pool is untyped")?;
        ensure!(
            pool_out.calc_script_hash() == self.pool
                && raw.outputs().into_iter().all(|out| out.type_().to_opt().as_ref() != Some(&pool_out))
                && inputs.iter().all(|(input, _)| input.type_().to_opt().as_ref() != Some(&pool_out)),
            "vault collection must leave the retained pool state live"
        );
        let tick_root = hex0x(pool_data.get(240..272).context("missing retained pool tick root")?);
        Ok(json!({"opening":opening,"paid":paid,"closing":closing,"tick_root":tick_root}))
    }
}
