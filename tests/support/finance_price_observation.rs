use super::*;
use cellscript::package::frozen_interface::EntrySelection;
use ckb_testtool::ckb_types::core::{EpochNumberWithFraction, HeaderBuilder, HeaderView};
use serde_json::Value;
use std::process::Command;

const START: u64 = 1_700_000_000_000;
const PAGE_OUTPUT: u64 = 6;
const Q32: u128 = 1 << 32;

fn header(number: u64, time: u64) -> HeaderView {
    HeaderBuilder::default().number(number).timestamp(time).epoch(EpochNumberWithFraction::new(1, number % 10, 10)).build()
}

fn sample(state: PoolBalances, block: &HeaderView) -> Vec<u8> {
    let duration = block.timestamp() - START;
    let price = state.price.pow(2) / Q32;
    let tick = u128::from(state.tick);
    let liquidity = u128::from(state.liquidity);
    let mut bytes = [state.revision, block.number(), block.timestamp(), price as u64, state.tick, state.liquidity]
        .into_iter()
        .flat_map(u64::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.extend([price, tick, liquidity].into_iter().flat_map(|value| (value * u128::from(duration)).to_le_bytes()));
    bytes.extend(duration.to_le_bytes());
    bytes
}

fn identity(program: &Program, market: &PoolFixture<'_>) -> packed::Script {
    page_identity(program, hash(&market.script), &market.cells[0], PAGE_OUTPUT)
}

fn page_identity(program: &Program, pool: [u8; 32], seed: &packed::OutPoint, output: u64) -> packed::Script {
    let preimage = [0u64.to_le_bytes().as_slice(), seed.as_slice(), output.to_le_bytes().as_slice(), pool.as_slice()].concat();
    program.script(&ckb_blake2b256(&preimage))
}

fn page_data(page: &Program, market: &PoolFixture<'_>, block: &HeaderView, count: u64, samples: &[Vec<u8>; 3]) -> Vec<u8> {
    let state_lock = market.ledger.live[&market.cells[0]].0.lock();
    page.data(
        "Page",
        &[
            ("pool", hash(&market.script).to_vec()),
            ("state_lock", hash(&state_lock).to_vec()),
            ("head_header", block.hash().as_slice().to_vec()),
            ("count", count.to_le_bytes().to_vec()),
            ("samples", samples.concat()),
        ],
    )
}

fn append(
    market: &mut PoolFixture<'_>,
    page: &Program,
    page_type: &packed::Script,
    old_page: Option<&packed::OutPoint>,
    samples: &[Vec<u8>; 3],
    count: u64,
    block: &HeaderView,
) -> (TransactionView, PoolBalances) {
    let wallet = market.wallets[0].clone();
    let next = market.balances.donated([1, 2]);
    let mut outputs = next.cells(market.programs, &market.key, &market.script);
    for (slot, donation) in [1, 2].into_iter().enumerate() {
        let left = amount(&market.ledger, &wallet.assets[slot]) - donation;
        outputs.push(wallet_asset(&market.programs.asset, &market.key.assets[slot], wallet.owner, left));
    }
    let owner = owner_lock(wallet.owner);
    outputs.push(cell(owner.clone(), None, vec![]));
    let data = page_data(page, market, block, count, samples);
    assert_eq!(data.len(), 416);
    outputs.push(cell(owner, Some(page_type.clone()), data));
    let fee = market.fee_input(wallet.owner);
    let inputs = market.cells.iter().chain(&wallet.assets).chain([&fee]).chain(old_page).cloned().collect::<Vec<_>>();
    let empty = packed::WitnessArgs::default().as_bytes().pack();
    let mut witnesses = vec![empty; 7];
    witnesses[0] = market.programs.pool.witness(&[Arg::U64(0), Arg::U64(0)]);
    witnesses[6] = page.witness(&[Arg::U64(0), Arg::U64(0), Arg::U64(6), Arg::U64(PAGE_OUTPUT), Arg::U64(0)]);
    let tx = market.ledger.build_with_header_deps(&inputs, outputs, 5, witnesses, &[block.hash()]);
    (tx, next)
}

fn read_only_candidate(
    market: &mut PoolFixture<'_>,
    program: &Program,
    script: &packed::Script,
    fee: &packed::OutPoint,
    prior: Option<&packed::OutPoint>,
    data: Vec<u8>,
    headers: &[packed::Byte32],
) -> TransactionView {
    let pool = market.cells[0].clone();
    let owner = market.ledger.live[fee].0.lock();
    let inputs = prior.into_iter().chain([fee]).cloned().collect::<Vec<_>>();
    let outputs = vec![cell(owner.clone(), Some(script.clone()), data), cell(owner, None, vec![])];
    let slot = market.ledger.deps.len() as u64;
    let witness = program.witness(&[Arg::U64(slot), Arg::U64(0), Arg::U64(0), Arg::U64(0)]);
    market.ledger.deps.push(packed::CellDep::new_builder().out_point(pool.clone()).build());
    let tx = market.ledger.build_with_header_deps(&inputs, outputs, 1, vec![witness], headers);
    assert_eq!(market.ledger.deps.pop().unwrap().out_point(), pool);
    assert!(tx.input_pts_iter().all(|point| !market.cells.contains(&point)));
    tx
}

#[test]
fn observation_page_pairs_frozen_developer_and_independent_architect_admission() {
    let snapshot = Programs::source_snapshot();
    let package = snapshot.path().join("finance/price-observation");
    let run = |arguments: &[&str]| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&package).args(arguments).output().unwrap();
        assert!(
            output.status.success(),
            "cellc {arguments:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    run(&["lock", "--json"]);
    let lock = package.join("Cell.lock");
    let frozen = fs::read(&lock).unwrap();

    for name in ["page", "read-only-page"] {
        let developer =
            run(&["build", "--artifact", name, "--frozen", "--deny-fail-closed", "--artifact-assurance", "compiled", "--json"]);
        assert_eq!(developer["dependency_lock_mode"], "frozen");
        assert_eq!(developer["dependency_offline"], true);
        assert_eq!(developer["artifact_assurance"], "not-requested");
        assert_eq!(developer["policy_verified"], true);
        assert!(developer["source_map"].is_null() && developer["lowering_record"].is_null());
        let artifact = developer["artifact"].as_str().unwrap();
        let executable = fs::read(package.join(artifact)).unwrap();
        assert!(!package.join(format!("{artifact}.sourcemap.json")).exists());
        assert!(!package.join(format!("{artifact}.lowering.json")).exists());
        assert_eq!(fs::read(&lock).unwrap(), frozen);

        let architect =
            run(&["build", "--artifact", name, "--frozen", "--production", "--artifact-assurance", "independent", "--json"]);
        assert_eq!(architect["artifact_assurance"], "emitted");
        assert_eq!(architect["artifact"], artifact);
        assert_eq!(architect["artifact_hash"], developer["artifact_hash"]);
        assert_eq!(architect["source_content_hash"], developer["source_content_hash"]);
        assert_eq!(fs::read(package.join(artifact)).unwrap(), executable);
        assert!(package.join(format!("{artifact}.sourcemap.json")).is_file());
        assert!(package.join(format!("{artifact}.lowering.json")).is_file());

        let verified = run(&["verify-artifact", artifact, "--production", "--verify-sources", "--json"]);
        assert_eq!(verified["policy_verified"], true);
        assert_eq!(verified["sources_verified"], true);
        assert_eq!(verified["binding_verification"], "verified");
        assert_eq!(verified["structural_verification"], "verified");
        assert_eq!(verified["lowering_record_verification"], "verified");
        assert_eq!(verified["checker_report"]["typed_semantics_verification"], "verified");
        assert_eq!(fs::read(&lock).unwrap(), frozen);
        fs::remove_dir_all(package.join("build")).unwrap();
    }
}

#[test]
fn observation_cospend_elf_is_independent_of_other_entries() {
    let snapshot = Programs::source_snapshot();
    let package = snapshot.path().join("finance/price-observation");
    let build = || {
        for args in
            [&["lock"][..], &["build", "--frozen", "--deny-fail-closed", "--artifact", "page", "--artifact-assurance", "compiled"]]
        {
            let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(&package).args(args).output().unwrap();
            assert!(output.status.success(), "cellc {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        }
        fs::read(package.join("build/main.elf")).unwrap()
    };
    let paired = build();
    let manifest = package.join("Cell.toml");
    let original = fs::read_to_string(&manifest).unwrap();
    let (section, other_artifact) = original.split_once("\n[[artifacts]]\nname = \"read-only-page\"").unwrap();
    let (_, build_config) = other_artifact.split_once("\n[build]").unwrap();
    fs::write(&manifest, format!("{section}\n[build]{build_config}")).unwrap();
    let source = package.join("src/main.cell");
    let original = fs::read_to_string(&source).unwrap();
    let (selected, _) = original.split_once("\npublic action verify_read_only_page(").unwrap();
    fs::write(&source, selected).unwrap();
    let isolated = build();

    assert!(paired == isolated, "another publisher changed the co-spend ELF from {} to {} bytes", isolated.len(), paired.len(),);
}

#[test]
fn observation_page_rolls_verified_samples_beside_both_receipt_architectures() {
    let mut paired = Vec::new();
    for unified in [false, true] {
        let programs = Programs::compile_with_receipts(unified, |_| {});
        let page = Program::compile_selection(
            &programs._snapshot.path().join("finance/price-observation"),
            "price-observation",
            true,
            "verify_page",
            NETWORK,
            EntrySelection::Artifact("page".into()),
        );
        let read_only = Program::compile_selection(
            &programs._snapshot.path().join("finance/price-observation"),
            "read-only-price-observation",
            true,
            "verify_read_only_page",
            NETWORK,
            EntrySelection::Artifact("read-only-page".into()),
        );
        let mut market = PoolFixture::create(&programs);
        let _position = market.mint(0, [4036, 4156], 4000, "observation-fund-active-range");
        for program in [&page, &read_only] {
            let code = market.ledger.context.deploy_cell(Bytes::copy_from_slice(program.code()));
            market.ledger.deps.push(packed::CellDep::new_builder().out_point(code).build());
        }
        let page_type = identity(&page, &market);
        let owner = market.wallets[0].owner;
        let origin = market.fee_input(owner);
        let read_only_type = page_identity(&read_only, hash(&market.script), &origin, 0);
        let mut prior = None;
        let mut read_prior = None;
        let mut samples: [Vec<u8>; 3] = Default::default();
        for (index, elapsed) in [0, 0, 11, 17].into_iter().enumerate() {
            let now = header(90 + index as u64, START + elapsed);
            let old_pool = market.cells[0].clone();
            market.ledger.context.insert_header(now.clone());
            market.ledger.context.link_cell_with_block(old_pool.clone(), now.hash(), 1);
            let current = sample(market.balances, &now);
            if index == 0 {
                samples = std::array::from_fn(|_| current.clone());
            } else {
                samples = [samples[1].clone(), samples[2].clone(), current];
            }
            let count = (index as u64 + 1).min(3);
            let (tx, next) = append(&mut market, &page, &page_type, prior.as_ref(), &samples, count, &now);
            let read_fee = if index == 0 { origin.clone() } else { market.fee_input(owner) };
            let data = page_data(&read_only, &market, &now, count, &samples);
            let read_tx =
                read_only_candidate(&mut market, &read_only, &read_only_type, &read_fee, read_prior.as_ref(), data, &[now.hash()]);
            if index == 0 {
                let foreign = header(99, START + 100);
                market.ledger.context.insert_header(foreign.clone());
                let substituted = replace_output_data(&tx, 6, |data| data[64..96].copy_from_slice(foreign.hash().as_slice()))
                    .as_advanced_builder()
                    .set_header_deps(vec![foreign.hash(), now.hash()])
                    .build();
                market.ledger.reject(&substituted, &["Outputs[6].Type"], "observation-rejects-an-unrelated-header");
                let data = page_data(&read_only, &market, &foreign, count, &samples);
                let substituted = read_only_candidate(
                    &mut market,
                    &read_only,
                    &read_only_type,
                    &read_fee,
                    None,
                    data,
                    &[foreign.hash(), now.hash()],
                );
                market.ledger.reject(&substituted, &["Outputs[0].Type"], "read-only-page-rejects-an-unrelated-header");
            }
            if index == 2 {
                let changed = replace_output_data(&tx, 6, |data| data[104 + 208 + 48] ^= 1);
                market.ledger.reject(&changed, &["Inputs[6].Type"], "observation-rejects-a-forged-price-integral");
                let changed = replace_output_data(&read_tx, 0, |data| data[104 + 208 + 48] ^= 1);
                market.ledger.reject(&changed, &["Inputs[0].Type"], "read-only-page-rejects-a-forged-price-integral");
            }
            let live_pool = market.ledger.live[&old_pool].clone();
            let read_points = market.ledger.commit(&read_tx, "read-only-authenticated-price-sample");
            assert_eq!(market.ledger.live[&old_pool], live_pool);
            read_prior = Some(read_points[0].clone());
            if index == 0 {
                let fee = market.fee_input(owner);
                let data = page_data(&read_only, &market, &now, 2, &samples);
                let duplicate =
                    read_only_candidate(&mut market, &read_only, &read_only_type, &fee, read_prior.as_ref(), data, &[now.hash()]);
                market.ledger.reject(&duplicate, &["Inputs[0].Type"], "read-only-page-rejects-a-repeated-pool-revision");
            }
            let points = market.ledger.commit(&tx, "append-authenticated-price-sample");
            assert_eq!(market.ledger.live[&points[6]].1[104..], samples.concat());
            assert_eq!(market.ledger.live[&points[6]].1, market.ledger.live[&read_points[0]].1);
            market.cells = positions_at(&points, 0);
            market.wallets[0].assets = positions_at(&points, 3);
            market.balances = next;
            market.check_reserves();
            prior = Some(points[6].clone());
        }
        paired.push((samples.clone(), page.code().to_vec(), read_only.code().to_vec()));

        market.donate([1, 1], "pool-transition-without-observation");
        let later = header(99, START + 24);
        market.ledger.context.insert_header(later.clone());
        market.ledger.context.link_cell_with_block(market.cells[0].clone(), later.hash(), 1);
        samples = [samples[1].clone(), samples[2].clone(), sample(market.balances, &later)];
        let (skip, _) = append(&mut market, &page, &page_type, prior.as_ref(), &samples, 3, &later);
        market.ledger.reject(&skip, &["Inputs[6].Type"], "observation-rejects-a-skipped-pool-revision");
        let fee = market.fee_input(owner);
        let data = page_data(&read_only, &market, &later, 3, &samples);
        let skip = read_only_candidate(&mut market, &read_only, &read_only_type, &fee, read_prior.as_ref(), data, &[later.hash()]);
        market.ledger.reject(&skip, &["Inputs[0].Type"], "read-only-page-rejects-a-skipped-pool-revision");
    }
    assert!(paired[0] == paired[1], "receipt architecture changed price samples or observation code");
}
