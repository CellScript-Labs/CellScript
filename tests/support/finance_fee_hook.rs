//! Signed pool trades with an authenticated fee decision under both hook routes.

use super::finance_hook_comparison::{attach_genesis, attach_transition, change_state_data, hash_literal, trusted};
use super::*;
use cellscript::package::PackageManager;
use cellscript_artifact_checker::ckb_blake2b256;
use ckb_testtool::ckb_types::core::Capacity;

const TRADER: u8 = 0x61;
const GOVERNOR: u8 = 0x73;

#[path = "finance_protocol_fees.rs"]
mod treasury;

fn bind_pool(
    programs: &mut Programs,
    callback: Option<&Program>,
    state: &Program,
    hold: &Program,
    treasury: Option<&treasury::Deployment<'_>>,
) {
    let root = programs._directory.path().join("finance/pool");
    let manager = PackageManager::new(&root);
    if treasury.is_some() {
        let path = root.join("Cell.toml");
        let manifest = std::fs::read_to_string(&path).unwrap();
        let text =
            manifest.replacen("[dependencies]\n", "[dependencies]\nfinance_protocol_fees = { path = \"../protocol-fees\" }\n", 1);
        std::fs::write(path, text).unwrap();
    }
    let mut manifest = manager.read_manifest().unwrap();
    let check_rate = if let Some(callback) = callback {
        let mut binding = trusted(callback, "fee_callback");
        binding.name = "swap-fee-bps".into();
        binding.scope = "lock:verify_fee".into();
        binding.source_identity = "finance_fee_hook::fee_callback".into();
        binding.applicability = "fixed-role wallet swaps with a continuing FeeState".into();
        binding.guarantees = vec!["returns the authenticated basis point rate for this epoch and mode".into()];
        let hash = hash_literal(&ckb_blake2b256(callback.code()));
        manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers = vec![binding];
        format!("require ckb::trusted_spawn_read_cell_dep_u64(7, {hash}) == quoted_fee;")
    } else {
        String::new()
    };
    manager.write_manifest(&manifest).unwrap();
    let policy_hash = hash_literal(&ckb_blake2b256(state.code()));
    let hold_hash = hash_literal(hold.script(&[]).calc_script_hash().as_slice());
    let governor = hash_literal(owner_lock(GOVERNOR).calc_script_hash().as_slice());
    let liquidity = if treasury.is_some() {
        r#"
    if (mode == 3) || (mode == 4) {
        require (input_base == 0) && (quoted_fee == 0) && (fee_epoch == 0);
        require check_pool(mode, input_base, output_base, amounts, owner);
        return true;
    }
"#
    } else {
        ""
    };
    let (treasury_genesis, charges) = if let Some(treasury) = treasury {
        let type_hash = hash_literal(&ckb_blake2b256(treasury.state.code()));
        let vault_hash = hash_literal(&ckb_blake2b256(treasury.vault.code()));
        let beneficiary = hash_literal(owner_lock(treasury.beneficiary).calc_script_hash().as_slice());
        let share_bps = treasury.share_bps;
        (
            format!(
                r#"
        let treasury = source::output(9);
        ckb::require_cell_type_script_hash_type(treasury, {type_hash}, 4);
        ckb::require_cell_type_args32(treasury, ckb::cell_type_hash(pool).0);
        ckb::require_cell_lock_hash(treasury, {hold_hash});
        require ckb::cell_data_size(treasury) == 200;
        let terms = ckb::output::<ProtocolState>(9).data;
        require (terms.beneficiary == {beneficiary}) && (terms.share_bps == {share_bps});
        let vault = source::output(10);
        ckb::require_cell_lock_script_hash_type(vault, {vault_hash}, 4);
        ckb::require_cell_lock_args32(vault, ckb::cell_type_hash(treasury).0);
        ckb::require_cell_lock_hash(source::output(11), ckb::cell_lock_hash(vault));
"#
            ),
            format!(
                r#"
    let treasury = source::input(7);
    ckb::require_cell_type_script_hash_type(treasury, {type_hash}, 4);
    ckb::require_cell_type_args32(treasury, ckb::cell_type_hash(source::input(0)).0);
    ckb::require_cell_type_hash(source::output(7), ckb::cell_type_hash(treasury));
    let gross = protocol_gross();
    require gross != 0;
    let charges = SwapFee::Protocol(new SwapCharges {{ bps: quoted_fee, gross, share_bps: {share_bps} }});
"#
            ),
        )
    } else {
        (String::new(), "let charges = SwapFee::Authenticated(quoted_fee);".to_string())
    };
    let entry = format!(
        r#"
public lock verify_fee(witness mode: u64, witness input_base: u64, witness output_base: u64, witness a_max: u128,
    witness b_max: u128, witness shares: u128, witness min_a: u128, witness min_b: u128, witness owner: Hash,
    witness quoted_fee: u64, witness fee_epoch: u64,) {{
    let amounts = new WitnessAmounts {{ a_max, b_max, shares, min_a, min_b }};
    let pool = source::output(0);
    require output_base == 0;
    if mode == 0 {{
        require (input_base == 1) && (quoted_fee == 0) && (fee_epoch == 0);
        let policy = source::output(8);
        ckb::require_cell_type_script_hash_type(policy, {policy_hash}, 4);
        ckb::require_cell_type_args32(policy, ckb::cell_type_hash(pool).0);
        ckb::require_cell_lock_hash(policy, {hold_hash});
        require ckb::cell_data_size(policy) == 144;
        require Hash::from_bytes(ckb::cell_data_bytes32(policy, 32)) == {governor};
        {treasury_genesis}
        require check_pool(mode, input_base, output_base, amounts, owner);
        return true;
    }}
    {liquidity}
    require (input_base == 0) && ((mode == 1) || (mode == 2) || (mode == 10) || (mode == 11));
    require quoted_fee <= 1000;
    let old = source::input(6);
    let next = source::output(6);
    ckb::require_cell_type_script_hash_type(old, {policy_hash}, 4);
    ckb::require_cell_type_args32(old, ckb::cell_type_hash(source::input(0)).0);
    ckb::require_cell_type_hash(next, ckb::cell_type_hash(old));
    {check_rate}
    {charges}
    require check_pool_execution(mode, input_base, output_base, amounts, owner, false, charges);
    return true;
}}
"#
    );
    let source = root.join("src/main.cell");
    let mut content = std::fs::read_to_string(&source).unwrap();
    if treasury.is_some() {
        content = content
            .replace("module finance_pool;", "module finance_pool;\nuse finance_protocol_fees::{ProtocolState, protocol_gross};");
    }
    content.push_str(&entry);
    std::fs::write(source, content).unwrap();
    programs.pool = Program::compile_entry(&root, "fee-pool", false, "verify_fee");
}

