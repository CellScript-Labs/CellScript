use super::*;
use concentrated_pool::{Digest, PoolBalances, PositionOpening};
use concentrated_positions::{quote_principal, FundingChange, TickRange, CENTER_TICK};
use concentrated_settlement::{prepare_swap, receipt_fields, receipt_script, STEPS};
use concentrated_swaps::{price_at_tick, Amount, Direction, Request};
use concentrated_tick_history::{ReplayLimits, TickCheckpoint, TickContracts, TickSnapshot};
use concentrated_tick_index::{RangeLiquidityChange, TickIndex};

const STATE_INPUT: usize = 1;
const STATE_OUTPUT: usize = 2;
const COMPANION: usize = STATE_OUTPUT + 3;

fn script(code: Digest, args: &[u8]) -> packed::Script {
    packed::Script::new_builder().code_hash(code.pack()).hash_type(4u8).args(Bytes::copy_from_slice(args).pack()).build()
}

fn point(tx: &TransactionView) -> packed::OutPoint {
    packed::OutPoint::new(tx.hash(), STATE_OUTPUT as u32)
}

fn packed_fields<'a>(fields: impl IntoIterator<Item = (&'a str, Vec<u8>)>) -> packed::Bytes {
    let data = fields.into_iter().flat_map(|(_, bytes)| bytes).collect::<Vec<_>>();
    Bytes::from(data).pack()
}

fn put_proof(tx: &TransactionView, index: usize, proof: &[u8]) -> TransactionView {
    let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
    witnesses.resize(witnesses.len().max(index + 1), packed::WitnessArgs::default().as_bytes().pack());
    let tape = packed::WitnessArgs::new_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build();
    witnesses[index] = tape.as_bytes().pack();
    tx.as_advanced_builder().set_witnesses(witnesses).build()
}

struct Fixture {
    key: PoolKey,
    source: PoolSource,
    owner: packed::Script,
    first: TimedBlock,
    initial: PoolBalances,
}

impl Fixture {
    fn new() -> Self {
        Self::with_policy(None)
    }

    fn with_policy(fee_policy: Option<concentrated_pool::PoolFeePolicy>) -> Self {
        let mut assets = [script([1; 32], &[0]), script([1; 32], &[1])];
        assets.sort_by_key(script_hash);
        let codes = [[1u8; 32], [2; 32], [3; 32], [4; 32], [5; 32]];
        let key = PoolKey { assets, network: [6; 32], deployment: ckb_blake2b256(&codes.concat()), fee: 30, fee_policy, spacing: 60 };
        let first_input = packed::CellInput::new_builder().previous_output(packed::OutPoint::new([7; 32].pack(), 0)).build();
        let pool_type = key.genesis_script([8; 32].pack(), &first_input, STATE_OUTPUT as u64);
        let state_lock = script([3; 32], &script_hash(&pool_type));
        let initial = PoolBalances {
            price: price_at_tick(CENTER_TICK).unwrap(),
            tick: CENTER_TICK,
            liquidity: 0,
            root: [0; 32],
            principal: [0; 2],
            position_fees: [0; 2],
            protocol_fees: [0; 2],
            growth: [0; 2],
            surplus: [0; 2],
            revision: 0,
        };
        let genesis = Self::transaction(&key, &pool_type, &state_lock, &[first_input], initial, None);
        let first = block(None, 10, vec![genesis.clone()]);
        let source =
            PoolSource { network: key.network, pool_type, state_lock, creation: point(&genesis), creation_block: reference(&first) };
        Self { key, source, owner: script([9; 32], &[]), first, initial }
    }

    fn transaction(
        key: &PoolKey,
        pool_type: &packed::Script,
        state_lock: &packed::Script,
        inputs: &[packed::CellInput],
        next: PoolBalances,
        partner: Option<(packed::CellOutput, packed::Bytes)>,
    ) -> TransactionView {
        let mut outputs = vec![packed::CellOutput::default(); COMPANION + 1];
        let mut data = vec![packed::Bytes::default(); outputs.len()];
        outputs[STATE_OUTPUT] = packed::CellOutput::new_builder()
            .capacity(64_200_000_000u64)
            .lock(state_lock.clone())
            .type_(Some(pool_type.clone()).pack())
            .build();
        data[STATE_OUTPUT] = packed_fields(key.state_fields(next));
        if let Some((out, bytes)) = partner {
            outputs[COMPANION] = out;
            data[COMPANION] = bytes;
        }
        TransactionBuilder::default().inputs(inputs.iter().cloned()).outputs(outputs).outputs_data(data).build()
    }

