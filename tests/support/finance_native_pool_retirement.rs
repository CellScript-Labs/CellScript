use super::*;
use ledger::FEE;
use std::fs;

const DRAIN: u64 = 16;
const RELEASE: u64 = 17;

fn deployment_literal(hash: &[u8]) -> String {
    hash.iter().map(|byte| format!("\\x{byte:02x}")).collect()
}

fn compile_retirable_pool() -> Programs {
    let mut programs = Programs::compile();
    let finance = programs._directory.path().join("finance");
    let owner = deployment_literal(owner_lock(PROVIDER).calc_script_hash().as_slice());
    fs::write(
        finance.join("retirement-authority/src/lib.cell"),
        format!("module finance_retirement_authority;\npublic fn retirement_owner() -> Hash {{ return Hash::from_bytes(b\"{owner}\"); }}\n"),
    )
    .unwrap();
    let minimum = Program::compile(&finance.join("retirable-minimum"), "minimum", false);
    let deployment = finance.join("deployment/src/lib.cell");
    let old = deployment_literal(programs.minimum.script(&[]).code_hash().as_slice());
    let new = deployment_literal(minimum.script(&[]).code_hash().as_slice());
    let source = fs::read_to_string(&deployment).unwrap();
    assert_eq!(source.matches(&old).count(), 1);
    fs::write(deployment, source.replace(&old, &new)).unwrap();
    programs.minimum = minimum;
    programs.pool = Program::compile(&finance.join("native-pool-retirement"), "pool", false);
    programs.evidence_namespace = "native-pool-retirement";
    programs
}

fn verify_build_lanes(root: &Path, program: &Program) {
    let run = |arguments: &[&str]| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).args(arguments).output().unwrap();
        assert!(
            output.status.success(),
            "{} {arguments:?}: {}{}",
            program.name,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let lock = root.join("Cell.lock");
    let frozen = fs::read(&lock).unwrap();
    let developer = run(&[
        "build",
        "--entry-lock",
        "verify",
        "--environment",
        "dev",
        "--frozen",
        "--deny-fail-closed",
        "--artifact-assurance",
        "compiled",
        "--json",
    ]);
    assert_eq!(developer["dependency_offline"], true);
    assert_eq!(developer["artifact_assurance"], "not-requested");
    assert_eq!(developer["policy_verified"], true);
    assert!(developer["source_map"].is_null() && developer["lowering_record"].is_null());
    let elf = developer["artifact"].as_str().unwrap();
    let executable = fs::read(root.join(elf)).unwrap();
    assert_eq!(executable, program.code(), "{} VM executable disagrees with Developer CLI", program.name);
    assert!(!root.join(format!("{elf}.lowering.json")).exists());
    assert!(!root.join(format!("{elf}.sourcemap.json")).exists());
    assert_eq!(fs::read(&lock).unwrap(), frozen);

    let architect = run(&[
        "build",
        "--entry-lock",
        "verify",
        "--environment",
        "dev",
        "--frozen",
        "--production",
        "--artifact-assurance",
        "independent",
        "--json",
    ]);
    assert_eq!(architect["artifact_assurance"], "emitted");
    assert_eq!(architect["artifact_hash"], developer["artifact_hash"]);
    assert_eq!(architect["source_content_hash"], developer["source_content_hash"]);
    assert_eq!(fs::read(root.join(elf)).unwrap(), executable);

    let verified = run(&["verify-artifact", elf, "--production", "--verify-sources", "--json"]);
    assert_eq!(verified["policy_verified"], true);
    assert_eq!(verified["sources_verified"], true);
    assert_eq!(verified["binding_verification"], "verified");
    assert_eq!(verified["structural_verification"], "verified");
    assert_eq!(verified["lowering_record_verification"], "verified");
    assert_eq!(verified["checker_report"]["typed_semantics_verification"], "verified");
    assert_eq!(fs::read(&lock).unwrap(), frozen);
}

fn total(cell: &Cell) -> u64 {
    cell.0.capacity().into()
}

fn refund() -> Cell {
    cell(owner_lock(PROVIDER), None, vec![])
}

fn release(programs: &Programs, ledger: &Ledger, before: &packed::OutPoint, funding: &packed::OutPoint) -> TransactionView {
    ledger.build(
        &[before.clone(), funding.clone()],
        vec![refund()],
        0,
        vec![witness(&programs.pool, RELEASE, 0, FEE.into(), 0, 0, 0, 0, PROVIDER)],
    )
}

