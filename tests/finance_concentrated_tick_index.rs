//! Independent full-tree model and VM checks for authenticated tick paths.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

use std::{collections::BTreeMap, fmt::Write, fs, path::Path, process::Command};

use cellscript::{strip_vm_abi_trailer, CompileOptions, EntryWitnessArg as Arg};
use ckb_testtool::{
    ckb_hash::blake2b_256,
    ckb_types::{bytes::Bytes, packed, prelude::*},
};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;
#[path = "../examples/finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../examples/finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../examples/finance_client/concentrated_tick_index.rs"]
mod concentrated_tick_index;

#[path = "support/finance_concentrated_position_accounting.rs"]
mod position_accounting;

use concentrated_tick_index::{IndexError, TickIndex};

const LEVELS: usize = 14;
const LAST_TICK: usize = 8192;
const MAX_CYCLES: u64 = 2_000_000;
const EMPTY_HASH: Digest = [0; 32];
const POOL: Digest = [4; 32];
type Digest = [u8; 32];
type Proof = [Digest; LEVELS];

#[derive(Clone, Copy, Default)]
struct Tick {
    gross: u128,
    net: u128,
    negative: bool,
    growth_a: u128,
    growth_b: u128,
}

impl Tick {
    fn example(index: usize) -> Self {
        Self {
            gross: 1_000_000_000_000 - index as u128,
            net: (2 * index + 1) as u128,
            negative: !index.is_multiple_of(2),
            growth_a: u128::MAX - index as u128,
            growth_b: (index as u128) << 64,
        }
    }

    fn bytes(self) -> Vec<u8> {
        let mut bytes = self.gross.to_le_bytes().to_vec();
        bytes.extend(self.net.to_le_bytes());
        bytes.push(u8::from(self.negative));
        bytes.extend(self.growth_a.to_le_bytes());
        bytes.extend(self.growth_b.to_le_bytes());
        bytes
    }

    fn hash(self, index: usize, pool: Digest) -> Digest {
        let mut preimage = vec![0];
        preimage.extend_from_slice(&pool);
        preimage.extend_from_slice(&(index as u64).to_le_bytes());
        preimage.extend(self.bytes());
        blake2b_256(preimage)
    }
}

struct Index {
    ticks: BTreeMap<usize, Tick>,
    rows: Vec<Vec<Digest>>,
}

impl Index {
    fn new(ticks: BTreeMap<usize, Tick>) -> Self {
        let mut leaves = vec![EMPTY_HASH; 1 << LEVELS];
        for (&index, &tick) in &ticks {
            leaves[index] = tick.hash(index, POOL);
        }
        let mut rows = vec![leaves];
        for _ in 0..LEVELS {
            let mut parents = Vec::new();
            for children in rows.last().unwrap().chunks_exact(2) {
                let mut hash = EMPTY_HASH;
                if children != [EMPTY_HASH, EMPTY_HASH] {
                    let preimage = [&[1u8][..], &children[0], &children[1]].concat();
                    hash = blake2b_256(preimage);
                }
                parents.push(hash);
            }
            rows.push(parents);
        }
        Self { ticks, rows }
    }

    fn root(&self) -> Digest {
        self.rows[LEVELS][0]
    }

    fn proof(&self, index: usize) -> Proof {
        std::array::from_fn(|height| self.rows[height][(index >> height) ^ 1])
    }

    fn at(&self, index: usize) -> Tick {
        self.ticks.get(&index).copied().unwrap_or_default()
    }

    fn changed(&self, index: usize, tick: Tick) -> Self {
        let mut ticks = self.ticks.clone();
        if tick.gross == 0 {
            ticks.remove(&index);
        } else {
            ticks.insert(index, tick);
        }
        Self::new(ticks)
    }

    fn nearest(&self, pivot: usize, increasing: bool) -> Option<usize> {
        if increasing {
            self.ticks.range((pivot + 1)..).next().map(|(&index, _)| index)
        } else {
            self.ticks.range(..pivot).next_back().map(|(&index, _)| index)
        }
    }

    fn sdk_leaves(&self) -> impl DoubleEndedIterator<Item = (u64, concentrated_tick_index::Tick)> + '_ {
        self.ticks.iter().map(|(&index, tick)| {
            let magnitude = i64::try_from(tick.net).unwrap();
            let net = if tick.negative { -magnitude } else { magnitude };
            (index as u64, concentrated_tick_index::Tick { gross: tick.gross, net, growth_outside: [tick.growth_a, tick.growth_b] })
        })
    }
}

#[derive(Clone)]
struct Case {
    label: &'static str,
    entry: &'static str,
    args: Vec<Arg>,
    accepts: bool,
    cells: Option<CellDataTransition>,
}

