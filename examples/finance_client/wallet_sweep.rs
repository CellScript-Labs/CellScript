//! Consolidate opted-in wallet Cells under one owner and one exact asset Type.

use super::{native_capacity::measure, quote::MAX_AMOUNT};
use anyhow::{ensure, Context, Result};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;
use ckb_types::{
    bytes::Bytes,
    core::{Capacity, TransactionView},
    packed::{Byte32, CellOutput, OutPoint, Script},
    prelude::*,
};

const MAX_INPUTS: usize = 8;

#[derive(Clone, Copy)]
pub struct SweepMinimum {
    pub native: u64,
    pub tokens: u128,
}

pub struct WalletSweep {
    pub inputs: Vec<OutPoint>,
    pub outputs: [(CellOutput, Bytes); 2],
    pub native: u64,
    pub tokens: u128,
}

/// Return the exact asset output and native change for these live Cells.
/// Every shannon stays with the signing owner. Fee funding is a separate leg.
pub fn plan(owner: &Script, asset: &Script, asset_code: &Byte32, inputs: &[LiveCell], minimum: SweepMinimum) -> Result<WalletSweep> {
    ensure!((2..=MAX_INPUTS).contains(&inputs.len()), "wallet sweep requires two through eight live inputs");
    ensure!(
        asset.hash_type().as_slice() == [4] && asset.code_hash() == *asset_code && asset.args().raw_data().len() == 32,
        "wallet sweep requires the deployed fungible asset Type"
    );
    let mut points = Vec::with_capacity(inputs.len());
    let (mut capacity, mut tokens) = (0u64, 0u128);
    for cell in inputs {
        ensure!(cell.output.lock() == *owner, "wallet sweep input has a different owner");
        let quantity = match cell.output.type_().to_opt() {
            Some(ty) if ty == *asset => u128::from_le_bytes(cell.data.as_ref().try_into().context("expected a wallet asset amount")?),
            None if cell.data.is_empty() => 0,
            _ => anyhow::bail!("wallet sweep input is outside its native and typed asset lanes"),
        };
        tokens = tokens.checked_add(quantity).context("wallet sweep token quantity overflow")?;
        let physical = measure(&cell.output, cell.data.len()).map_err(|error| anyhow::anyhow!("wallet sweep input: {error:?}"))?;
        capacity = capacity.checked_add(physical.total).context("wallet sweep capacity overflow")?;
        points.push(cell.out_point.clone());
    }
    points.sort_unstable_by(|left, right| left.as_slice().cmp(right.as_slice()));
    ensure!(points.windows(2).all(|pair| pair[0] != pair[1]), "wallet sweep repeats an input OutPoint");
    ensure!(tokens >= minimum.tokens && (1..=MAX_AMOUNT).contains(&tokens), "wallet sweep token minimum or amount bound failed");

    let typed = CellOutput::new_builder().lock(owner.clone()).type_(Some(asset.clone()).pack()).build();
    let typed_storage = typed.occupied_capacity(Capacity::bytes(16)?)?.as_u64();
    let native = CellOutput::new_builder().lock(owner.clone()).build();
    let native_storage = native.occupied_capacity(Capacity::zero())?.as_u64();
    let change = capacity.checked_sub(typed_storage).context("wallet sweep cannot fund asset storage")?;
    let principal = change.checked_sub(native_storage).context("wallet sweep cannot fund change storage")?;
    ensure!(principal >= minimum.native, "wallet sweep native minimum failed");
    let outputs = [
        (typed.as_builder().capacity(typed_storage).build(), Bytes::copy_from_slice(&tokens.to_le_bytes())),
        (native.as_builder().capacity(change).build(), Bytes::new()),
    ];
    Ok(WalletSweep { inputs: points, outputs, native: principal, tokens })
}

impl WalletSweep {
    pub fn check_candidate(&self, tx: &TransactionView, input_base: usize, output_base: usize) -> Result<()> {
        let inputs = tx.inputs().into_iter().skip(input_base).take(self.inputs.len()).map(|input| input.previous_output());
        let outputs = tx.outputs().into_iter().zip(tx.outputs_data().into_iter().map(|data| data.raw_data()));
        ensure!(
            inputs.eq(self.inputs.iter().cloned()) && outputs.skip(output_base).take(2).eq(self.outputs.iter().cloned()),
            "transaction differs from the wallet sweep plan"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ckb_types::packed::CellInput;

    #[test]
    fn sweep_releases_storage_and_binds_all_inputs_and_outputs() -> Result<()> {
        let owner = Script::new_builder().args(Bytes::from(vec![9; 20]).pack()).build();
        let code = Byte32::from([3; 32]);
        let asset = Script::new_builder().code_hash(code.clone()).hash_type(4u8).args(Bytes::from(vec![7; 32]).pack()).build();
        let mut observations = [None, Some(asset.clone()), Some(asset.clone())]
            .into_iter()
            .zip([0u128, 35, 65])
            .enumerate()
            .map(|(index, (ty, quantity))| LiveCell {
                out_point: OutPoint::new([1; 32].into(), 2 - index as u32),
                output: CellOutput::new_builder().lock(owner.clone()).type_(ty.clone().pack()).capacity(100_000_000_000u64).build(),
                data: ty.map_or(Bytes::new(), |_| Bytes::copy_from_slice(&quantity.to_le_bytes())),
            })
            .collect::<Vec<_>>();
        let minimum = SweepMinimum { native: 100_000_000_000, tokens: 100 };
        let sweep = plan(&owner, &asset, &code, &observations, minimum)?;
        assert_eq!(sweep.tokens, minimum.tokens);
        assert_eq!(sweep.native, 279_700_000_000);
        let tx = ckb_types::core::TransactionBuilder::default()
            .set_inputs(
                sweep.inputs.iter().cloned().map(|out_point| CellInput::new_builder().previous_output(out_point).build()).collect(),
            )
            .set_outputs(sweep.outputs.iter().map(|(output, _)| output.clone()).collect())
            .set_outputs_data(sweep.outputs.iter().map(|(_, data)| data.pack()).collect())
            .build();
        sweep.check_candidate(&tx, 0, 0)?;
        let mut changed = sweep.outputs.clone();
        changed[1].0 = changed[1].0.clone().as_builder().lock(Script::default()).build();
        let diverted = tx.as_advanced_builder().set_outputs(changed.into_iter().map(|(output, _)| output).collect()).build();
        assert!(sweep.check_candidate(&diverted, 0, 0).is_err());
        assert!(plan(&owner, &asset, &code, &observations, SweepMinimum { native: sweep.native + 1, ..minimum }).is_err());
        observations[2].out_point = observations[1].out_point.clone();
        assert!(plan(&owner, &asset, &code, &observations, minimum).is_err());
        Ok(())
    }
}