#[derive(Clone)]
struct Policy {
    governor: packed::Byte32,
    epoch: u64,
    base: u64,
    exact_output: u64,
    last_pool_revision: u64,
    last_bps: u64,
    transcript: [u8; 32],
}

impl Policy {
    fn encode(&self, program: &Program, pool_id: &packed::Byte32) -> Vec<u8> {
        program.data(
            "FeeState",
            &[
                ("pool", pool_id.as_slice().to_vec()),
                ("governor", self.governor.as_slice().to_vec()),
                ("permissions", 1u64.to_le_bytes().to_vec()),
                ("epoch", self.epoch.to_le_bytes().to_vec()),
                ("base_bps", self.base.to_le_bytes().to_vec()),
                ("exact_output_bps", self.exact_output.to_le_bytes().to_vec()),
                ("last_pool_revision", self.last_pool_revision.to_le_bytes().to_vec()),
                ("last_bps", self.last_bps.to_le_bytes().to_vec()),
                ("transcript", self.transcript.to_vec()),
            ],
        )
    }
}

fn update_transaction(ledger: &Ledger, policy: &packed::OutPoint, funding: &packed::OutPoint, new_data: Vec<u8>) -> TransactionView {
    ledger.build(
        &[funding.clone(), policy.clone()],
        vec![(ledger.live[policy].0.clone(), Bytes::from(new_data)), cell(owner_lock(GOVERNOR), None, vec![])],
        1,
        vec![],
    )
}

struct Quote {
    mode: u64,
    amount: u128,
    epoch: u64,
    bps: u64,
}

impl Quote {
    fn forward(&self) -> bool {
        self.mode == 1 || self.mode == 10
    }

    fn settle(&self, pool: quote::PoolState) -> quote::SwapQuote {
        let state = quote::PoolState { fee_bps: self.bps, ..pool };
        let direction = if self.forward() { quote::Direction::AForB } else { quote::Direction::BForA };
        if self.mode < 10 {
            quote::swap_exact_in(state, direction, self.amount, 0).unwrap()
        } else {
            quote::swap_exact_out(state, direction, self.amount, quote::MAX_AMOUNT).unwrap()
        }
    }