#[derive(Clone)]
struct CellDataTransition {
    before: [Vec<u8>; 2],
    after: [Vec<u8>; 2],
}

impl Case {
    fn with_witness(&self, payload: Vec<u8>) -> ckb_script_runner::CkbVmFixture {
        let Some(cells) = &self.cells else { return fixture(payload) };
        let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 2, 2);
        for (cell, data) in fixture.inputs.iter_mut().zip(&cells.before).chain(fixture.outputs.iter_mut().zip(&cells.after)) {
            cell.data = Bytes::copy_from_slice(data);
        }
        let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
        fixture.current_type_script_input_indices = vec![0];
        fixture.witnesses = vec![witness.as_bytes(), Bytes::new()];
        fixture
    }
}

#[derive(Clone, Copy)]
struct RangeChange {
    bounds: [usize; 2],
    current: usize,
    spacing: u64,
    amount: u128,
    increase: bool,
    active: u128,
    growth: [u128; 2],
}

impl RangeChange {
    fn after_tick(self, before: Tick, index: usize) -> Tick {
        let amount = i128::try_from(self.amount).unwrap();
        let change = if self.increase { amount } else { -amount };
        let gross = u128::try_from(i128::try_from(before.gross).unwrap() + change).unwrap();
        if gross == 0 {
            return Tick::default();
        }
        let before_net = i128::try_from(before.net).unwrap() * if before.negative { -1 } else { 1 };
        let net = before_net + if index == self.bounds[0] { change } else { -change };
        let [growth_a, growth_b] = if before.gross > 0 {
            [before.growth_a, before.growth_b]
        } else if index <= self.current {
            self.growth
        } else {
            [0, 0]
        };
        Tick { gross, net: net.unsigned_abs(), negative: net < 0, growth_a, growth_b }
    }

    fn next_active(self) -> u128 {
        let [lower, upper] = self.bounds;
        if !(lower..upper).contains(&self.current) {
            return self.active;
        }
        if self.increase {
            self.active + self.amount
        } else {
            self.active - self.amount
        }
    }

    fn wire_arguments(self, active_after: u128) -> Arg {
        let mut bytes = Vec::new();
        for number in [self.bounds[0] as u64, self.bounds[1] as u64, self.current as u64, self.spacing] {
            bytes.extend(number.to_le_bytes());
        }
        bytes.extend(self.amount.to_le_bytes());
        bytes.push(u8::from(self.increase));
        for number in [self.active, active_after, self.growth[0], self.growth[1]] {
            bytes.extend(number.to_le_bytes());
        }
        Arg::Bytes(bytes)
    }
}

fn proof_arg(proof: Proof) -> Arg {
    Arg::Bytes(proof.into_iter().flatten().collect())
}

fn range_case(label: &'static str, before: &Index, change: RangeChange, after_ticks: [Tick; 2]) -> Case {
    let [lower, upper] = change.bounds;
    let intermediate = before.changed(lower, after_ticks[0]);
    let next = intermediate.changed(upper, after_ticks[1]);
    Case {
        label,
        entry: "range",
        args: vec![
            Arg::Hash(POOL),
            change.wire_arguments(change.next_active()),
            Arg::Bytes(before.at(lower).bytes()),
            Arg::Bytes(after_ticks[0].bytes()),
            proof_arg(before.proof(lower)),
            Arg::Bytes(before.at(upper).bytes()),
            Arg::Bytes(after_ticks[1].bytes()),
            proof_arg(intermediate.proof(upper)),
            Arg::Hash(before.root()),
            Arg::Hash(intermediate.root()),
            Arg::Hash(next.root()),
        ],
        accepts: true,
        cells: None,
    }
}

