#[path = "../examples/finance_client/cell_index.rs"]
#[allow(dead_code)]
mod cell_index;
#[path = "../examples/finance_client/concentrated_extension_pair.rs"]
#[allow(dead_code)]
mod concentrated_extension_pair;
#[path = "../examples/finance_client/concentrated_history.rs"]
#[allow(dead_code)]
mod concentrated_history;
#[path = "../examples/finance_client/concentrated_multi_batch.rs"]
#[allow(dead_code)]
mod concentrated_multi_batch;
#[path = "../examples/finance_client/concentrated_ordered_batch.rs"]
#[allow(dead_code)]
mod concentrated_ordered_batch;
#[path = "../examples/finance_client/concentrated_pool.rs"]
#[allow(dead_code)]
mod concentrated_pool;
#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_range_settlement.rs"]
#[allow(dead_code)]
mod concentrated_range_settlement;
#[path = "../examples/finance_client/concentrated_settlement.rs"]
#[allow(dead_code)]
mod concentrated_settlement;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/concentrated_tick_history.rs"]
#[allow(dead_code)]
mod concentrated_tick_history;
#[path = "../examples/finance_client/concentrated_tick_index.rs"]
#[allow(dead_code)]
mod concentrated_tick_index;
#[path = "../examples/finance_client/pool_history.rs"]
#[allow(dead_code)]
mod pool_history;
#[path = "../examples/finance_client/price_consumer.rs"]
mod price_consumer;
#[path = "../examples/finance_client/price_history.rs"]
mod price_history;
#[path = "../examples/finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "../examples/finance_client/swap_fees.rs"]
#[allow(dead_code)]
mod swap_fees;

use cell_index::BlockRef;
use cellscript::{
    ckb_blake2b256,
    fixed_cell_builder::{FixedCellContract, FixedCellFieldContract},
};
use ckb_types::{
    bytes::Bytes,
    core::{BlockBuilder, EpochNumberWithFraction, HeaderBuilder, TransactionBuilder, TransactionView},
    packed,
    prelude::*,
};
use concentrated_history::ConcentratedHistory;
use concentrated_pool::{script_hash, PoolKey};
use pool_history::{HistoryReplay, HistoryWindow, PoolHistory, PoolHistoryError, PoolSource, TimedBlock, MAX_REPLAY_BLOCKS};
use price_consumer::{check_a_for_b, check_concentrated, ConcentratedExecution, ConsumerError, ConsumerPolicy, Execution};
use price_history::HistoryError;

#[path = "support/finance_concentrated_tick_history.rs"]
mod tick_history;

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
        configuration[32..64].fill(0x21);
        configuration[64..96].fill(0x22);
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

#[test]
fn wallet_price_consumer_binds_direction_and_applies_a_ceiling_to_the_output_floor() {
    let f = Fixture::new();
    let change = transition(&f.source, &f.configuration, Some(&f.source.creation), 1, 12, 33);
    let predecessor = packed::OutPoint::new(change.hash(), 0);
    let update = block(Some(&f.first), 12, vec![change]);
    let tip = block(Some(&update), 20, vec![]);
    let history = replay(&f.source, &[&f.first, &update, &tip], 3).unwrap();
    let policy = ConsumerPolicy {
        lookback_millis: 10,
        max_window_age_millis: 2,
        max_tip_lag_millis: 3,
        max_sample_gap_millis: 8,
        min_segments: 2,
        min_mean_depth: 12,
        max_discount_bps: 0,
    };
    let execution = Execution {
        market: history.market(),
        predecessor: &predecessor,
        tip: reference(&tip),
        now_millis: 22,
        window_end_millis: 20,
        input: 3,
        quoted_output: 8,
    };
    let quote = check_a_for_b(&history, policy, execution).unwrap();
    assert_eq!(quote.reference.price_b_per_a_q32, (13u64 << 32) / 5);
    assert_eq!(quote.minimum_output, 8);
    assert_eq!(quote.reference.assets, [[0x21; 32], [0x22; 32]]);
    assert_eq!(
        check_a_for_b(&history, policy, Execution { quoted_output: 7, ..execution }),
        Err(ConsumerError::OutputBelowFloor { minimum: 8, quoted: 7 })
    );
    assert_eq!(
        check_a_for_b(&history, policy, Execution { predecessor: &f.source.creation, ..execution }),
        Err(ConsumerError::WrongPredecessor)
    );
    let mut wrong_pair = execution;
    wrong_pair.market.assets.swap(0, 1);
    assert_eq!(check_a_for_b(&history, policy, wrong_pair), Err(ConsumerError::WrongMarket));
    assert_eq!(check_a_for_b(&history, policy, Execution { window_end_millis: 19, ..execution }), Err(ConsumerError::WindowExpired));
    assert_eq!(check_a_for_b(&history, policy, Execution { input: u128::MAX, ..execution }), Err(ConsumerError::ArithmeticOverflow));
    assert_eq!(
        check_a_for_b(&history, ConsumerPolicy { min_segments: 3, ..policy }, execution),
        Err(ConsumerError::InsufficientSegments { actual: 2 })
    );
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
    let epoch = EpochNumberWithFraction::new(number / 10, number % 10, 10);
    let header = HeaderBuilder::default().number(number).parent_hash(parent_hash).epoch(epoch).build();
    TimedBlock { block: BlockBuilder::default().header(header).transactions(txs).build(), median_millis }
}