    fn successor(
        &self,
        previous: &packed::OutPoint,
        next: PoolBalances,
        kind: packed::Script,
        bytes: packed::Bytes,
    ) -> TransactionView {
        let inputs = [
            packed::CellInput::new_builder().previous_output(packed::OutPoint::new([10; 32].pack(), 8)).build(),
            packed::CellInput::new_builder().previous_output(previous.clone()).build(),
        ];
        let companion = packed::CellOutput::new_builder().lock(self.owner.clone()).type_(Some(kind).pack()).build();
        Self::transaction(&self.key, &self.source.pool_type, &self.source.state_lock, &inputs, next, Some((companion, bytes)))
    }

    fn funding(
        &self,
        previous: &packed::OutPoint,
        prior: PoolBalances,
        index: TickIndex,
        bounds: [u64; 2],
    ) -> (TransactionView, PoolBalances, TickIndex) {
        let pool = script_hash(&self.source.pool_type);
        let liquidity = 50_000;
        let opening = PositionOpening { pool, owner: script_hash(&self.owner), boundaries: bounds, liquidity };
        let change = index
            .range_liquidity_update(RangeLiquidityChange {
                range: TickRange::new(bounds[0], bounds[1], self.key.spacing).unwrap(),
                current: prior.tick,
                amount: liquidity,
                funding: FundingChange::Add,
                active_before: prior.liquidity,
                growth: prior.growth,
            })
            .unwrap();
        let prices = bounds.map(|tick| price_at_tick(tick).unwrap());
        let amount = quote_principal(prices, prior.price, liquidity, FundingChange::Add).unwrap();
        let next = PoolBalances {
            liquidity: change.active_after,
            root: change.next_root,
            revision: prior.revision + 1,
            principal: std::array::from_fn(|asset| prior.principal[asset] + u128::from(amount[asset])),
            ..prior
        };
        let mut tx = self.successor(previous, next, opening.script([4; 32].pack(), previous), packed_fields(opening.fields()));
        if prior.revision > 0 {
            tx = put_proof(&tx, STATE_INPUT, &change.position_funding_proof());
        }
        (tx, next, index.apply_range_update(&change).unwrap())
    }

    fn replay(&self, contracts: &TickContracts<'_>, tip: BlockRef, blocks: &[&TimedBlock]) -> Result<TickSnapshot, PoolHistoryError> {
        TickSnapshot::replay(&self.source, &self.key, contracts, tip, |height| {
            let block = blocks.get(height as usize).ok_or(PoolHistoryError::BlockRange)?;
            Ok(TimedBlock { block: block.block.clone(), median_millis: block.median_millis })
        })
    }
}

