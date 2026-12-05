#[path = "../examples/finance_client/cell_index.rs"]
#[allow(dead_code)]
mod cell_index;
#[path = "../examples/finance_client/pool_history.rs"]
#[allow(dead_code)]
mod pool_history;
#[path = "../examples/finance_client/price_history.rs"]
mod price_history;

use cell_index::BlockRef;
use cellscript::ckb_blake2b256;
use ckb_types::{
    bytes::Bytes,
    core::{BlockBuilder, EpochNumberWithFraction, HeaderBuilder, TransactionBuilder, TransactionView},
    packed,
    prelude::*,
};
use pool_history::{PoolHistory, PoolHistoryError, PoolSource, TimedBlock, MAX_REPLAY_BLOCKS};
use price_history::HistoryError;

struct Fixture {
    source: PoolSource,
    configuration: [u8; 208],
    first: TimedBlock,
}

impl Fixture {
    fn new() -> Self {
        let pool_type = packed::Script::new_builder().code_hash([0x11; 32].pack()).hash_type(1u8).build();
        let mut configuration = [0x12; 208];
        configuration[..32].copy_from_slice(pool_type.calc_script_hash().as_slice());
        let state_lock = packed::Script::new_builder()
            .code_hash([0x13; 32].pack())
            .hash_type(4u8)
            .args(Bytes::copy_from_slice(&ckb_blake2b256(&configuration)).pack())
            .build();
        let mut source = PoolSource {
            network: [0x12; 32],
            pool_type,
            state_lock,
            creation: packed::OutPoint::default(),
            creation_block: BlockRef { hash: [0; 32], height: 0 },
        };
        let creation = transition(&source, &configuration, None, 0, 8, 16);
        source.creation = packed::OutPoint::new(creation.hash(), 0);
        let first = block(None, 10, vec![creation]);
        source.creation_block = reference(&first);
        Self { source, configuration, first }
    }
}

fn transition(
    source: &PoolSource,
    configuration: &[u8; 208],
    predecessor: Option<&packed::OutPoint>,
    revision: u64,
    a: u128,
    b: u128,
) -> TransactionView {
    let output =
        packed::CellOutput::new_builder().lock(source.state_lock.clone()).type_(Some(source.pool_type.clone()).pack()).build();
    let mut data = Vec::from(configuration);
    data.extend(a.to_le_bytes());
    data.extend(b.to_le_bytes());
    data.extend(8u128.to_le_bytes());
    data.extend(revision.to_le_bytes());
    let inputs = predecessor.into_iter().map(|point| packed::CellInput::new_builder().previous_output(point.clone()).build());
    TransactionBuilder::default().inputs(inputs).output(output).output_data(Bytes::from(data).pack()).build()
}

fn block(parent: Option<&TimedBlock>, median_millis: u64, txs: Vec<TransactionView>) -> TimedBlock {
    let number = parent.map_or(0, |parent| parent.block.number() + 1);
    let parent_hash = parent.map_or_else(packed::Byte32::default, |parent| parent.block.hash());
    let header =
        HeaderBuilder::default().number(number).parent_hash(parent_hash).epoch(EpochNumberWithFraction::new(0, number, 10)).build();
    TimedBlock { block: BlockBuilder::default().header(header).transactions(txs).build(), median_millis }
}

fn reference(timed: &TimedBlock) -> BlockRef {
    BlockRef { hash: timed.block.hash().unpack(), height: timed.block.number() }
}

fn replay(source: &PoolSource, blocks: &[&TimedBlock], retention: usize) -> Result<PoolHistory, PoolHistoryError> {
    let last = blocks.last().unwrap();
    PoolHistory::replay(source, reference(last), retention, |height| {
        let observed = blocks.iter().find(|block| block.block.number() == height).ok_or(PoolHistoryError::BlockRange)?;
        Ok(TimedBlock { block: observed.block.clone(), median_millis: observed.median_millis })
    })
}

#[test]
fn replays_every_pool_revision_and_uses_the_last_update_at_a_shared_median_time() {
    let f = Fixture::new();
    let change1 = transition(&f.source, &f.configuration, Some(&f.source.creation), 1, 8, 8);
    let next = packed::OutPoint::new(change1.hash(), 0);
    let change2 = transition(&f.source, &f.configuration, Some(&next), 2, 16, 48);
    let last_state = packed::OutPoint::new(change2.hash(), 0);
    let intermediate = block(Some(&f.first), 12, vec![change1, change2]);
    let tip = block(Some(&intermediate), 20, vec![]);
    let history = replay(&f.source, &[&f.first, &intermediate, &tip], 3).unwrap();
    let quote = history.quote(reference(&tip), 11, 20, 20, 0).unwrap();
    assert_eq!(quote.price_b_per_a_q32, (26u64 << 32) / 9);
    assert_eq!(quote.mean_geometric_depth, 25);
    assert_eq!(quote.segments, 2);
    assert_eq!(quote.first.state, f.source.creation);
    assert_eq!(quote.last.state, last_state);
    assert_eq!(quote.last.block, reference(&intermediate));
    assert_eq!(history.quote(reference(&tip), 11, 21, 21, 1), Err(PoolHistoryError::History(HistoryError::BeyondCoverage)));
    assert_eq!(history.quote(reference(&tip), 11, 20, 22, 1), Err(PoolHistoryError::History(HistoryError::Stale)));

    let bounded = replay(&f.source, &[&f.first, &intermediate, &tip], 1).unwrap();
    assert_eq!(bounded.samples().len(), 1);
    assert_eq!(bounded.quote(reference(&tip), 11, 20, 20, 0), Err(PoolHistoryError::History(HistoryError::InsufficientHistory)));
}

#[test]
fn rejects_missing_blocks_bad_revisions_and_replaced_snapshot_coordinates() {
    let f = Fixture::new();
    let transaction = transition(&f.source, &f.configuration, Some(&f.source.creation), 1, 9, 14);
    let original = block(Some(&f.first), 15, vec![transaction]);
    let tip = block(Some(&original), 20, vec![]);
    let branch = block(Some(&f.first), 14, vec![]);
    let previous = replay(&f.source, &[&f.first, &original, &tip], 4).unwrap();
    assert_eq!(previous.quote(reference(&branch), 11, 14, 14, 0), Err(PoolHistoryError::SnapshotChanged));
    assert!(matches!(replay(&f.source, &[&f.first, &tip], 4), Err(PoolHistoryError::BlockRange)));
    assert!(matches!(replay(&f.source, &[&f.first, &branch, &tip], 4), Err(PoolHistoryError::BlockRange)));

    let skip = transition(&f.source, &f.configuration, Some(&f.source.creation), 2, 8, 16);
    let invalid = block(Some(&f.first), 13, vec![skip]);
    assert!(matches!(replay(&f.source, &[&f.first, &invalid], 4), Err(PoolHistoryError::Lineage)));
    let regress = block(Some(&f.first), 9, vec![]);
    assert!(matches!(replay(&f.source, &[&f.first, &regress], 4), Err(PoolHistoryError::ClockOrder)));
    assert!(matches!(
        PoolHistory::replay(
            &f.source,
            BlockRef { hash: [0x22; 32], height: MAX_REPLAY_BLOCKS as u64 },
            4,
            |_| -> Result<TimedBlock, PoolHistoryError> { panic!("oversized replay requested a block") }
        ),
        Err(PoolHistoryError::BlockRange)
    ));
}