#[test]
fn native_pool_retirement_refunds_only_after_all_public_lp_is_redeemed() {
    let programs = compile_retirable_pool();
    let finance = programs._directory.path().join("finance");
    verify_build_lanes(&finance.join("retirable-minimum"), &programs.minimum);
    verify_build_lanes(&finance.join("native-pool-retirement"), &programs.pool);

    let mut ledger = Ledger::new(&programs.all(), &[PROVIDER, TRADER, 0x71]);
    let (token_type, tokens) = issue(&mut ledger, &programs.asset, 0x71);
    let initial = [500 * CKB, 500_000];
    let trace = model_with_reserves(initial, &[]);
    let wallet = seed_wallet(PROVIDER, &mut ledger);
    let mut pool = initialise_native(&programs, &mut ledger, token_type, wallet, tokens[0].clone(), &trace[0]);
    let genesis = pool.points[0].tx_hash();
    let minimum = packed::OutPoint::new(genesis.clone(), 6);
    let mut provider = Wallet {
        key: PROVIDER,
        a: packed::OutPoint::new(genesis.clone(), 3),
        b: packed::OutPoint::new(genesis.clone(), 4),
        lp: Some(packed::OutPoint::new(genesis, 5)),
    };
    let release_funding = ledger.seed_funding(PROVIDER, 741);
    let early = release(&programs, &ledger, &pool.points[0], &release_funding);
    ledger.reject(&early, &["Inputs[0].Lock"], "retirement-cannot-delete-a-live-pool");

    let drain_entry = witness(&programs.pool, DRAIN, 0, FEE.into(), 0, 0, 0, 0, PROVIDER);
    let drain_funding = [ledger.seed_funding(PROVIDER, 742), ledger.seed_funding(PROVIDER, 743)];
    let drain_inputs = |pool: &NativePool| [&pool.points[..], &[minimum.clone()], &drain_funding].concat();
    let outputs = |pool: &NativePool, ledger: &Ledger| {
        let state = &ledger.live[&pool.points[0]];
        let fields =
            pool.cells.state_fields(quote::PoolState { reserve_a: 0, reserve_b: 0, total_lp: 0, fee_bps: 30 }, pool.revision + 1);
        let marker = (state.0.clone(), Bytes::from(programs.pool.data("PoolState", &fields)));
        let mut payment = token(&programs.asset, &pool.cells.token, PROVIDER, value(ledger, &pool.points[2]));
        payment.0 = payment.0.clone().as_builder().capacity(occupied(&payment)).build();
        vec![marker, payment, refund()]
    };
    let early = ledger.build(&drain_inputs(&pool), outputs(&pool, &ledger), 2, vec![drain_entry.clone()]);
    ledger.reject(&early, &["Inputs[0].Lock"], "retirement-requires-all-public-lp-to-be-redeemed");

    let shares = value(&ledger, provider.lp.as_ref().unwrap());
    let trace = model_with_reserves(initial, &[json!({"kind":"withdraw","shares":shares.to_string()})]);
    let funding = ledger.seed_funding(PROVIDER, 744);
    let (tx, change) = liquidity_candidate(&programs, &ledger, &pool, &provider, &funding, &trace[1], None);
    let redeemed = ledger.commit(&tx, "redeem-all-public-native-pool-shares");
    observe_liquidity(&ledger, &mut pool, &mut provider, &trace[1], &redeemed, change);
    assert!(provider.lp.is_none());
    assert_eq!(number(&trace[1], "supply"), 1_000);

    let inputs = drain_inputs(&pool);
    let legitimate = outputs(&pool, &ledger);
    let mut redirected = legitimate.clone();
    redirected[1].0 = redirected[1].0.clone().as_builder().lock(owner_lock(TRADER)).build();
    let tx = ledger.build(&inputs, redirected, 2, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-residual-token-follows-the-deployment-owner");

    let mut redirected = legitimate.clone();
    redirected[2].0 = redirected[2].0.clone().as_builder().lock(owner_lock(TRADER)).build();
    let tx = ledger.build(&inputs, redirected, 2, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-capacity-refund-follows-the-deployment-owner");

    let mut wrong_funding = inputs.clone();
    wrong_funding[4] = ledger.seed_funding(TRADER, 745);
    let tx = ledger.build(&wrong_funding, legitimate.clone(), 2, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-rejects-foreign-fee-funding");

    let wrong_fee = witness(&programs.pool, DRAIN, 0, u128::from(FEE) - 1, 0, 0, 0, 0, PROVIDER);
    let tx = ledger.build(&inputs, legitimate.clone(), 2, vec![wrong_fee]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-reconciles-the-declared-network-fee");

    let mut wrong_minimum = inputs.clone();
    wrong_minimum[3] = ledger.seed_funding(PROVIDER, 746);
    let tx = ledger.build(&wrong_minimum, legitimate.clone(), 2, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-requires-the-authentic-minimum-lp-cell");

    let mut wrong_reserve = inputs.clone();
    wrong_reserve[1] = ledger.seed_funding(PROVIDER, 747);
    let tx = ledger.build(&wrong_reserve, legitimate.clone(), 2, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-requires-the-authentic-native-reserve");

    let native_principal = u64::try_from(principal(&ledger, &pool.points[1])).unwrap();
    let native_storage = occupied(&ledger.live[&pool.points[1]]);
    let token_storage = total(&ledger.live[&pool.points[2]]);
    let minimum_storage = total(&ledger.live[&minimum]);
    let funding = drain_funding.iter().map(|point| total(&ledger.live[point])).sum::<u64>();
    let payout_storage = occupied(&legitimate[1]);
    let retained_state = total(&legitimate[0]);
    let tx = ledger.build(&inputs, legitimate, 2, vec![drain_entry]);
    let drained = ledger.commit(&tx, "drain-native-pool-and-burn-the-minimum-lp-cell");
    assert!(pool.points.iter().chain([&minimum]).all(|point| !ledger.live.contains_key(point)));
    assert_eq!(value(&ledger, &drained[1]), number(&trace[1], "b"));
    assert_eq!(total(&ledger.live[&drained[0]]), retained_state);
    assert_eq!(total(&ledger.live[&drained[1]]), payout_storage);
    assert_eq!(
        total(&ledger.live[&drained[2]]),
        funding + native_principal + native_storage + token_storage + minimum_storage - payout_storage - FEE
    );

    let receipt = release(&programs, &ledger, &drained[0], &release_funding);
    let release_value = total(&ledger.live[&release_funding]);
    let released = ledger.commit(&receipt, "release-retired-native-pool-state-deposit");
    assert!(!ledger.live.contains_key(&drained[0]));
    assert!(ledger.live[&released[0]].0.type_().is_none());
    assert_eq!(total(&ledger.live[&released[0]]), release_value + retained_state - FEE);

    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/native-pool-retirement");
    ledger.archive(&archive, &programs.all());
}
