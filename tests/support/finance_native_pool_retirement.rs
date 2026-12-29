use super::*;
use ledger::FEE;
use std::fs;

const DRAIN: u64 = 16;
const RELEASE: u64 = 17;
const ATOMIC: u64 = 18;

fn deployment_literal(hash: &[u8]) -> String {
    hash.iter().map(|byte| format!("\\x{byte:02x}")).collect()
}

fn compile_retirable_pool(atomic: bool) -> Programs {
    let mut programs = Programs::compile();
    let finance = programs._directory.path().join("finance");
    let owner = deployment_literal(owner_lock(PROVIDER).calc_script_hash().as_slice());
    fs::write(
        finance.join("retirement-authority/src/lib.cell"),
        format!(
            "module finance_retirement_authority;\npub fn retirement_owner() -> Hash {{ return Hash::from_bytes(b\"{owner}\"); }}\n"
        ),
    )
    .unwrap();
    let deployment = finance.join("deployment/src/lib.cell");
    let mut source = fs::read_to_string(&deployment).unwrap();
    let mut pin = |old: &Program, new: &Program| {
        let old = deployment_literal(old.script(&[]).code_hash().as_slice());
        let new = deployment_literal(new.script(&[]).code_hash().as_slice());
        assert_eq!(source.matches(&old).count(), 1);
        source = source.replace(&old, &new);
    };
    let minimum = if atomic {
        let policy = finance.join("atomic-retirement-policy");
        let reserve = Program::compile_entry(&policy, "reserve", false, "verify_reserve");
        let lp = Program::compile_entry(&policy, "lp", true, "verify_lp");
        pin(&programs.reserve, &reserve);
        pin(&programs.lp, &lp);
        programs.reserve = reserve;
        programs.lp = lp;
        Program::compile_entry(&policy, "minimum", false, "verify_minimum")
    } else {
        Program::compile(&finance.join("retirable-minimum"), "minimum", false)
    };
    pin(&programs.minimum, &minimum);
    fs::write(deployment, source).unwrap();
    programs.minimum = minimum;
    programs.evidence_namespace = if atomic { "native-pool-atomic-retirement" } else { "native-pool-retirement" };
    programs.pool = Program::compile(&finance.join(programs.evidence_namespace), "pool", false);
    programs
}