#[test]
fn replays_funding_and_crossing_witnesses_at_nonzero_coordinates_across_replacement_blocks() {
    let f = Fixture::new();
    let pool = script_hash(&f.source.pool_type);
    let owner = script_hash(&f.owner);
    let request = Request {
        amount: Amount::ExactInput { gross: 2_000, minimum_output: 1 },
        direction: Direction::BToA,
        price_limit: price_at_tick(4216).unwrap(),
        fee_bps: f.key.fee,
        step_limit: STEPS,
    };
    let position = PositionOpening { pool, owner, boundaries: [4036, 4156], liquidity: 50_000 };
    let contracts = TickContracts {
        pool: &contract(&f.key.state_fields(f.initial)),
        position: &contract(&position.fields()),
        receipt: &contract(&receipt_fields(pool, owner, request)),
        reserve_code: [2; 32].pack(),
        position_code: [4; 32].pack(),
        receipt_code: [5; 32].pack(),
        fee_claim_code: None,
        range_claim_code: None,
        extension_code: None,
        range_receipts: None,
    };
    let empty = TickIndex::reconstruct(pool, [0; 32], []).unwrap();
    let (opened, first, index) = f.funding(&f.source.creation, f.initial, empty, position.boundaries);
    let (funded, active, index) = f.funding(&point(&opened), first, index, [4156, 4276]);
    let index_before = index.swap_ticks().to_vec();
    let plan = prepare_swap(pool, active, index, request).unwrap();
    assert_eq!(plan.crossings, [4156]);
    let received = f.successor(
        &point(&funded),
        plan.successor,
        receipt_script(pool, &point(&funded), contracts.receipt_code.clone()),
        packed_fields(receipt_fields(pool, owner, request)),
    );
    let swap_witness = received.inputs().len().max(received.outputs().len()) + STATE_OUTPUT;
    let swapped = put_proof(&received, swap_witness, &plan.proof);
    let funding_block = block(Some(&f.first), 20, vec![opened.clone(), funded.clone()]);
    let first_tip = block(Some(&funding_block), 30, vec![swapped.clone()]);
    let alternative = block(Some(&funding_block), 31, vec![]);
    let replacement = block(Some(&alternative), 40, vec![swapped.clone()]);
    let accepted = f.replay(&contracts, reference(&first_tip), &[&f.first, &funding_block, &first_tip]).unwrap();
    let reverted = f.replay(&contracts, reference(&alternative), &[&f.first, &funding_block, &alternative]).unwrap();
    let included = f.replay(&contracts, reference(&replacement), &[&f.first, &funding_block, &alternative, &replacement]).unwrap();
    assert_eq!(reverted.state, point(&funded));
    assert_eq!(reverted.balances, active);
    assert_eq!(reverted.index.swap_ticks(), index_before);
    assert_eq!(accepted.balances, plan.successor);
    assert_eq!(accepted.index.swap_ticks(), plan.index.swap_ticks());
    assert_eq!(included.state, point(&swapped));
    assert_eq!(included.index.swap_ticks(), accepted.index.swap_ticks());
    assert_ne!(included.tip, accepted.tip);
    let pages = ReplayLimits { window_blocks: 2, max_windows: 2 };
    let cold = TickSnapshot::replay_paginated(&f.source, &f.key, &contracts, reference(&first_tip), pages, |height| {
        Ok::<_, PoolHistoryError>([&f.first, &funding_block, &first_tip][height as usize].clone())
    })
    .unwrap();
    assert_eq!(cold.state, accepted.state);
    assert_eq!(cold.balances, accepted.balances);
    assert!(cold.index.initialized().eq(accepted.index.initialized()));

    let other_funding = block(Some(&f.first), 21, vec![]);
    let fork = block(Some(&other_funding), 31, vec![]);
    let spliced = TickSnapshot::replay_paginated(&f.source, &f.key, &contracts, reference(&fork), pages, |height| {
        Ok::<_, PoolHistoryError>([&f.first, &funding_block, &fork][height as usize].clone())
    });
    assert!(matches!(spliced, Err(PoolHistoryError::BlockRange)));

    assert!(matches!(
        f.replay(&contracts, reference(&first_tip), &[&f.first, &funding_block, &alternative]),
        Err(PoolHistoryError::BlockRange)
    ));

    let wrong = TickContracts { receipt_code: [42; 32].pack(), ..contracts.clone() };
    assert!(matches!(f.replay(&wrong, reference(&f.first), &[&f.first]), Err(PoolHistoryError::TickDeployment)));
    let mut modified = plan.proof.clone();
    modified[1034] ^= 1;
    let changed_swap = put_proof(&received, swap_witness, &modified);
    assert_eq!(swapped.hash(), changed_swap.hash());
    let bad_tip = block(Some(&funding_block), 35, vec![changed_swap]);
    assert!(matches!(
        f.replay(&contracts, reference(&bad_tip), &[&f.first, &funding_block, &bad_tip]),
        Err(PoolHistoryError::TickTransition { revision: 3 })
    ));
    let unsupported = put_proof(&funded, STATE_INPUT, &[0; 1188]);
    assert_eq!(funded.hash(), unsupported.hash());
    let bad_funding = block(Some(&f.first), 25, vec![opened, unsupported]);
    assert!(matches!(
        f.replay(&contracts, reference(&bad_funding), &[&f.first, &bad_funding]),
        Err(PoolHistoryError::TickTransition { revision: 2 })
    ));
}