    fn witness(&self, pool: &Program, settled: &quote::SwapQuote, tighten: bool) -> packed::Bytes {
        let input = settled.amount_in;
        let output = settled.amount_out;
        let limit_in = input - u128::from(tighten && self.mode >= 10);
        let limit_out = output + u128::from(tighten && self.mode < 10);
        let (a, b, min_a, min_b) = match self.mode {
            1 => (input, 0, 0, limit_out),
            2 => (0, input, limit_out, 0),
            10 => (limit_in, output, 0, 0),
            11 => (output, limit_in, 0, 0),
            _ => unreachable!("fee witness supports wallet swap modes"),
        };
        let mut args = witness_args(self.mode, 0, a, b, 0, min_a, min_b, TRADER).to_vec();
        args.extend([Arg::U64(self.bps), Arg::U64(self.epoch)]);
        pool.witness(&args)
    }

    fn transaction_quote(
        &self,
        pool: &Program,
        state: quote::PoolState,
        tighten: bool,
        share: Option<u64>,
    ) -> (quote::SwapQuote, packed::Bytes) {
        let mut settled = self.settle(state);
        let mut entry_witness = self.witness(pool, &settled, tighten);
        if let Some(share) = share {
            let protocol = treasury::protocol_cut(settled.amount_in, self.bps, share);
            if self.forward() {
                settled.next.reserve_a -= protocol;
            } else {
                settled.next.reserve_b -= protocol;
            }
            let raw = entry_witness.raw_data();
            let args = packed::WitnessArgs::from_slice(&raw).unwrap();
            let mut cut_witness = b"CSCUTv1\0".to_vec();
            cut_witness.extend(u64::try_from(settled.amount_in).unwrap().to_le_bytes());
            entry_witness = args.as_builder().output_type(Some(Bytes::from(cut_witness)).pack()).build().as_bytes().pack();
        }
        (settled, entry_witness)
    }
}

fn swap_candidate(
    programs: &Programs,
    ledger: &Ledger,
    pool: &Pool,
    wallet: &Wallet,
    funding: &packed::OutPoint,
    quote: &Quote,
    tighten: bool,
) -> (TransactionView, quote::SwapQuote) {
    swap_with_split(programs, ledger, pool, wallet, funding, quote, tighten, None)
}

fn swap_with_split(
    programs: &Programs,
    ledger: &Ledger,
    pool: &Pool,
    wallet: &Wallet,
    funding: &packed::OutPoint,
    quote: &Quote,
    tighten: bool,
    share: Option<u64>,
) -> (TransactionView, quote::SwapQuote) {
    let (settled, entry_witness) = quote.transaction_quote(&programs.pool, quoted_state(ledger, pool), tighten, share);
    let mut outputs = vec![
        cell(
            pool.controller.clone(),
            Some(pool.identity.clone()),
            pool_data(&programs.pool, pool, settled.next.reserve_a, settled.next.reserve_b, settled.next.total_lp, pool.revision + 1),
        ),
        reserve(&programs.reserve, pool, 0, settled.next.reserve_a),
        reserve(&programs.reserve, pool, 1, settled.next.reserve_b),
    ];
    let [a, b] = [value(ledger, &wallet.a), value(ledger, &wallet.b)];
    let [a, b] = if quote.forward() {
        [a - settled.amount_in, b + settled.amount_out]
    } else {
        [a + settled.amount_out, b - settled.amount_in]
    };
    outputs.extend([
        token(&programs.asset, &pool.assets[0], wallet.key, a),
        token(&programs.asset, &pool.assets[1], wallet.key, b),
        cell(owner_lock(wallet.key), None, vec![]),
    ]);
    let mut inputs = pool.points.clone();
    inputs.extend([funding.clone(), wallet.a.clone(), wallet.b.clone()]);
    let tx = ledger.build(&inputs, outputs, 5, vec![entry_witness, programs.asset.witness(&[]), programs.asset.witness(&[])]);
    (tx, settled)
}