fn sdk_range_case(label: &'static str, before: &Index, change: RangeChange, after_ticks: [Tick; 2]) -> Case {
    use concentrated_positions::{FundingChange, TickRange};

    let expected = range_case(label, before, change, after_ticks);
    let index = TickIndex::reconstruct(POOL, before.root(), before.sdk_leaves()).unwrap();
    let proof = index
        .range_liquidity_update(concentrated_tick_index::RangeLiquidityChange {
            range: TickRange::new(change.bounds[0] as u64, change.bounds[1] as u64, change.spacing).unwrap(),
            current: change.current as u64,
            amount: u64::try_from(change.amount).unwrap(),
            funding: if change.increase { FundingChange::Add } else { FundingChange::Remove },
            active_before: u64::try_from(change.active).unwrap(),
            growth: change.growth,
        })
        .unwrap_or_else(|| panic!("SDK rejected {label}"));
    let args = vec![
        Arg::Hash(POOL),
        change.wire_arguments(u128::from(proof.active_after)),
        Arg::Bytes(proof.lower.before.tick.packed_bytes().to_vec()),
        Arg::Bytes(proof.lower.after.packed_bytes().to_vec()),
        proof_arg(proof.lower.before.siblings),
        Arg::Bytes(proof.upper.before.tick.packed_bytes().to_vec()),
        Arg::Bytes(proof.upper.after.packed_bytes().to_vec()),
        proof_arg(proof.upper.before.siblings),
        Arg::Hash(proof.prior_root),
        Arg::Hash(proof.intermediate_root),
        Arg::Hash(proof.next_root),
    ];
    assert_eq!(args, expected.args, "SDK and independent full-tree model disagree on {label}");
    let [lower, upper] = change.bounds;
    let intermediate = before.changed(lower, after_ticks[0]);
    let wire: Vec<_> = [(before, lower, after_ticks[0]), (&intermediate, upper, after_ticks[1])]
        .into_iter()
        .flat_map(|(tree, index, after)| {
            tree.at(index).bytes().into_iter().chain(after.bytes()).chain(tree.proof(index).into_iter().flatten())
        })
        .chain(intermediate.root())
        .collect();
    assert_eq!(proof.position_funding_proof().as_slice(), wire, "funding proof bytes differ on {label}");
    Case { args, ..expected }
}

fn range_cases(dense: &Index) -> Vec<Case> {
    let empty = Index::new(BTreeMap::new());
    let open =
        RangeChange { bounds: [4036, 4156], current: 4096, spacing: 60, amount: 9, increase: true, active: 0, growth: [1 << 100, 7] };
    let successor = |tree: &Index, change: RangeChange| change.bounds.map(|index| change.after_tick(tree.at(index), index));
    let [lower, upper] = open.bounds;
    let first_ticks = successor(&empty, open);
    let first = empty.changed(lower, first_ticks[0]).changed(upper, first_ticks[1]);
    let crossed = first.changed(upper, Tick { growth_a: open.growth[0], growth_b: open.growth[1], ..first.at(upper) });
    let overlap = RangeChange { bounds: [4156, 4216], current: 4156, active: 0, amount: 9, growth: [1 << 101, 11], ..open };
    let second_ticks = successor(&crossed, overlap);
    let second = crossed.changed(overlap.bounds[0], second_ticks[0]).changed(overlap.bounds[1], second_ticks[1]);
    let remove_first = RangeChange { current: 4156, active: 9, increase: false, growth: overlap.growth, ..open };
    let removal = successor(&second, remove_first);
    let remove_both = RangeChange { active: 9, increase: false, ..open };
    let full = RangeChange { bounds: [0, LAST_TICK], spacing: 4096, amount: 1_000_000_000_000, ..open };
    let below = RangeChange { bounds: [3976, 4036], amount: 11, ..open };
    let flip = RangeChange { amount: 10, ..overlap };
    let reinvest = RangeChange { amount: 4, active: 9, growth: [1 << 101, 13], ..open };
    let adjacent = RangeChange { bounds: [4096, 4097], spacing: 1, ..open };
    let dense_change = RangeChange { growth: [u128::MAX; 2], ..adjacent };
    let mut cases = vec![
        sdk_range_case("initialize both endpoints around the current tick", &empty, open, first_ticks),
        sdk_range_case("shared endpoint cancels to canonical zero net", &crossed, overlap, second_ticks),
        sdk_range_case("shared endpoint reverses sign with nonzero gross", &crossed, flip, successor(&crossed, flip)),
        sdk_range_case("adding to the same range preserves both outside balances", &first, reinvest, successor(&first, reinvest)),
        sdk_range_case("remove the lower leaf and preserve the shared upper leaf", &second, remove_first, removal),
        sdk_range_case("clear both leaves and the last active position", &first, remove_both, successor(&first, remove_both)),
        sdk_range_case("below-market range initializes both outside balances", &empty, below, successor(&empty, below)),
        sdk_range_case("maximum liquidity and full width", &empty, full, successor(&empty, full)),
        sdk_range_case("adjacent endpoints share a parent", &empty, adjacent, successor(&empty, adjacent)),
        sdk_range_case(
            "adjacent endpoints preserve all other initialized leaves",
            dense,
            dense_change,
            successor(dense, dense_change),
        ),
    ];

    let mut wrong_growth = first_ticks;
    wrong_growth[0].growth_a -= 1;
    let mut wrong_net = first_ticks;
    wrong_net[1].negative = false;
    let mut wrong_gross = first_ticks;
    wrong_gross[1].gross += 1;
    for (label, result) in [
        ("valid roots with incorrect initialization growth", wrong_growth),
        ("valid roots with incorrect upper net direction", wrong_net),
        ("valid roots with incorrect upper gross change", wrong_gross),
    ] {
        let mut case = range_case(label, &empty, open, result);
        case.accepts = false;
        cases.push(case);
    }
    let mut changed_growth = successor(&first, reinvest);
    changed_growth[1].growth_b += 1;
    let mut changed_growth = range_case("valid roots that overwrite an existing fee balance", &first, reinvest, changed_growth);
    changed_growth.accepts = false;
    cases.push(changed_growth);

    let invalid_change = [
        ("unverified active liquidity", open, 8),
        ("zero delta in the two-update path", RangeChange { amount: 0, ..open }, 0),
        ("spacing misalignment", RangeChange { spacing: 7, ..open }, 9),
        ("invalid current tick", RangeChange { current: LAST_TICK + 1, ..open }, 0),
        ("duplicate endpoint", RangeChange { bounds: [lower, lower], ..open }, 0),
        ("reversed endpoints", RangeChange { bounds: [upper, lower], ..open }, 0),
        ("amount beyond admitted range", RangeChange { amount: full.amount + 1, ..open }, full.amount),
    ];
    for (label, input, next_active) in invalid_change {
        let mut case = range_case(label, &empty, open, first_ticks);
        case.args[1] = input.wire_arguments(next_active);
        case.accepts = false;
        cases.push(case);
    }

    for (label, offset, arg) in [
        ("upper path from the predecessor instead of the intermediate", 7, proof_arg(empty.proof(upper))),
        ("stale intermediate root", 9, Arg::Hash(empty.root())),
        ("successor omits the upper update", 10, Arg::Hash(empty.changed(lower, first_ticks[0]).root())),
        ("different pool", 0, Arg::Hash([7; 32])),
    ] {
        let mut case = range_case(label, &empty, open, first_ticks);
        case.args[offset] = arg;
        case.accepts = false;
        cases.push(case);
    }
    cases
}