#[test]
fn resumes_nonempty_on_disk_checkpoint_past_the_genesis_replay_limit() {
    let f = Fixture::new();
    let pool = script_hash(&f.source.pool_type);
    let owner = script_hash(&f.owner);
    let opening = PositionOpening { pool, owner, boundaries: [4036, 4156], liquidity: 50_000 };
    let request = Request {
        amount: Amount::ExactInput { gross: 2_000, minimum_output: 1 },
        direction: Direction::BToA,
        price_limit: price_at_tick(4216).unwrap(),
        fee_bps: f.key.fee,
        step_limit: STEPS,
    };
    let contracts = TickContracts {
        pool: &contract(&f.key.state_fields(f.initial)),
        position: &contract(&opening.fields()),
        receipt: &contract(&receipt_fields(pool, owner, request)),
        reserve_code: [2; 32].pack(),
        position_code: [4; 32].pack(),
        receipt_code: [5; 32].pack(),
        fee_claim_code: None,
        range_claim_code: None,
        extension_code: None,
        range_receipts: None,
    };
    let empty = TickIndex::reconstruct(pool, [0; 32], []).unwrap();
    let (opened, balances, index) = f.funding(&f.source.creation, f.initial, empty, opening.boundaries);
    let mut blocks = vec![
        TimedBlock { block: f.first.block.clone(), median_millis: f.first.median_millis },
        block(Some(&f.first), 11, vec![opened.clone()]),
    ];
    let append_empty_blocks = |blocks: &mut Vec<TimedBlock>, end| {
        for height in blocks.len() as u64..=end {
            let header = HeaderBuilder::default()
                .number(height)
                .parent_hash(blocks.last().unwrap().block.hash())
                .epoch(EpochNumberWithFraction::new(height / 10, height % 10, 10))
                .build();
            blocks.push(TimedBlock { block: BlockBuilder::default().header(header).build(), median_millis: 10 + height });
        }
    };
    let tip_height = MAX_REPLAY_BLOCKS as u64 + 1;
    append_empty_blocks(&mut blocks, tip_height);
    let checkpoint_height = MAX_REPLAY_BLOCKS - 1;
    let mut fetches = Vec::new();
    let tip = reference(blocks.last().unwrap());
    let initial = {
        let mut fetch = |height| {
            fetches.push(height);
            let block = &blocks[height as usize];
            Ok::<_, PoolHistoryError>(TimedBlock { block: block.block.clone(), median_millis: block.median_millis })
        };
        assert!(matches!(TickSnapshot::replay(&f.source, &f.key, &contracts, tip, &mut fetch), Err(PoolHistoryError::BlockRange)));
        TickSnapshot::replay(&f.source, &f.key, &contracts, reference(&blocks[checkpoint_height]), &mut fetch).unwrap()
    };
    assert_eq!(fetches.len(), MAX_REPLAY_BLOCKS);

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("ticks.bin");
    initial.save_checkpoint(&path).unwrap();
    drop(initial);

    fetches.clear();
    let mut fetch = |height| {
        fetches.push(height);
        let block = &blocks[height as usize];
        Ok::<_, PoolHistoryError>(TimedBlock { block: block.block.clone(), median_millis: block.median_millis })
    };
    let restored = TickSnapshot::resume(&f.source, &f.key, &contracts, tip, TickCheckpoint::load(&path).unwrap(), &mut fetch).unwrap();
    assert_eq!(restored.tip, tip);
    assert_eq!(restored.state, point(&opened));
    assert_eq!(restored.balances, balances);
    assert!(restored.index.initialized().eq(index.initialized()));
    assert_eq!(fetches, [1, checkpoint_height as u64, MAX_REPLAY_BLOCKS as u64, tip_height]);
    let replay = ReplayLimits { window_blocks: MAX_REPLAY_BLOCKS as u64, max_windows: 2 };
    let mut fetched = Vec::new();
    let cold = {
        let mut load = |height| {
            fetched.push(height);
            Ok::<_, PoolHistoryError>(blocks[height as usize].clone())
        };
        let under_budget = ReplayLimits { max_windows: 1, ..replay };
        assert!(matches!(
            TickSnapshot::replay_paginated(&f.source, &f.key, &contracts, tip, under_budget, &mut load),
            Err(PoolHistoryError::BlockRange)
        ));
        TickSnapshot::replay_paginated(&f.source, &f.key, &contracts, tip, replay, &mut load).unwrap()
    };
    fetched.sort_unstable();
    assert_eq!(fetched, (0..=tip_height).collect::<Vec<_>>());
    assert_eq!(cold.tip, tip);
    assert_eq!(cold.state, restored.state);
    assert_eq!(cold.balances, restored.balances);
    assert!(cold.index.initialized().eq(restored.index.initialized()));

    let long_tip_height = checkpoint_height as u64 + MAX_REPLAY_BLOCKS as u64 + 1;
    append_empty_blocks(&mut blocks, long_tip_height);
    let long_tip = reference(blocks.last().unwrap());
    let pages = ReplayLimits { window_blocks: 257, max_windows: 17 };
    let too_few_pages = ReplayLimits { max_windows: 16, ..pages };
    assert!(matches!(
        TickSnapshot::resume_paginated(
            &f.source,
            &f.key,
            &contracts,
            long_tip,
            TickCheckpoint::load(&path).unwrap(),
            too_few_pages,
            |_| -> Result<TimedBlock, PoolHistoryError> { panic!("out-of-budget resume fetched a block") }
        ),
        Err(PoolHistoryError::BlockRange)
    ));
    let mut resumed_heights = Vec::new();
    let recovered = TickSnapshot::resume_paginated(
        &f.source,
        &f.key,
        &contracts,
        long_tip,
        TickCheckpoint::load(&path).unwrap(),
        pages,
        |height| {
            resumed_heights.push(height);
            Ok::<_, PoolHistoryError>(blocks[height as usize].clone())
        },
    )
    .unwrap();
    resumed_heights.sort_unstable();
    assert_eq!(resumed_heights, std::iter::once(1).chain(checkpoint_height as u64..=long_tip_height).collect::<Vec<_>>());
    assert_eq!(recovered.tip, long_tip);
    assert_eq!((recovered.state, recovered.balances), (cold.state, cold.balances));
    assert!(recovered.index.initialized().eq(cold.index.initialized()));

    let mut bytes = std::fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert!(TickCheckpoint::load(&path).is_err());
    let checksum_at = bytes.iter().position(|&byte| byte == b'\n').unwrap() + 1;
    let (checksum, payload) = bytes[checksum_at..].split_at_mut(32);
    checksum.copy_from_slice(&ckb_blake2b256(payload));
    std::fs::write(&path, &bytes).unwrap();
    let repaired_checksum = TickCheckpoint::load(&path).unwrap();
    let load = |height: u64| {
        let block = &blocks[height as usize];
        Ok::<_, PoolHistoryError>(TimedBlock { block: block.block.clone(), median_millis: block.median_millis })
    };
    assert!(matches!(
        TickSnapshot::resume(&f.source, &f.key, &contracts, tip, repaired_checksum, load),
        Err(PoolHistoryError::TickCheckpoint)
    ));
}