fn fee_transcript(
    ledger: &Ledger,
    tx: &TransactionView,
    pool_id: &packed::Byte32,
    policy: &packed::OutPoint,
    quote: &Quote,
) -> [u8; 32] {
    let entry = packed::WitnessArgs::from_slice(&tx.witnesses().get(0).unwrap().raw_data()).unwrap();
    let pool_predecessor = tx.inputs().get(0).unwrap().previous_output();
    ckb_blake2b256(
        &[
            &[1],
            pool_id.as_slice(),
            pool_predecessor.as_slice(),
            &ckb_blake2b256(&ledger.live[&pool_predecessor].1),
            &ckb_blake2b256(&tx.outputs_data().get(0).unwrap().raw_data()),
            policy.as_slice(),
            &ckb_blake2b256(&ledger.live[policy].1),
            &quote.epoch.to_le_bytes(),
            &quote.bps.to_le_bytes(),
            &ckb_blake2b256(&entry.input_type().to_opt().unwrap().raw_data()),
        ]
        .concat(),
    )
}

fn attach_fee(
    ledger: &Ledger,
    program: &Program,
    tx: &TransactionView,
    pool_id: &packed::Byte32,
    point: &packed::OutPoint,
    policy: &Policy,
    quote: &Quote,
) -> (TransactionView, Policy) {
    let pool_output = tx.outputs_data().get(0).unwrap().raw_data();
    let next = Policy {
        last_pool_revision: u64::from_le_bytes(pool_output[256..264].try_into().unwrap()),
        last_bps: quote.bps,
        transcript: fee_transcript(ledger, tx, pool_id, point, quote),
        ..policy.clone()
    };
    (attach_transition(ledger, tx, point, &next.encode(program, pool_id)), next)
}

#[derive(Debug, PartialEq, Eq)]
struct Effects {
    reserves: [u128; 2],
    wallet: [u128; 2],
    supply: u128,
    capacity: u64,
    epoch: u64,
    rates: Vec<u64>,
}