fn verify_build_lanes(root: &Path, program: &Program, entry_flag: &str) {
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
        entry_flag,
        program.entry,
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
        entry_flag,
        program.entry,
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
    fs::remove_dir_all(root.join("build")).unwrap();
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

fn transfer_minimum_sized_public_position(programs: &Programs, ledger: &mut Ledger, pool: &NativePool, provider: &mut Wallet) {
    let ticket = provider.lp.take().unwrap();
    let total_shares = value(ledger, &ticket);
    let funding = ledger.seed_funding(PROVIDER, 748);
    let split = ledger.build(
        &[ticket, funding],
        vec![
            pool.shares(programs, owner_lock(PROVIDER), 1_000),
            pool.shares(programs, owner_lock(PROVIDER), total_shares - 1_000),
            refund(),
        ],
        2,
        vec![],
    );
    let split = ledger.commit(&split, "public-lp-can-split-out-a-minimum-sized-position");
    let funding = ledger.seed_funding(PROVIDER, 749);
    let transfer =
        ledger.build(&[split[0].clone(), funding], vec![pool.shares(programs, owner_lock(TRADER), 1_000), refund()], 1, vec![]);
    let sent = ledger.commit(&transfer, "public-lp-can-transfer-a-minimum-sized-position");
    let funding = ledger.seed_funding(PROVIDER, 750);
    let merge = ledger.build(
        &[split[1].clone(), sent[0].clone(), funding],
        vec![pool.shares(programs, owner_lock(PROVIDER), total_shares), refund()],
        1,
        vec![],
    );
    provider.lp = Some(ledger.commit(&merge, "public-lp-can-recombine-the-transferred-position")[0].clone());
}

#[test]
fn native_pool_retirement_refunds_only_after_all_public_lp_is_redeemed() {
    let staged = verify_retirement(false);
    let atomic = verify_retirement(true);
    assert_eq!(staged, atomic, "retirement designs must refund the same capacity and principal before network fees");
}

#[derive(Debug, PartialEq, Eq)]
struct RetirementPayout {
    native_principal: u64,
    token_base_units: u128,
    refunded_protocol_capacity: u64,
    token_output_occupied: u64,
    total_owner_funding: u64,
}

fn verify_retirement(atomic: bool) -> RetirementPayout {
    let programs = compile_retirable_pool(atomic);
    let finance = programs._directory.path().join("finance");
    if atomic {
        let policy = finance.join("atomic-retirement-policy");
        verify_build_lanes(&policy, &programs.reserve, "--entry-lock");
        verify_build_lanes(&policy, &programs.lp, "--entry-action");
        verify_build_lanes(&policy, &programs.minimum, "--entry-lock");
    } else {
        verify_build_lanes(&finance.join("retirable-minimum"), &programs.minimum, "--entry-lock");
    }
    verify_build_lanes(&finance.join(programs.evidence_namespace), &programs.pool, "--entry-lock");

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
    transfer_minimum_sized_public_position(&programs, &mut ledger, &pool, &mut provider);
    let release_funding = ledger.seed_funding(PROVIDER, 741);
    let early = release(&programs, &ledger, &pool.points[0], &release_funding);
    ledger.reject(&early, &["Inputs[0].Lock"], "retirement-cannot-delete-a-live-pool");

    let mode = if atomic { ATOMIC } else { DRAIN };
    let payout_index = usize::from(!atomic);
    let refund_index = payout_index + 1;
    let drain_entry = witness(&programs.pool, mode, 0, FEE.into(), 0, 0, 0, 0, PROVIDER);
    let drain_funding = [ledger.seed_funding(PROVIDER, 742), ledger.seed_funding(PROVIDER, 743)];
    let mut fragments = drain_funding.to_vec();
    if atomic {
        fragments.push(release_funding.clone());
    }
    let drain_inputs = |pool: &NativePool| [&pool.points[..], std::slice::from_ref(&minimum), &fragments].concat();
    let outputs = |pool: &NativePool, ledger: &Ledger| {
        let state = &ledger.live[&pool.points[0]];
        let fields =
            pool.cells.state_fields(quote::PoolState { reserve_a: 0, reserve_b: 0, total_lp: 0, fee_bps: 30 }, pool.revision + 1);
        let marker = (state.0.clone(), Bytes::from(programs.pool.data("PoolState", &fields)));
        let mut payment = token(&programs.asset, &pool.cells.token, PROVIDER, value(ledger, &pool.points[2]));
        payment.0 = payment.0.clone().as_builder().capacity(occupied(&payment)).build();
        if atomic {
            vec![payment, refund()]
        } else {
            vec![marker, payment, refund()]
        }
    };
    let early = ledger.build(&drain_inputs(&pool), outputs(&pool, &ledger), refund_index, vec![drain_entry.clone()]);
    // The verifier runs Lock groups in Script-hash order and reports the first
    // that fails: the pool Lock and the minimum-position Lock both refuse an
    // early drain, whichever of them is reached first.
    let retirement_groups = if atomic {
        &["Inputs[0].Lock", "Inputs[1].Lock", "Inputs[2].Lock", "Inputs[3].Lock", "Inputs[3].Type"][..]
    } else {
        &["Inputs[0].Lock", "Inputs[3].Lock"][..]
    };
    ledger.reject(&early, retirement_groups, "retirement-requires-all-public-lp-to-be-redeemed");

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
    redirected[payout_index].0 = redirected[payout_index].0.clone().as_builder().lock(owner_lock(TRADER)).build();
    let tx = ledger.build(&inputs, redirected, refund_index, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-residual-token-follows-the-deployment-owner");

    let mut redirected = legitimate.clone();
    redirected[refund_index].0 = redirected[refund_index].0.clone().as_builder().lock(owner_lock(TRADER)).build();
    let tx = ledger.build(&inputs, redirected, refund_index, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-capacity-refund-follows-the-deployment-owner");

    let mut wrong_funding = inputs.clone();
    wrong_funding[4] = ledger.seed_funding(TRADER, 745);
    let tx = ledger.build(&wrong_funding, legitimate.clone(), refund_index, vec![drain_entry.clone()]);
    ledger.reject(&tx, retirement_groups, "retirement-rejects-foreign-fee-funding");

    let wrong_fee = witness(&programs.pool, mode, 0, u128::from(FEE) - 1, 0, 0, 0, 0, PROVIDER);
    let tx = ledger.build(&inputs, legitimate.clone(), refund_index, vec![wrong_fee]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-reconciles-the-declared-network-fee");

    let mut wrong_minimum = inputs.clone();
    wrong_minimum[3] = ledger.seed_funding(PROVIDER, 746);
    let tx = ledger.build(&wrong_minimum, legitimate.clone(), refund_index, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-requires-the-authentic-minimum-lp-cell");

    let mut wrong_reserve = inputs.clone();
    wrong_reserve[1] = ledger.seed_funding(PROVIDER, 747);
    let tx = ledger.build(&wrong_reserve, legitimate.clone(), refund_index, vec![drain_entry.clone()]);
    ledger.reject(&tx, &["Inputs[0].Lock"], "retirement-requires-the-authentic-native-reserve");

    let funding = ledger.seed_funding(PROVIDER, 751);
    let lookalike = ledger.live[&pool.points[1]].clone();
    let create = ledger.build(&[funding], vec![lookalike, refund()], 1, vec![]);
    let other = ledger.commit(&create, "fund-an-unrelated-native-cell-under-the-retirement-reserve-lock");
    wrong_reserve[1] = other[0].clone();
    let tx = ledger.build(&wrong_reserve, legitimate.clone(), refund_index, vec![drain_entry.clone()]);
    ledger.reject(&tx, retirement_groups, "retirement-requires-the-native-reserve-sibling-outpoint");

    let native_principal = u64::try_from(principal(&ledger, &pool.points[1])).unwrap();
    let native_storage = occupied(&ledger.live[&pool.points[1]]);
    let token_storage = total(&ledger.live[&pool.points[2]]);
    let minimum_storage = total(&ledger.live[&minimum]);
    let funding = fragments.iter().map(|point| total(&ledger.live[point])).sum::<u64>();
    let payout_storage = occupied(&legitimate[payout_index]);
    let state_capacity = total(&ledger.live[&pool.points[0]]);
    let release_funding_capacity = total(&ledger.live[&release_funding]);
    let returned_at_drain = if atomic { state_capacity } else { 0 };
    let tx = ledger.build(&inputs, legitimate, refund_index, vec![drain_entry]);
    let drained = ledger.commit(&tx, "drain-native-pool-and-burn-the-minimum-lp-cell");
    assert!(pool.points.iter().chain([&minimum]).all(|point| !ledger.live.contains_key(point)));
    let token_base_units = value(&ledger, &drained[payout_index]);
    assert_eq!(token_base_units, number(&trace[1], "b"));
    assert_eq!(total(&ledger.live[&drained[payout_index]]), payout_storage);
    assert_eq!(
        total(&ledger.live[&drained[refund_index]]),
        funding + native_principal + native_storage + token_storage + minimum_storage + returned_at_drain - payout_storage - FEE
    );

    let mut gross_refund = total(&ledger.live[&drained[refund_index]]) + FEE;
    let mut total_owner_funding = funding;
    if !atomic {
        assert_eq!(total(&ledger.live[&drained[0]]), state_capacity);
        let receipt = release(&programs, &ledger, &drained[0], &release_funding);
        let released = ledger.commit(&receipt, "release-retired-native-pool-state-deposit");
        assert!(!ledger.live.contains_key(&drained[0]));
        assert!(ledger.live[&released[0]].0.type_().is_none());
        assert_eq!(total(&ledger.live[&released[0]]), release_funding_capacity + state_capacity - FEE);
        gross_refund += total(&ledger.live[&released[0]]) + FEE;
        total_owner_funding += release_funding_capacity;
    }
    assert!(ledger.live.values().all(|(output, _)| {
        ![&pool.cells.identity, &pool.cells.lp].into_iter().any(|script| output.type_().to_opt().as_ref() == Some(script))
    }));

    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(programs.evidence_namespace);
    ledger.archive(&archive, &programs.all());
    RetirementPayout {
        native_principal,
        token_base_units,
        refunded_protocol_capacity: gross_refund - total_owner_funding - native_principal,
        token_output_occupied: payout_storage,
        total_owner_funding,
    }
}