#[test]
fn governed_history_replays_the_applied_rate_within_the_pool_ceiling() {
    use concentrated_settlement::{governed_receipt_fields, governed_swap_proof};

    let f = Fixture::with_policy(Some(concentrated_pool::PoolFeePolicy::Governed([12; 32])));
    let pool = script_hash(&f.source.pool_type);
    let owner = script_hash(&f.owner);
    let request = Request {
        amount: Amount::ExactInput { gross: 2_000, minimum_output: 1 },
        direction: Direction::BToA,
        price_limit: price_at_tick(4196).unwrap(),
        fee_bps: 12,
        step_limit: STEPS,
    };
    let position = PositionOpening { pool, owner, boundaries: [4036, 4156], liquidity: 50_000 };
    let order = governed_receipt_fields(pool, owner, request);
    let contracts = TickContracts {
        pool: &contract(&f.key.state_fields(f.initial)),
        position: &contract(&position.fields()),
        receipt: &contract(&order),
        reserve_code: [2; 32].pack(),
        position_code: [4; 32].pack(),
        receipt_code: [5; 32].pack(),
        fee_claim_code: None,
        range_claim_code: None,
        extension_code: None,
        range_receipts: None,
    };
    let empty = TickIndex::reconstruct(pool, [0; 32], []).unwrap();
    let (opened, first, index) = f.funding(&f.source.creation, f.initial, empty, position.boundaries);
    let (funded, active, index) = f.funding(&point(&opened), first, index, [4156, 4276]);
    let plan = prepare_swap(pool, active, index, request).unwrap();
    assert_eq!(plan.crossings, [4156]);
    let candidate = f.successor(
        &point(&funded),
        plan.successor,
        receipt_script(pool, &point(&funded), contracts.receipt_code.clone()),
        packed_fields(order),
    );
    let slot = candidate.inputs().len().max(candidate.outputs().len()) + STATE_OUTPUT;
    let funding = block(Some(&f.first), 20, vec![opened, funded]);
    let swapped = put_proof(&candidate, slot, &governed_swap_proof(4, 12, &plan.proof));
    let admitted = block(Some(&funding), 30, vec![swapped.clone()]);
    let replay = f.replay(&contracts, reference(&admitted), &[&f.first, &funding, &admitted]).unwrap();
    assert_eq!(replay.state, point(&swapped));
    assert_eq!(replay.balances, plan.successor);

    let changed = put_proof(&candidate, slot, &governed_swap_proof(4, f.key.fee + 1, &plan.proof));
    let invalid = block(Some(&funding), 31, vec![changed]);
    assert!(matches!(
        f.replay(&contracts, reference(&invalid), &[&f.first, &funding, &invalid]),
        Err(PoolHistoryError::TickTransition { revision: 3 })
    ));
}