fn run(child: bool) -> Effects {
    let mut programs = Programs::compile();
    programs.evidence_namespace = if child { "fee-child" } else { "fee-type" };
    let root = programs._directory.path().join("finance/fee-hook");
    let callback = child.then(|| Program::compile_entry(&root, "fee-callback", true, "fee_callback"));
    let entry = if child { "child_policy" } else { "receipt_policy" };
    let state = Program::compile_entry(&root, "fee-policy", true, entry);
    let hold = Program::compile_entry(&root, "fee-hold", false, "hold");
    bind_pool(&mut programs, callback.as_ref(), &state, &hold, None);
    let executables = programs.all().into_iter().chain([&state, &hold]).collect::<Vec<_>>();
    let mut ledger = Ledger::new(&programs.all(), &[TRADER, GOVERNOR, 0x71, 0x72]);
    assert_eq!(ledger.deps.len(), 7);
    for executable in callback.iter().chain([&state, &hold]) {
        let point = ledger.context.deploy_cell(Bytes::copy_from_slice(executable.code()));
        ledger.deps.push(packed::CellDep::new_builder().out_point(point).build());
    }
    let (a, wa) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wb) = issue(&mut ledger, &programs.asset, 0x72);
    let mut wallet = Wallet { key: TRADER, a: wa[0].clone(), b: wb[0].clone(), lp: None };
    let reference = model(&[
        json!({"kind":"swap_a","amount":"3000","fee":75}),
        json!({"kind":"swap_b","amount":"2500","fee":75}),
        json!({"kind":"swap_a_out","amount":"5085","fee":125}),
        json!({"kind":"swap_b_out","amount":"1234","fee":125}),
        json!({"kind":"swap_a","amount":"877","fee":0}),
        json!({"kind":"swap_b_out","amount":"555","fee":1000}),
    ]);
    let (pool, initial) =
        initialise_candidate_with_quote(&programs, &mut ledger, [a, b], &wallet, &reference[0], [30, 1], 100, Some([0, 0]));
    let mut policy = Policy {
        governor: owner_lock(GOVERNOR).calc_script_hash(),
        epoch: 0,
        base: 30,
        exact_output: 30,
        last_pool_revision: 0,
        last_bps: 0,
        transcript: [0; 32],
    };
    let pool_type = pool.identity.calc_script_hash();
    let (output, data) = cell(hold.script(&[]), Some(state.script(pool_type.as_slice())), policy.encode(&state, &pool_type));
    let occupied = output.occupied_capacity(Capacity::bytes(data.len()).unwrap()).unwrap().as_u64();
    ledger.reject(&initial, &["Inputs[1].Lock"], "dynamic-mode-requires-its-policy-at-genesis");
    let initial = attach_genesis(&ledger, &initial, &(output.as_builder().capacity(occupied).build(), data));
    let mut point = packed::OutPoint::new(initial.hash(), 8);
    let (mut pool, _) =
        finish_initialisation(programs.evidence_namespace, &executables, &mut ledger, &mut wallet, pool, &initial, 100);

    let trades = [(1, 3_000, 75), (2, 2_500, 75), (10, 5_085, 125), (11, 1_234, 125), (1, 877, 0), (11, 555, 1000)];
    let mut rates = Vec::new();
    for (i, (mode, amount, bps)) in trades.into_iter().enumerate() {
        if i == 0 || i == 4 {
            let [base, exact_output] = if i == 0 { [75, 125] } else { [0, 1000] };
            let updated = Policy { epoch: policy.epoch + 1, base, exact_output, ..policy.clone() };
            let funding = ledger.seed_funding(GOVERNOR, 360 + i as u32);
            let wrong_owner = ledger.seed_funding(TRADER, 360 + i as u32);
            let unauthorized = update_transaction(&ledger, &point, &wrong_owner, updated.encode(&state, &pool_type));
            ledger.reject(&unauthorized, &["Inputs[1].Type"], "fee-governor-must-sign");
            for (bad, label) in [
                (Policy { exact_output: 10_000, ..updated.clone() }, "fee-update-rejects-entire-input-rate"),
                (Policy { epoch: updated.epoch + 1, ..updated.clone() }, "fee-update-rejects-skipped-epoch"),
                (Policy { governor: owner_lock(TRADER).calc_script_hash(), ..updated.clone() }, "fee-update-rejects-governor-change"),
            ] {
                let tx = update_transaction(&ledger, &point, &funding, bad.encode(&state, &pool_type));
                ledger.reject(&tx, &["Inputs[1].Type"], label);
            }
            let tx = update_transaction(&ledger, &point, &funding, updated.encode(&state, &pool_type));
            let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, "update-fee-policy");
            assert!(!ledger.live.contains_key(&point));
            point = out[0].clone();
            policy = updated;
        }
        let quote = Quote { mode, amount, epoch: policy.epoch, bps };
        let funding = ledger.seed_funding(TRADER, 400 + i as u32);
        let (base, settled) = swap_candidate(&programs, &ledger, &pool, &wallet, &funding, &quote, false);
        let step = &reference[i + 1];
        assert_model_state(settled.next, step);
        assert_eq!((settled.amount_in, settled.amount_out), (number(step, "input"), number(step, "received")));
        ledger.reject(&base, &["Inputs[0].Lock"], "dynamic-swap-requires-live-fee-state");
        let (tx, next) = attach_fee(&ledger, &state, &base, &pool_type, &point, &policy, &quote);
        if i == 0 || i == 4 {
            let wrong = Quote { bps: if bps == 0 { 50 } else { 0 }, ..quote };
            let bad = swap_candidate(&programs, &ledger, &pool, &wallet, &funding, &wrong, false).0;
            let forged = attach_fee(&ledger, &state, &bad, &pool_type, &point, &policy, &wrong).0;
            let error_group = if child { "Inputs[0].Lock" } else { "Inputs[6].Type" };
            ledger.reject(&forged, &[error_group], "economically-valid-trade-at-unauthorized-rate");
            let stale_quote = Quote { epoch: quote.epoch - 1, ..quote };
            let stale = swap_candidate(&programs, &ledger, &pool, &wallet, &funding, &stale_quote, false).0;
            let stale = attach_fee(&ledger, &state, &stale, &pool_type, &point, &policy, &stale_quote).0;
            ledger.reject(&stale, &[error_group], "new-policy-rejects-signed-stale-epoch");
        }
        if i == 0 || i == 2 {
            let bad = swap_candidate(&programs, &ledger, &pool, &wallet, &funding, &quote, true).0;
            let bad = attach_fee(&ledger, &state, &bad, &pool_type, &point, &policy, &quote).0;
            ledger.reject(&bad, &["Inputs[0].Lock"], "authorized-fee-respects-trader-limit");
        }
        if i == 1 {
            let replay = Policy { transcript: policy.transcript, ..next.clone() }.encode(&state, &pool_type);
            ledger.reject(&change_state_data(&tx, 6, &replay), &["Inputs[6].Type"], "fee-receipt-binds-current-signed-entry");
        }
        let points = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, "signed-fee-swap");
        let record = ledger.records.last().unwrap();
        let cycles = record["transaction_cycles"].as_u64().unwrap();
        assert!(
            cycles < 10_000_000
                && record["transaction_bytes"].as_u64().unwrap() < 4_096
                && record["witness_bytes"].as_u64().unwrap() < 512
        );
        println!("{entry} epoch {} mode {mode}, {bps} bps, gross {}, output {}, fee numerator {}, {cycles} cycles, {} transaction bytes, {} witness bytes",
            quote.epoch, settled.amount_in, settled.amount_out, settled.amount_in * u128::from(bps), record["transaction_bytes"], record["witness_bytes"]);
        pool.points = points[..3].to_vec();
        pool.revision += 1;
        wallet.a = points[3].clone();
        wallet.b = points[4].clone();
        point = points[6].clone();
        assert_eq!(ledger.live[&point].1.as_ref(), next.encode(&state, &pool_type));
        policy = next;
        rates.push(bps);
    }
    let final_pool = quoted_state(&ledger, &pool);
    assert_model_state(final_pool, &reference[6]);
    assert_eq!(final_pool.fee_bps, 30);
    Effects {
        reserves: [final_pool.reserve_a, final_pool.reserve_b],
        wallet: [value(&ledger, &wallet.a), value(&ledger, &wallet.b)],
        supply: final_pool.total_lp,
        capacity: u64::from(ledger.live[&point].0.capacity()),
        epoch: policy.epoch,
        rates,
    }
}