fn update_case(label: &'static str, before: &Index, after: &Index, index: usize) -> Case {
    Case {
        label,
        entry: "update",
        args: vec![
            Arg::Hash(POOL),
            Arg::U64(index as u64),
            Arg::Bytes(before.at(index).bytes()),
            Arg::Bytes(after.at(index).bytes()),
            proof_arg(before.proof(index)),
            Arg::Hash(before.root()),
            Arg::Hash(after.root()),
        ],
        accepts: true,
        cells: None,
    }
}

fn nearest_case(label: &'static str, tree: &Index, pivot: usize, candidate: usize, increasing: bool) -> Case {
    Case {
        label,
        entry: "nearest",
        args: vec![
            Arg::Hash(POOL),
            Arg::Hash(tree.root()),
            Arg::U64(pivot as u64),
            Arg::Bytes(tree.at(pivot).bytes()),
            proof_arg(tree.proof(pivot)),
            Arg::U64(candidate as u64),
            Arg::Bytes(tree.at(candidate).bytes()),
            proof_arg(tree.proof(candidate)),
            Arg::Bool(increasing),
        ],
        accepts: tree.nearest(pivot, increasing) == Some(candidate),
        cells: None,
    }
}

fn none_case(tree: &Index, pivot: usize, increasing: bool) -> Case {
    Case {
        label: "no tick in direction",
        entry: "none",
        args: vec![
            Arg::Hash(POOL),
            Arg::Hash(tree.root()),
            Arg::U64(pivot as u64),
            Arg::Bytes(tree.at(pivot).bytes()),
            proof_arg(tree.proof(pivot)),
            Arg::Bool(increasing),
        ],
        accepts: tree.nearest(pivot, increasing).is_none(),
        cells: None,
    }
}

fn sdk_boundary(label: &'static str, sdk: &TickIndex, oracle: &Index, pivot: usize, increasing: bool) -> Case {
    let proof = sdk.boundary(pivot as u64, increasing).unwrap();
    assert_eq!(proof.pivot.index, pivot as u64);
    assert_eq!(proof.pivot.tick.packed_bytes().as_slice(), oracle.at(pivot).bytes());
    assert_eq!(proof.pivot.siblings, oracle.proof(pivot));
    assert_eq!(proof.next.as_ref().map(|next| next.index), oracle.nearest(pivot, increasing).map(|next| next as u64));
    let mut args = vec![
        Arg::Hash(POOL),
        Arg::Hash(oracle.root()),
        Arg::U64(proof.pivot.index),
        Arg::Bytes(proof.pivot.tick.packed_bytes().to_vec()),
        proof_arg(proof.pivot.siblings),
    ];
    let entry = if let Some(next) = proof.next {
        assert_eq!(next.tick.packed_bytes().as_slice(), oracle.at(next.index as usize).bytes());
        assert_eq!(next.siblings, oracle.proof(next.index as usize));
        args.extend([Arg::U64(next.index), Arg::Bytes(next.tick.packed_bytes().to_vec()), proof_arg(next.siblings)]);
        "nearest"
    } else {
        "none"
    };
    args.push(Arg::Bool(increasing));
    Case { label, entry, args, accepts: true, cells: None }
}