fn reference(timed: &TimedBlock) -> BlockRef {
    BlockRef { hash: timed.block.hash().unpack(), height: timed.block.number() }
}

fn contract(fields: &[(&str, Vec<u8>)]) -> FixedCellContract {
    FixedCellContract {
        schema_hash: String::new(),
        encoded_bytes: fields.iter().map(|(_, value)| value.len() as u32).sum(),
        fields: fields
            .iter()
            .map(|(name, value)| FixedCellFieldContract {
                name: (*name).into(),
                ty: match value.len() {
                    8 => "u64",
                    16 => "u128",
                    32 => "Hash",
                    _ => unreachable!(),
                }
                .into(),
                width: value.len() as u32,
            })
            .collect(),
    }
}

#[test]
fn concentrated_history_weights_squared_prices_signed_ticks_and_active_liquidity() {
    let asset = |tag: u8| packed::Script::new_builder().code_hash([tag; 32].pack()).hash_type(4u8).build();
    let mut assets = [asset(3), asset(4)];
    assets.sort_by_key(script_hash);
    let key = PoolKey { assets, network: [5; 32], deployment: [6; 32], fee: 30, fee_policy: None, spacing: 60 };
    let creation_input = packed::CellInput::new_builder().previous_output(packed::OutPoint::new([7; 32].pack(), 0)).build();
    let pool_type = key.genesis_script([8; 32].pack(), &creation_input, 0);
    let state_lock = packed::Script::new_builder()
        .code_hash([9; 32].pack())
        .hash_type(4u8)
        .args(Bytes::copy_from_slice(&script_hash(&pool_type)).pack())
        .build();
    let output = packed::CellOutput::new_builder()
        .capacity(64_200_000_000u64)
        .lock(state_lock.clone())
        .type_(Some(pool_type.clone()).pack())
        .build();
    let layout = contract(&key.idle_state_fields(0, [0; 2]));
    let state = |input, revision, tick_index, liquidity: u128, root: [u8; 32]| {
        let price = concentrated_swaps::price_at_tick(tick_index).unwrap();
        let fields = key.idle_state_fields(revision, [0; 2]);
        let bytes = fields
            .into_iter()
            .flat_map(|(name, bytes)| match name {
                "sqrt_price" => price.to_le_bytes().to_vec(),
                "tick_index" => tick_index.to_le_bytes().to_vec(),
                "active_liquidity" => liquidity.to_le_bytes().to_vec(),
                "tick_root" => root.to_vec(),
                "fee_growth_a" => (u128::from(revision) << 80).to_le_bytes().to_vec(),
                "fee_growth_b" => (u128::from(revision) << 84).to_le_bytes().to_vec(),
                _ => bytes,
            })
            .collect::<Vec<_>>();
        TransactionBuilder::default().input(input).output(output.clone()).output_data(Bytes::from(bytes).pack()).build()
    };
    let child = |tx: &TransactionView| packed::CellInput::new_builder().previous_output(packed::OutPoint::new(tx.hash(), 0)).build();
    let genesis = state(creation_input, 0, 4096, 0, [0; 32]);
    let first = state(child(&genesis), 1, 4036, 55, [1; 32]);
    let last = state(child(&first), 2, 4156, 95, [2; 32]);
    let creation = packed::OutPoint::new(genesis.hash(), 0);
    let last_point = packed::OutPoint::new(last.hash(), 0);
    let b0 = block(None, 1, vec![genesis]);
    let b1 = block(Some(&b0), 10, vec![first]);
    let b2 = block(Some(&b1), 13, vec![last]);
    let tip = block(Some(&b2), 20, vec![]);
    let source = PoolSource { network: key.network, pool_type, state_lock, creation, creation_block: reference(&b0) };
    let load = |height| {
        let observed = [&b0, &b1, &b2, &tip][height as usize];
        Ok::<_, PoolHistoryError>(TimedBlock { block: observed.block.clone(), median_millis: observed.median_millis })
    };
    let verified = ConcentratedHistory::replay(&source, &key, &layout, reference(&tip), 3, load).unwrap();
    let window =
        HistoryWindow { start_millis: 10, end_millis: 20, now_millis: 20, max_tip_lag_millis: 0, max_sample_gap_millis: None };
    let quote = verified.quote(reference(&tip), window).unwrap();
    let square = |index| concentrated_swaps::price_at_tick(index).unwrap().pow(2) / (1u128 << 32);
    assert_eq!(quote.average.price_q32 as u128, (square(4036) * 3 + square(4156) * 7) / 10);
    assert_ne!(quote.average.price_q32 as u128, (quote.first.sqrt_price_q32 * 3 + quote.last.sqrt_price_q32 * 7) / 10);
    assert_eq!(quote.average.tick, 24);
    assert_eq!(quote.average.active_liquidity, 83);
    assert_eq!(quote.average.segments, 2);
    assert_eq!(quote.market.network, key.network);
    assert_eq!(quote.market.assets, key.assets.each_ref().map(script_hash));
    assert_eq!(quote.first.tick_root, [1; 32]);
    assert_eq!(quote.last.tick_root, [2; 32]);
    assert_eq!(quote.first.fee_growth_q64, [1 << 80, 1 << 84]);
    assert_eq!(quote.last.fee_growth_q64, [2 << 80, 2 << 84]);
    assert_eq!(quote.last.point, last_point);
    use concentrated_swaps::{Amount, Direction};
    let reverse = verified.quote_direction(reference(&tip), window, Direction::BToA).unwrap();
    let reciprocal = |index| (1u128 << 96) / concentrated_swaps::price_at_tick(index).unwrap().pow(2);
    assert_eq!(u128::from(reverse.average.price_q32), (reciprocal(4036) * 3 + reciprocal(4156) * 7) / 10);
    assert_ne!(u128::from(reverse.average.price_q32), (1u128 << 64) / u128::from(quote.average.price_q32));
    let policy = ConsumerPolicy {
        lookback_millis: 10,
        max_window_age_millis: 3,
        max_tip_lag_millis: 0,
        max_sample_gap_millis: 7,
        min_segments: 2,
        min_mean_depth: 83,
        max_discount_bps: 500,
    };
    let mut trade = ConcentratedExecution {
        execution: Execution {
            market: quote.market,
            predecessor: &last_point,
            tip: reference(&tip),
            now_millis: 20,
            window_end_millis: 20,
            input: 100,
            quoted_output: 100,
        },
        currencies: [quote.market.assets[1], quote.market.assets[0]],
        tick_root: [2; 32],
        amount: Amount::ExactInput { gross: 120, minimum_output: 10 },
    };
    let floor = (100u128 * u128::from(reverse.average.price_q32) * 9_500).div_ceil((1u128 << 32) * 10_000) as u64;
    assert_eq!(check_concentrated(&verified, policy, trade).unwrap().amount, Amount::ExactInput { gross: 120, minimum_output: floor });
    trade.amount = Amount::ExactOutput { output: 100, maximum_input: 120 };
    let cap = (100u128 * (1u128 << 32) * 10_000 / (u128::from(reverse.average.price_q32) * 9_500)) as u64;
    assert_eq!(check_concentrated(&verified, policy, trade).unwrap().amount, Amount::ExactOutput { output: 100, maximum_input: cap });
    assert_eq!(
        check_concentrated(&verified, policy, ConcentratedExecution { tick_root: [1; 32], ..trade }),
        Err(ConsumerError::WrongTickRoot)
    );
    let wrong = |execution| ConcentratedExecution { execution, ..trade };
    assert_eq!(
        check_concentrated(&verified, policy, wrong(Execution { predecessor: &source.creation, ..trade.execution })),
        Err(ConsumerError::WrongPredecessor)
    );
    assert_eq!(
        check_concentrated(&verified, policy, wrong(Execution { tip: reference(&b2), ..trade.execution })),
        Err(ConsumerError::History(PoolHistoryError::SnapshotChanged))
    );
    assert_eq!(
        check_concentrated(&verified, policy, wrong(Execution { now_millis: 24, ..trade.execution })),
        Err(ConsumerError::WindowExpired)
    );
    assert_eq!(
        check_concentrated(&verified, policy, wrong(Execution { input: u128::from(cap + 1), ..trade.execution })),
        Err(ConsumerError::OutputBelowFloor { minimum: 101, quoted: 100 })
    );
    assert_eq!(verified.samples().len(), 3);
    assert_eq!(verified.covered_millis(), 20);
    assert_eq!(
        verified.quote(reference(&tip), HistoryWindow { start_millis: 9, ..window }),
        Err(PoolHistoryError::History(HistoryError::NoLiquidity { sequence: 0 }))
    );
    assert_eq!(verified.quote(reference(&b2), window), Err(PoolHistoryError::SnapshotChanged));
    let short = ConcentratedHistory::replay(&source, &key, &layout, reference(&tip), 1, load).unwrap();
    assert_eq!(short.quote(reference(&tip), window), Err(PoolHistoryError::History(HistoryError::InsufficientHistory)));
    let wrong = PoolKey { fee: 31, ..key };
    assert!(matches!(
        ConcentratedHistory::replay(&source, &wrong, &layout, reference(&tip), 3, load),
        Err(PoolHistoryError::InvalidState)
    ));
}