#[test]
fn governed_and_per_swap_fee_decisions_match_in_both_hook_routes() {
    let child = run(true);
    let receipt = run(false);
    assert_eq!(child, receipt);
    assert_eq!(child.rates, [75, 75, 125, 125, 0, 1000]);
    println!("{child:?}");
}

#[test]
fn fixed_fee_pool_rejects_an_economically_balanced_override() {
    let mut programs = Programs::compile();
    programs.evidence_namespace = "fee-fixed-boundary";
    let mut ledger = Ledger::new(&programs.all(), &[TRADER, 0x71, 0x72]);
    let (a, wa) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wb) = issue(&mut ledger, &programs.asset, 0x72);
    let mut wallet = Wallet { key: TRADER, a: wa[0].clone(), b: wb[0].clone(), lp: None };
    let trace = model(&[json!({"kind":"swap_a","amount":"3000"})]);
    let (pool, _) = initialise(&programs, &mut ledger, [a, b], &mut wallet, &trace[0]);
    let good = swap_transaction(&programs, &mut ledger, &pool, &wallet, &trace[1], 425);
    ledger.accept_candidate(&good, "fixed-fee-keeps-its-committed-rate");
    let alternate = Quote { mode: 1, amount: 3000, epoch: 0, bps: 75 }.settle(quoted_state(&ledger, &pool));
    assert_ne!(alternate.amount_out, number(&trace[1], "received"));
    let mut data = good.outputs_data().into_iter().collect::<Vec<_>>();
    data[0] = Bytes::from(pool_data(
        &programs.pool,
        &pool,
        alternate.next.reserve_a,
        alternate.next.reserve_b,
        alternate.next.total_lp,
        pool.revision + 1,
    ))
    .pack();
    data[1] = reserve(&programs.reserve, &pool, 0, alternate.next.reserve_a).1.pack();
    data[2] = reserve(&programs.reserve, &pool, 1, alternate.next.reserve_b).1.pack();
    data[4] = token(&programs.asset, &pool.assets[1], TRADER, value(&ledger, &wallet.b) + alternate.amount_out).1.pack();
    let mut witnesses = good.witnesses().into_iter().collect::<Vec<_>>();
    witnesses[0] = witness(&programs.pool, 1, 0, alternate.amount_in, 0, 0, 0, alternate.amount_out, TRADER);
    let wrong = good.as_advanced_builder().set_outputs_data(data).set_witnesses(witnesses.clone()).build();
    ledger.reject(&wrong, &["Inputs[0].Lock"], "fixed-pool-rejects-settlement-at-another-rate");

    let raw = witnesses[0].raw_data();
    let args = packed::WitnessArgs::from_slice(&raw).unwrap();
    let mut extended = args.input_type().to_opt().unwrap().raw_data().to_vec();
    extended.extend(75u64.to_le_bytes());
    extended.extend(0u64.to_le_bytes());
    witnesses[0] = args.as_builder().input_type(Some(Bytes::from(extended)).pack()).build().as_bytes().pack();
    let wrong = wrong.as_advanced_builder().set_witnesses(witnesses).build();
    ledger.reject(&wrong, &["Inputs[0].Lock"], "fixed-pool-rejects-appended-dynamic-fee-quote");
}