#[test]
fn sdk_requires_complete_canonical_leaves_for_the_observed_root() {
    let index = Index::new([0, 63, 64, LAST_TICK].map(|index| (index, Tick::example(index))).into());
    let reconstructed = TickIndex::reconstruct(POOL, index.root(), index.sdk_leaves().rev().collect::<Vec<_>>()).unwrap();
    assert!(reconstructed.matches(POOL, index.root()));
    assert!(reconstructed.initialized().eq(index.sdk_leaves()));
    let range = concentrated_positions::TickRange::new(0, LAST_TICK as u64, 1).unwrap();
    let expected_fee_proof = [0, LAST_TICK]
        .into_iter()
        .flat_map(|boundary| index.at(boundary).bytes().into_iter().chain(index.proof(boundary).into_iter().flatten()))
        .collect::<Vec<_>>();
    assert_eq!(reconstructed.position_fee_proof(range).as_slice(), expected_fee_proof);
    let descending = reconstructed.swap_boundary(64, false).unwrap();
    let current = descending.next.as_ref().unwrap();
    assert_eq!(current, &descending.pivot);
    let prior = index.at(64);
    let growth = [u128::MAX, prior.growth_b + 25];
    let expected = Tick { growth_a: 64, growth_b: 25, ..prior };
    let (crossed, after_cross) = reconstructed.cross(current, growth).unwrap();
    assert_eq!(crossed.packed_bytes().as_slice(), expected.bytes());
    assert_eq!(after_cross.root_hash(), index.changed(64, expected).root());
    assert!(after_cross.cross(current, growth).is_none());
    let update = after_cross
        .range_liquidity_update(concentrated_tick_index::RangeLiquidityChange {
            range: concentrated_positions::TickRange::new(64, LAST_TICK as u64, 1).unwrap(),
            current: 64,
            amount: 20,
            funding: concentrated_positions::FundingChange::Add,
            active_before: 0,
            growth: [u128::MAX; 2],
        })
        .unwrap();
    let completed = after_cross.apply_range_update(&update).unwrap();
    assert!(completed.matches(POOL, update.next_root));
    assert_eq!(completed.boundary(64, false).unwrap().pivot.tick, update.lower.after);

    assert_eq!(reconstructed.swap_ticks().iter().map(|tick| tick.index).collect::<Vec<_>>(), [0, 63, 64, LAST_TICK as u64]);
    assert!(matches!(
        TickIndex::reconstruct(POOL, index.root(), index.sdk_leaves().filter(|(index, _)| *index != 64)),
        Err(IndexError::RootMismatch { .. })
    ));
    assert!(matches!(TickIndex::reconstruct([8; 32], index.root(), index.sdk_leaves()), Err(IndexError::RootMismatch { .. })));
    let (at, tick) = index.sdk_leaves().next().unwrap();
    assert!(matches!(TickIndex::reconstruct(POOL, index.root(), [(at, tick); 2]), Err(IndexError::DuplicateTick(0))));
    assert!(matches!(
        TickIndex::reconstruct(POOL, index.root(), [(at, concentrated_tick_index::Tick::default())]),
        Err(IndexError::InvalidLiquidity(0))
    ));
    assert!(matches!(
        TickIndex::reconstruct(POOL, index.root(), [(at, concentrated_tick_index::Tick { net: i64::MIN, ..tick })]),
        Err(IndexError::InvalidLiquidity(0))
    ));
    let outside = LAST_TICK as u64 + 1;
    assert_eq!(reconstructed.boundary(outside, true), Err(IndexError::TickOutsideDomain(outside)));
    assert!(matches!(TickIndex::reconstruct(POOL, index.root(), [(outside, tick)]), Err(IndexError::TickOutsideDomain(_))));
}

