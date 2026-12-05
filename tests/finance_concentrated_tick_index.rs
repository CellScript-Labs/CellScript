//! Independent full-tree model and VM checks for authenticated tick paths.
#![cfg(all(feature = "cli", not(feature = "wasm")))]

use std::{collections::BTreeMap, fs, path::Path, process::Command};

use cellscript::{strip_vm_abi_trailer, CompileOptions, EntryWitnessArg as Arg};
use ckb_testtool::{
    ckb_hash::blake2b_256,
    ckb_types::{bytes::Bytes, packed, prelude::*},
};

#[path = "support/ckb_script_runner.rs"]
#[allow(dead_code)]
mod ckb_script_runner;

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
}

struct Case {
    label: &'static str,
    entry: &'static str,
    args: Vec<Arg>,
    accepts: bool,
}

fn proof_arg(proof: Proof) -> Arg {
    Arg::Bytes(proof.into_iter().flatten().collect())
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
    }
}

fn cases() -> Vec<Case> {
    let empty = Index::new(BTreeMap::new());
    let single = empty.changed(0, Tick::example(0));
    let sparse = Index::new([0, 63, 64, 110, 120, 2048, LAST_TICK].map(|index| (index, Tick::example(index))).into());
    let dense = Index::new((0..=LAST_TICK).map(|index| (index, Tick::example(index))).collect());
    let moved = sparse.changed(110, Tick { net: 200, negative: true, ..sparse.at(110) });
    let deleted = sparse.changed(2048, Tick::default());
    let mut vectors = vec![
        update_case("create first leaf", &empty, &single, 0),
        update_case("delete last leaf", &single, &empty, 0),
        update_case("delete last leaf in page", &sparse, &deleted, 2048),
        update_case("update signed net", &sparse, &moved, 110),
        update_case("mutate maximum index in the full tree", &dense, &dense.changed(LAST_TICK, Tick::default()), LAST_TICK),
        nearest_case("forward across adjacent pages", &sparse, 63, 64, true),
        nearest_case("reverse across adjacent pages", &sparse, 64, 63, false),
        nearest_case("forward across empty pages", &sparse, 120, 2048, true),
        nearest_case("reverse across empty pages", &sparse, 8191, 2048, false),
        nearest_case("omit nearer 110 with two valid proofs", &sparse, 100, 120, true),
        nearest_case("omit nearer 110 in reverse", &sparse, 120, 64, false),
        nearest_case("supply the pivot itself", &sparse, 64, 64, false),
        nearest_case("at most one step in a dense tree", &dense, 4095, 4096, true),
        nearest_case("dense tree skipped leaf", &dense, 8190, 8192, true),
        none_case(&empty, 97, false),
        none_case(&empty, 97, true),
        none_case(&sparse, LAST_TICK, true),
        none_case(&sparse, 0, false),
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
            match sparse.nearest(pivot, increasing) {
                Some(candidate) => vectors.push(nearest_case("sparse oracle boundary", &sparse, pivot, candidate, increasing)),
                None => vectors.push(none_case(&sparse, pivot, increasing)),
            }
        }
    }
    vectors
}

fn fixture(payload: Vec<u8>) -> ckb_script_runner::CkbVmFixture {
    let mut fixture = ckb_script_runner::build_simple_fixture(Bytes::new(), 1, 1);
    let witness = packed::WitnessArgs::new_builder().input_type(Some(Bytes::from(payload)).pack()).build();
    fixture.witnesses = vec![witness.as_bytes()];
    fixture
}

#[test]
fn sparse_index_proves_updates_and_exact_next_tick_in_both_directions() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path();
    let index = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/finance/concentrated-tick-index");
    fs::create_dir(package.join("src")).unwrap();
    fs::write(package.join("src/main.cell"), include_str!("fixtures/finance_concentrated_tick_index.cell")).unwrap();
    fs::write(
        package.join("Cell.toml"),
        format!(
            "[package]\ncellscript_version = \">=0.33.0-alpha.2\"\nedition = \"2027\"\nname = \"finance_concentrated_tick_index_vectors\"\nversion = \"0.1.0\"\n[dependencies]\nfinance_concentrated_tick_index = {{ path = \"{}\" }}\n",
            index.display()
        ),
    )
    .unwrap();
    let lock = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(package).arg("lock").output().unwrap();
    assert!(lock.status.success(), "lock: {}", String::from_utf8_lossy(&lock.stderr));
    let pinned = fs::read(package.join("Cell.lock")).unwrap();
    let cases = cases();
    for entry in ["update", "nearest", "none"] {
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
        assert!(elf.len() <= 32 * 1024, "{entry} ELF: {}", elf.len());
        let action = compiled.metadata.actions.iter().find(|action| action.name == entry).unwrap();
        let mut max_cycles = 0;
        let mut max_payload = 0;
        let mut executed = 0;
        for case in cases.iter().filter(|case| case.entry == entry) {
            let encoded = action.entry_witness_args(&case.args).unwrap_or_else(|error| panic!("{}: {error}", case.label));
            assert!(encoded.len() <= 1200);
            max_payload = max_payload.max(encoded.len());
            if case.label == "forward across adjacent pages" {
                let mut extended = encoded.clone();
                extended.extend([0; 32]);
                let excess = ckb_script_runner::execute_cellscript_script_with_cycle_limit(elf, &fixture(extended), MAX_CYCLES);
                assert_ne!(excess.exit_code, 0, "additional proof bytes must reject");
                let truncated = encoded[..encoded.len() - 32].to_vec();
                let missing = ckb_script_runner::execute_cellscript_script_with_cycle_limit(elf, &fixture(truncated), MAX_CYCLES);
                assert_ne!(missing.exit_code, 0, "missing proof bytes must reject");
            }
            let result = ckb_script_runner::execute_cellscript_script_with_cycle_limit(elf, &fixture(encoded), MAX_CYCLES);
            assert_eq!(result.exit_code, if case.accepts { 0 } else { 5 }, "{entry}/{}", case.label);
            if case.accepts {
                max_cycles = max_cycles.max(result.cycles);
            }
            executed += 1;
        }
        println!(
            "{entry}: {executed} VM cases, {} ELF bytes, {max_payload} max payload bytes, {max_cycles} max successful cycles",
            elf.len()
        );
    }
    assert_eq!(fs::read(package.join("Cell.lock")).unwrap(), pinned);
}
