//! Build exact-child and receipt variants of a supervised two-pool route.

use super::{
    backend::{cell, Backend, Cell, Program},
    route_hook::{approval, pin_controller, Delivery, Leg},
};
use anyhow::{ensure, Context, Result};
use cellscript::{package::frozen_interface::EntrySelection, runtime_errors::CellScriptRuntimeError};
use ckb_types::{
    core::{Capacity, TransactionView},
    packed,
    prelude::*,
};
use std::path::Path;

pub(super) struct Hook {
    pub(super) callback: Program,
    pub(super) delivery: Delivery,
}

impl Hook {
    pub(super) fn compile(root: &Path, cellc: &Path, node: &Backend, artifacts: &Path, delivery: Delivery) -> Result<(Program, Self)> {
        let entry = match delivery {
            Delivery::Child => "child",
            Delivery::Receipt => "receipt",
        };
        let callback = Program::compile_entry(
            &root.join("route-hook"),
            "route-hook-callback",
            EntrySelection::Action(entry.into()),
            cellc,
            node,
            artifacts,
        )?;
        let package = root.join("route-hook-controller");
        let manager = node.owner(node.key_labels[0]).calc_script_hash().unpack();
        pin_controller(&package, delivery, node.network_domain, manager, ckb_hash::blake2b_256(callback.code()))
            .map_err(anyhow::Error::from_boxed)?;
        let controller =
            Program::compile_entry(&package, "route", EntrySelection::Lock(format!("verify_{entry}")), cellc, node, artifacts)?;
        Ok((controller, Self { callback, delivery }))
    }

    pub(super) fn reject_budget(&self, node: &mut Backend, controller: &Program, tx: &TransactionView) -> Result<()> {
        let policy = match self.delivery {
            Delivery::Child => controller,
            Delivery::Receipt => &self.callback,
        };
        node.reject(tx, policy, "route-hook-rejects-excess-reserve-growth", CellScriptRuntimeError::AssertionFailed.code() as i64)
    }

    pub(super) fn append_manager(
        &self,
        node: &Backend,
        inputs: &mut Vec<packed::OutPoint>,
        outputs: &mut Vec<Cell>,
        sponsor: packed::OutPoint,
        mode: u64,
    ) -> Result<[u8; 32]> {
        ensure!(inputs.len() == 10 && outputs.len() == 11, "expected exact two-pool prefix");
        let route = node.live[&inputs[8]].0.lock().calc_script_hash();
        let mut change = node.live[&sponsor].clone();
        let manager = change.0.lock();
        let legs = [0, 3].map(|slot| Leg {
            pool: node.live[&inputs[slot]].0.type_().to_opt().expect("pool has a Type").calc_script_hash().unpack(),
            origin: &inputs[slot],
            before: &node.live[&inputs[slot]].1,
            after: &outputs[slot].1,
        });
        let digest = approval(node.network_domain, route.unpack(), mode, manager.calc_script_hash().unpack(), &sponsor, legs);
        let receipt = if self.delivery == Delivery::Receipt {
            let data = self.callback.data("RouteHookReceipt", &[("operation", digest.to_vec())])?;
            let (output, data) = cell(manager, Some(self.callback.script(route.as_slice())), data);
            let capacity = output.occupied_capacity(Capacity::bytes(data.len())?)?;
            let remainder = u64::from(change.0.capacity()).checked_sub(capacity.as_u64()).context("unfunded hook receipt")?;
            change.0 = change.0.as_builder().capacity(remainder).build();
            Some((output.as_builder().capacity(capacity.as_u64()).build(), data))
        } else {
            None
        };
        inputs.push(sponsor);
        outputs.push(change);
        outputs.extend(receipt);
        Ok(digest)
    }

    pub(super) fn bind_dependency(&self, node: &Backend, tx: &TransactionView) -> Result<TransactionView> {
        let callback = node.code_points.get(&self.callback.name).context("callback was not installed")?;
        let mut deps = tx.cell_deps().into_iter().collect::<Vec<_>>();
        let index = deps.iter().position(|dep| dep.out_point() == *callback).context("missing exact route callback dependency")?;
        let pinned = deps.remove(index);
        deps.insert(0, pinned);
        Ok(tx.as_advanced_builder().set_cell_deps(deps).build())
    }

    pub(super) fn check_mutations(&self, node: &mut Backend, controller: &Program, tx: &TransactionView) -> Result<()> {
        let mut deps = tx.cell_deps().into_iter().collect::<Vec<_>>();
        ensure!(deps.len() > 1, "missing distinct executable substitution");
        if self.delivery == Delivery::Child {
            deps.swap(0, 1);
            let wrong = tx.as_advanced_builder().set_cell_deps(deps).build();
            node.reject(
                &wrong,
                controller,
                "route-hook-rejects-substituted-exact-child",
                CellScriptRuntimeError::SyscallFailed.code() as i64,
            )?;
        } else {
            let mut outputs = tx.outputs_data().into_iter().collect::<Vec<_>>();
            let mut digest = outputs[12].raw_data().to_vec();
            digest[0] ^= 1;
            outputs[12] = ckb_types::bytes::Bytes::from(digest).pack();
            let wrong = tx.as_advanced_builder().set_outputs_data(outputs).build();
            node.reject_one_of(
                &wrong,
                &[controller, &self.callback],
                "route-hook-rejects-altered-pair-approval",
                CellScriptRuntimeError::AssertionFailed.code() as i64,
            )?;
        }
        let wrong = tx.as_advanced_builder().set_header_deps(vec![]).build();
        node.reject(&wrong, controller, "route-hook-rejects-missing-genesis", CellScriptRuntimeError::HeaderDepMissing.code() as i64)?;
        Ok(())
    }
}