fn cases() -> Vec<Case> {
    let empty = Index::new(BTreeMap::new());
    let single = empty.changed(0, Tick::example(0));
    let sparse = Index::new([0, 63, 64, 110, 120, 2048, LAST_TICK].map(|index| (index, Tick::example(index))).into());
    let dense = Index::new((0..=LAST_TICK).map(|index| (index, Tick::example(index))).collect());
    let sdk_empty = TickIndex::reconstruct(POOL, empty.root(), empty.sdk_leaves()).unwrap();
    let sdk_sparse = TickIndex::reconstruct(POOL, sparse.root(), sparse.sdk_leaves()).unwrap();
    let sdk_dense = TickIndex::reconstruct(POOL, dense.root(), dense.sdk_leaves()).unwrap();
    let moved = sparse.changed(110, Tick { net: 200, negative: true, ..sparse.at(110) });
    let deleted = sparse.changed(2048, Tick::default());
    let mut vectors = vec![
        update_case("create first leaf", &empty, &single, 0),
        update_case("delete last leaf", &single, &empty, 0),
        update_case("delete last leaf in page", &sparse, &deleted, 2048),
        update_case("update signed net", &sparse, &moved, 110),
        update_case("mutate maximum index in the full tree", &dense, &dense.changed(LAST_TICK, Tick::default()), LAST_TICK),
        sdk_boundary("forward across adjacent pages", &sdk_sparse, &sparse, 63, true),
        sdk_boundary("reverse across adjacent pages", &sdk_sparse, &sparse, 64, false),
        sdk_boundary("forward across empty pages", &sdk_sparse, &sparse, 120, true),
        sdk_boundary("reverse across empty pages", &sdk_sparse, &sparse, 8191, false),
        nearest_case("omit nearer 110 with two valid proofs", &sparse, 100, 120, true),
        nearest_case("omit nearer 110 in reverse", &sparse, 120, 64, false),
        nearest_case("supply the pivot itself", &sparse, 64, 64, false),
        sdk_boundary("at most one step in a dense tree", &sdk_dense, &dense, 4095, true),
        nearest_case("dense tree skipped leaf", &dense, 8190, 8192, true),
        sdk_boundary("empty root, reverse", &sdk_empty, &empty, 97, false),
        sdk_boundary("empty root, forward", &sdk_empty, &empty, 97, true),
        sdk_boundary("maximum boundary", &sdk_sparse, &sparse, LAST_TICK, true),
        sdk_boundary("minimum boundary", &sdk_sparse, &sparse, 0, false),
        none_case(&sparse, 100, true),
        none_case(&sparse, 8191, false),
    ];
    let mut wrong_pool = nearest_case("proof under another pool", &sparse, 63, 64, true);
    wrong_pool.args[0] = Arg::Hash([7; 32]);
    wrong_pool.accepts = false;
    vectors.push(wrong_pool);
    let mut stale = nearest_case("proof against stale state", &sparse, 63, 64, true);
    stale.args[1] = Arg::Hash(deleted.root());
    stale.accepts = false;
    vectors.push(stale);
    let mut false_empty = none_case(&sparse, 100, true);
    false_empty.label = "replace a committed subtree with empty";
    false_empty.args[4] = proof_arg([EMPTY_HASH; LEVELS]);
    vectors.push(false_empty);
    let mut reordered = nearest_case("reordered levels", &sparse, 63, 64, true);
    let mut path = sparse.proof(63);
    assert_ne!(path[5], path[6]);
    path.swap(5, 6);
    reordered.args[4] = proof_arg(path);
    reordered.accepts = false;
    vectors.push(reordered);
    let mut invalid_root = update_case("wrong successor root", &sparse, &deleted, 2048);
    invalid_root.args[6] = Arg::Hash(moved.root());
    invalid_root.accepts = false;
    vectors.push(invalid_root);
    let mut outside = update_case("outside admitted domain", &single, &empty, 0);
    outside.args[1] = Arg::U64((LAST_TICK + 1) as u64);
    outside.accepts = false;
    vectors.push(outside);
    let mut invalid_liquidity = update_case("signed net exceeds gross", &empty, &single, 0);
    let malformed = Tick { net: 1_000_000_000_001, ..single.at(0) };
    invalid_liquidity.args[3] = Arg::Bytes(malformed.bytes());
    invalid_liquidity.args[6] = Arg::Hash(empty.changed(0, malformed).root());
    invalid_liquidity.accepts = false;
    vectors.push(invalid_liquidity);
    let mut negative_zero = update_case("negative zero", &empty, &single, 0);
    let malformed = Tick { net: 0, negative: true, ..single.at(0) };
    negative_zero.args[3] = Arg::Bytes(malformed.bytes());
    negative_zero.args[6] = Arg::Hash(empty.changed(0, malformed).root());
    negative_zero.accepts = false;
    vectors.push(negative_zero);
    for pivot in [0, 1, 62, 63, 64, 65, 109, 110, 119, 120, 2047, 2048, 2049, 8191, LAST_TICK] {
        for increasing in [false, true] {
            vectors.push(sdk_boundary("sparse oracle boundary", &sdk_sparse, &sparse, pivot, increasing));
        }
    }
    vectors.extend(range_cases(&dense));
    vectors
}