fn replay(source: &PoolSource, blocks: &[&TimedBlock], retention: usize) -> Result<PoolHistory, PoolHistoryError> {
    let last = blocks.last().unwrap();
    PoolHistory::replay(source, reference(last), retention, |height| {
        let observed = blocks.iter().find(|block| block.block.number() == height).ok_or(PoolHistoryError::BlockRange)?;
        Ok(TimedBlock { block: observed.block.clone(), median_millis: observed.median_millis })
    })
}

#[test]
fn price_replay_resumes_three_blocks_in_a_pool_older_than_the_cold_scan_limit() {
    let fixture = Fixture::new();
    let mut blocks = vec![fixture.first];
    let anchor_height = MAX_REPLAY_BLOCKS + 2;
    let tip_height = anchor_height + 2;
    let change = transition(&fixture.source, &fixture.configuration, Some(&fixture.source.creation), 1, 12, 33);
    for height in 1..=tip_height {
        let transactions = if height == anchor_height + 1 { vec![change.clone()] } else { Vec::new() };
        blocks.push(block(blocks.last(), 10 + height as u64, transactions));
    }
    let anchor = reference(&blocks[anchor_height]);
    let tip = reference(&blocks[tip_height]);
    let load = |height| Ok::<_, PoolHistoryError>(blocks[height as usize].clone());
    assert!(matches!(PoolHistory::replay(&fixture.source, tip, 3, load), Err(PoolHistoryError::BlockRange)));
    let cold = HistoryReplay { tip: anchor, retention: 3, fetch_limit: (tip_height + 1) as u64 };
    let initial = PoolHistory::replay_bounded(&fixture.source, cold, None, load).unwrap();
    let mut visited = Vec::new();
    let warm = HistoryReplay { tip, retention: 3, fetch_limit: 3 };
    let resumed = PoolHistory::replay_bounded(&fixture.source, warm, Some(initial.snapshot()), |height| {
        visited.push(height);
        load(height)
    })
    .unwrap();
    assert_eq!(visited, [anchor.height, anchor.height + 1, tip.height]);
    let full = PoolHistory::replay_bounded(&fixture.source, HistoryReplay { tip, ..cold }, None, load).unwrap();
    assert_eq!(resumed.samples(), full.samples());
    let quote = |history: &PoolHistory| {
        history.quote(tip, initial.covered_millis() - 1, full.covered_millis(), full.covered_millis(), 0).unwrap()
    };
    assert_eq!(quote(&resumed), quote(&full));
    let mut bad = initial.snapshot();
    bad.through += 1;
    assert!(matches!(PoolHistory::replay_bounded(&fixture.source, warm, Some(bad), load), Err(PoolHistoryError::ClockOrder)));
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
