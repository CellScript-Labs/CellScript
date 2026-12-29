//! Share only the final pure SDK serialization. Reference and Recipe still
//! resolve, order and balance their own requests. Cache neither live status
//! nor verification, signatures, submission or any failed materialization.
use super::backend::prefixed;
use super::resource_limits::BuildEvent;
use anyhow::{Context, Result};
use cellscript_ckb_adapter::{build_action_transaction, ResolvedActionTx};
use ckb_types::{core::TransactionView, prelude::*};
use std::{collections::VecDeque, time::Instant};

// A contention pair can prepare both references before either Recipe.
const WINDOW: usize = 2;

struct Packed {
    request: ResolvedActionTx,
    transaction: TransactionView,
    event: usize,
}

#[derive(Default)]
pub(super) struct Packing {
    recent: VecDeque<Packed>,
    pub reuses: usize,
}

fn same_bytes<T: Entity>(a: &[T], b: &[T]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.as_slice() == y.as_slice())
}

// Compare all fields before reuse. A raw transaction hash alone omits
// witnesses. Lineage-bearing requests always go through the adapter.
fn identical(a: &ResolvedActionTx, b: &ResolvedActionTx) -> bool {
    let ResolvedActionTx {
        metadata_hash,
        artifact_hash,
        action_selector,
        inputs,
        outputs,
        witnesses,
        cell_deps,
        header_deps,
        lineage,
        fee_shannons,
    } = a;
    metadata_hash == &b.metadata_hash
        && artifact_hash == &b.artifact_hash
        && action_selector == &b.action_selector
        && lineage.is_empty()
        && b.lineage.is_empty()
        && *fee_shannons == b.fee_shannons
        && same_bytes(inputs, &b.inputs)
        && same_bytes(witnesses, &b.witnesses)
        && same_bytes(cell_deps, &b.cell_deps)
        && same_bytes(header_deps, &b.header_deps)
        && outputs.len() == b.outputs.len()
        && outputs.iter().zip(&b.outputs).all(|(x, y)| x.output.as_slice() == y.output.as_slice() && x.data == y.data)
}

impl Packing {
    pub fn start_sample(&mut self) {
        self.recent.clear();
    }

    pub fn materialize(&mut self, request: ResolvedActionTx, events: &mut Vec<BuildEvent>, start: Instant) -> Result<TransactionView> {
        let elapsed = || u64::try_from(start.elapsed().as_nanos()).context("packing duration exceeds u64 nanoseconds");
        if let Some(packed) = self.recent.iter().find(|p| identical(&p.request, &request)) {
            let transaction = packed.transaction.clone();
            // Charge the full repeated balance, resolution and lookup time
            // to the original SDK call within this measurement window.
            let event = events.get_mut(packed.event).context("missing original packing event")?;
            event.elapsed_ns = event.elapsed_ns.checked_add(elapsed()?).context("packing duration overflow")?;
            self.reuses += 1;
            return Ok(transaction);
        }
        let transaction = build_action_transaction(&request)?.0;
        if self.recent.len() == WINDOW {
            self.recent.pop_front();
        }
        self.recent.push_back(Packed { request, transaction: transaction.clone(), event: events.len() });
        events.push(BuildEvent { raw_transaction_hash: prefixed(transaction.hash().as_slice()), elapsed_ns: elapsed()? });
        Ok(transaction)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cellscript_ckb_adapter::CellOutputWithData;
    use ckb_types::{bytes::Bytes, packed};

    fn request(index: u32) -> ResolvedActionTx {
        let out_point = packed::OutPoint::new_builder().index(index).build();
        let output = packed::CellOutput::new_builder().capacity(100_000_000_000u64).build();
        ResolvedActionTx {
            metadata_hash: "fixture".into(),
            artifact_hash: None,
            action_selector: "example".into(),
            inputs: vec![packed::CellInput::new_builder().previous_output(out_point).build()],
            outputs: vec![CellOutputWithData { output, data: Bytes::from_static(b"asset") }],
            witnesses: vec![packed::WitnessArgs::default()],
            cell_deps: vec![],
            header_deps: vec![],
            lineage: vec![],
            fee_shannons: 1,
        }
    }

    #[test]
    fn contention_pair_reuses_only_identical_requests_in_one_sample() -> Result<()> {
        let mut packing = Packing::default();
        let mut events = vec![];
        for index in [0, 1, 0, 1] {
            let tx = packing.materialize(request(index), &mut events, Instant::now())?;
            assert_eq!(tx.data().as_slice(), build_action_transaction(&request(index))?.0.data().as_slice());
        }
        assert_eq!((events.len(), packing.reuses), (2, 2));
        packing.start_sample();
        packing.materialize(request(0), &mut events, Instant::now())?;
        assert_eq!(events.len(), 3);
        for index in [1, 2, 0] {
            packing.materialize(request(index), &mut events, Instant::now())?;
        }
        assert_eq!(events.len(), 6);
        Ok(())
    }

    #[test]
    fn same_raw_hash_different_witness_and_changed_resolutions_do_not_alias() -> Result<()> {
        let mut packing = Packing::default();
        let mut events = vec![];
        let original = packing.materialize(request(0), &mut events, Instant::now())?;
        let mut changed = request(0);
        changed.witnesses[0] = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from_static(b"different")).pack()).build();
        let next = packing.materialize(changed, &mut events, Instant::now())?;
        assert_eq!(original.hash(), next.hash());
        assert_ne!(original.data().as_slice(), next.data().as_slice());
        assert_eq!(events.len(), 2);
        let mut changed = request(0);
        changed.outputs[0].data = Bytes::from_static(b"other");
        assert!(!identical(&request(0), &changed));
        let mut changed = request(0);
        changed.cell_deps.push(packed::CellDep::default());
        assert!(!identical(&request(0), &changed));
        let mut changed = request(0);
        changed.header_deps.push(packed::Byte32::default());
        assert!(!identical(&request(0), &changed));
        let mut changed = request(0);
        changed.outputs[0].output = packed::CellOutput::default();
        assert!(packing.materialize(changed, &mut events, Instant::now()).is_err());
        assert_eq!(events.len(), 2);
        Ok(())
    }
}