fn fixture(payload: Vec<u8>) -> ckb_script_runner::CkbVmFixture {
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
    fixture.witnesses = vec![witness.as_bytes()];
    fixture
}

fn locked_probe(name: &str, source: &str, dependencies: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path();
    let finance = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/finance");
    fs::create_dir(package.join("src")).unwrap();
    fs::write(package.join("src/main.cell"), source).unwrap();
    let mut manifest = format!(
        "[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"{name}\"\nversion = \"0.1.0\"\n[dependencies]\n"
    );
    for (name, path) in dependencies {
        writeln!(manifest, "{name} = {{ path = \"{}\" }}", finance.join(path).display()).unwrap();
    }
    fs::write(package.join("Cell.toml"), manifest).unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(package).arg("lock").output().unwrap();
    assert!(lock.status.success(), "lock: {}", String::from_utf8_lossy(&lock.stderr));
    dir
}

fn execute_cases(package: &Path, cases: &[Case], entries: &[(&str, usize, usize)]) {
    let pinned = fs::read(package.join("Cell.lock")).unwrap();
    for &(entry, elf_limit, witness_limit) in entries {
        let compiled = cellscript::compile_path_with_entry_action(
            camino::Utf8Path::from_path(package).unwrap(),
            CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..CompileOptions::default() },
            entry,
        )
        .unwrap_or_else(|error| panic!("{entry}: {error}"));
        cellscript_artifact_checker::check_bundle_values(
            &compiled.artifact_bytes,
            &serde_json::to_value(&compiled.metadata).unwrap(),
            compiled.verified_lowering_record.as_ref().unwrap(),
            compiled.source_artifact_map.as_ref().unwrap(),
            &Default::default(),
        )
        .unwrap_or_else(|error| panic!("{entry} independent checker: {error}"));
        let elf = strip_vm_abi_trailer(&compiled.artifact_bytes);
        assert!(elf.len() <= elf_limit, "{entry} ELF: {}", elf.len());
        let action = compiled.metadata.actions.iter().find(|action| action.name == entry).unwrap();
        let mut max_cycles = 0;
        let mut max_payload = 0;
        let mut executed = 0;
        for case in cases.iter().filter(|case| case.entry == entry) {
            let encoded = action.entry_witness_args(&case.args).unwrap_or_else(|error| panic!("{}: {error}", case.label));
            assert!(encoded.len() <= witness_limit);
            max_payload = max_payload.max(encoded.len());
            if matches!(case.label, "forward across adjacent pages" | "adjacent endpoints share a parent") {
                let mut extended = encoded.clone();
                extended.extend([0; 32]);
                let excess = ckb_script_runner::execute_cellscript_script_with_cycle_limit(elf, &fixture(extended), MAX_CYCLES);
                assert_ne!(excess.exit_code, 0, "additional proof bytes must reject");
                let truncated = encoded[..encoded.len() - 32].to_vec();
                let missing = ckb_script_runner::execute_cellscript_script_with_cycle_limit(elf, &fixture(truncated), MAX_CYCLES);
                assert_ne!(missing.exit_code, 0, "missing proof bytes must reject");
            }
            let result = ckb_script_runner::execute_cellscript_script_with_cycle_limit(elf, &case.with_witness(encoded), MAX_CYCLES);
            assert_eq!(result.exit_code, if case.accepts { 0 } else { 5 }, "{entry}/{}", case.label);
            if case.accepts {
                max_cycles = max_cycles.max(result.cycles);
            }
            executed += 1;
        }
        assert_ne!(executed, 0);
        println!(
            "{entry}: {executed} VM cases, {} ELF bytes, {max_payload} max payload bytes, {max_cycles} max successful cycles",
            elf.len()
        );
    }
    assert_eq!(fs::read(package.join("Cell.lock")).unwrap(), pinned);
}

#[test]
fn sparse_index_proves_updates_and_exact_next_tick_in_both_directions() {
    let dir = locked_probe(
        "finance_concentrated_tick_index_vectors",
        include_str!("support/finance_concentrated_tick_index.cell"),
        &[("finance_concentrated_tick_index", "concentrated-tick-index")],
    );
    execute_cases(
        dir.path(),
        &cases(),
        &[("update", 32768, 1200), ("nearest", 32768, 1200), ("none", 32768, 1200), ("range", 33 * 1024, 1536)],
    );
}

#[test]
fn tagged_policy_and_fixed_single_entries_verify_the_same_tick_proofs() {
    use cellscript::artifact::{ArtifactAction, ArtifactDeclaration, ArtifactDispatch};
    use cellscript::policy_witness::{encode_policy_witness_bundle, PolicyScriptRole, PolicyWitnessRecord};
    use cellscript::{CompileEntryScope, CompilerDiagnostics, ExecutableSurfacePolicy};

    let variants = [(7, "update"), (11, "nearest"), (19, "none"), (23, "range")];
    let mut source = include_str!("support/finance_concentrated_tick_index.cell").to_string();
    source.push_str("\nresource ProofMarker has store, consume, burn { marker: u64, }\n");
    for (_, entry) in variants {
        source = source.replace(&format!("pub action {entry}("), &format!("pub action {entry}(input marker: ProofMarker, "));
    }
    source = source.replace(");\n}", ");\n    destroy_singleton_type(marker);\n}");
    let dir = locked_probe("finance_tick_index_policy", &source, &[("finance_concentrated_tick_index", "concentrated-tick-index")]);
    let root = camino::Utf8Path::from_path(dir.path()).unwrap();
    let pinned = fs::read(root.join("Cell.lock")).unwrap();
    let tagged = ArtifactDeclaration {
        dispatch: ArtifactDispatch::PolicyWitnessV1,
        entry: None,
        actions: variants.iter().map(|&(tag, action)| ArtifactAction { tag, action: action.into() }).collect(),
        ..ArtifactDeclaration::single_type_group("tick-policy", "update", "ProofMarker")
    };
    let cases = cases();
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 0);
    fixture.inputs[0].data = Bytes::copy_from_slice(&0u64.to_le_bytes());
    fixture.current_type_script_input_indices = vec![0];
    for diagnostics in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
        let compile = |declaration| {
            cellscript::compile_path_with_executable_surface_policy(
                root,
                CompileOptions { diagnostics, target: Some("riscv64-elf".into()), ..Default::default() },
                Some(CompileEntryScope::Artifact(declaration)),
                ExecutableSurfacePolicy::DenyFailClosed,
            )
            .unwrap_or_else(|error| panic!("{diagnostics}: {error}"))
        };
        let policy = compile(tagged.clone());
        policy.validate().unwrap();
        for (tag, name) in variants {
            let single = compile(ArtifactDeclaration::single_type_group("tick-single", name, "ProofMarker"));
            single.validate().unwrap();
            let single_action = single.metadata.actions.iter().find(|action| action.name == name).unwrap();
            let tagged_action = policy.metadata.actions.iter().find(|action| action.name == name).unwrap();
            let vectors = cases.iter().filter(|case| case.entry == name).collect::<Vec<_>>();
            assert!(vectors.iter().any(|case| case.accepts) && vectors.iter().any(|case| !case.accepts));
            for (compiled, selector) in [(&single, None), (&policy, Some(tag))] {
                let elf = strip_vm_abi_trailer(&compiled.artifact_bytes);
                let mut peak_cycles = 0;
                let mut witness_bytes = 0;
                for case in &vectors {
                    let inner = single_action.entry_witness_args(&case.args).unwrap();
                    assert_eq!(inner, tagged_action.entry_witness_args(&case.args).unwrap());
                    let (execution, witness_len) = ckb_script_runner::execute_cellscript_script_with_observer(
                        elf,
                        &fixture,
                        |transaction, script| {
                            let payload = if let Some(tag) = selector {
                                encode_policy_witness_bundle(&[PolicyWitnessRecord {
                                    role: PolicyScriptRole::Type,
                                    script_hash: script.calc_script_hash().as_slice().try_into().unwrap(),
                                    tag,
                                    args: inner,
                                }])
                                .unwrap()
                            } else {
                                inner
                            };
                            let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
                            transaction.as_advanced_builder().set_witnesses(vec![witness.as_bytes().pack()]).build()
                        },
                        |_, transaction, _| transaction.witnesses().get(0).unwrap().raw_data().len(),
                    );
                    assert_eq!(execution.exit_code, if case.accepts { 0 } else { 5 }, "{name}/{}", case.label);
                    if case.accepts {
                        peak_cycles = peak_cycles.max(execution.cycles);
                    }
                    witness_bytes = witness_bytes.max(witness_len);
                }
                assert!((1..=MAX_CYCLES).contains(&peak_cycles));
                assert!(witness_bytes <= cellscript::policy_witness::MAX_POLICY_WITNESS_BYTES);
                println!(
                    "{diagnostics}/{name}/{selector:?}: {} cases, {} ELF bytes, {witness_bytes} witness bytes, {peak_cycles} peak cycles",
                    vectors.len(),
                    elf.len()
                );
            }
        }
    }
    assert_eq!(fs::read(root.join("Cell.lock")).unwrap(), pinned);
}
