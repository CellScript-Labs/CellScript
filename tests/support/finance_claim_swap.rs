use super::*;

#[path = "finance_signed_claim.rs"]
mod signed_claim;

#[path = "../../examples/finance_client/claim_accounting.rs"]
#[allow(dead_code)]
mod claim_accounting;
#[path = "../../examples/finance_client/claim_cells.rs"]
#[allow(dead_code)]
mod claim_cells;
#[path = "finance_native_claim_swap.rs"]
mod native_claim_swap;

use claim_cells::{ClaimCells, ClaimDeployment};

const PROVIDER: u8 = 0x61;
const HOLDER: u8 = 0x62;

struct Vault {
    cells: ClaimCells,
    asset: packed::Script,
    supply: u128,
    points: Vec<packed::OutPoint>,
    holder: u8,
}

impl Vault {
    fn outputs(&self, claims: &Program, reserve: &Program, supply: u128, revision: u64) -> Vec<Cell> {
        vec![
            cell(
                self.cells.state_lock.clone(),
                Some(self.cells.vault_type.clone()),
                claims.data("ClaimVault", &self.cells.vault_fields(supply, revision)),
            ),
            cell(
                self.cells.reserve_lock.clone(),
                Some(self.asset.clone()),
                reserve.data("ReserveData", &self.cells.reserve_fields(supply)),
            ),
        ]
    }

    fn change(&self, claims: &Program, amount: u128) -> Cell {
        if amount == 0 {
            return cell(owner_lock(self.holder), None, vec![]);
        }
        cell(
            owner_lock(self.holder),
            Some(self.cells.claim_type.clone()),
            claims.data("ClaimData", &[("amount", amount.to_le_bytes().to_vec())]),
        )
    }
}

struct ClaimPrograms {
    control: Program,
    claims: Program,
    deployment: ClaimDeployment,
}

fn claim_programs(programs: &Programs) -> ClaimPrograms {
    claim_programs_with_genesis(programs, [0x11; 32])
}

fn claim_programs_with_genesis(programs: &Programs, genesis: [u8; 32]) -> ClaimPrograms {
    let finance = programs._directory.path().join("finance");
    let control =
        Program::compile_entry_with_genesis(&finance.join("concentrated-state-lock"), "claim-state-lock", false, "verify", genesis);
    let mut bindings = String::from("module finance_claim_deployment;\n");
    for (function, digest) in [
        ("network_domain", [0x11; 32]),
        ("asset_code_hash", programs.asset.script(&[]).code_hash().unpack()),
        ("reserve_code_hash", programs.reserve.script(&[]).code_hash().unpack()),
        ("state_lock_code_hash", control.script(&[]).code_hash().unpack()),
        ("swap_pool_code_hash", programs.pool.script(&[]).code_hash().unpack()),
    ] {
        let literal = digest.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        bindings.push_str(&format!("public fn {function}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
    }
    std::fs::write(finance.join("claim-deployment/src/lib.cell"), bindings).unwrap();
    let claims = Program::compile_entry_with_genesis(&finance.join("claims"), "claim-swap", true, "verify", genesis);
    let deployment = ClaimDeployment {
        network: [0x11; 32],
        claims: claims.script(&[]).code_hash(),
        asset: programs.asset.script(&[]).code_hash(),
        reserve_lock: programs.reserve.script(&[]).code_hash(),
        state_lock: control.script(&[]).code_hash(),
    };
    ClaimPrograms { control, claims, deployment }
}

fn open_and_fund(
    asset: &packed::Script,
    funding: &packed::OutPoint,
    supply: u128,
    ordinal: u32,
    programs: &Programs,
    claim_programs: &ClaimPrograms,
    ledger: &mut Ledger,
) -> Vault {
    open_and_fund_for(asset, funding, supply, ordinal, programs, claim_programs, ledger, HOLDER)
}

fn open_and_fund_for(
    asset: &packed::Script,
    funding: &packed::OutPoint,
    supply: u128,
    ordinal: u32,
    programs: &Programs,
    claim_programs: &ClaimPrograms,
    ledger: &mut Ledger,
    holder: u8,
) -> Vault {
    let claims = &claim_programs.claims;
    let cells = claim_programs.deployment.open(asset, funding, 0).unwrap();
    let mut vault = Vault { cells, asset: asset.clone(), supply, points: Vec::new(), holder };
    let entry = claims.witness(&[Arg::U64(0), Arg::U64(0)]);
    let fee = ledger.seed_funding(holder, ordinal);
    let mut genesis = vault.outputs(claims, &programs.reserve, 0, 0);
    genesis.extend([ledger.live[funding].clone(), cell(owner_lock(holder), None, vec![])]);
    let tx = ledger.build(&[funding.clone(), fee], genesis, 3, vec![entry.clone()]);
    let points = ledger.commit(&tx, "open-amm-funding-vault");
    let fee = ledger.seed_funding(holder, ordinal + 1);
    let mut deposit = vault.outputs(claims, &programs.reserve, supply, 1);
    deposit.extend([
        vault.change(claims, supply),
        token(&programs.asset, asset, holder, value(ledger, &points[2]) - supply),
        cell(owner_lock(holder), None, vec![]),
    ]);
    let tx = ledger.build(
        &[points[0].clone(), points[1].clone(), points[2].clone(), fee],
        deposit,
        4,
        vec![entry.clone(), Bytes::new().pack(), entry],
    );
    vault.points = ledger.commit(&tx, "fund-amm-claim-from-real-asset");
    vault
}

pub(super) fn back_collected_asset(
    programs: &Programs,
    ledger: &mut Ledger,
    asset: &packed::Script,
    paid: &packed::OutPoint,
    holder: u8,
) -> u128 {
    let supply = value(ledger, paid);
    let installed = claim_programs(programs);
    for program in [&installed.control, &installed.claims] {
        let out_point = ledger.context.deploy_cell(Bytes::copy_from_slice(program.code()));
        ledger.deps.push(packed::CellDep::new_builder().out_point(out_point).build());
    }
    let vault = open_and_fund_for(asset, paid, supply, 560, programs, &installed, ledger, holder);
    assert!(!ledger.live.contains_key(paid));
    assert_eq!(value(ledger, &vault.points[1]), supply);
    assert_eq!(value(ledger, &vault.points[2]), supply);
    let claim = &ledger.live[&vault.points[2]].0;
    assert_eq!(claim.lock(), owner_lock(holder));
    assert_eq!(claim.type_().to_opt(), Some(vault.cells.claim_type));
    supply
}

#[test]
fn backed_claims_pay_both_directions_of_an_authentic_amm_swap() {
    let mut programs = Programs::compile();
    programs.evidence_namespace = "claim-swap-pool";
    let claim_programs = claim_programs(&programs);
    let claims = &claim_programs.claims;
    let installed = [programs.all().as_slice(), &[&claim_programs.control, claims]].concat();
    let mut ledger = Ledger::new(&installed, &[PROVIDER, HOLDER, 0x71, 0x72]);
    let (a, wallets_a) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wallets_b) = issue(&mut ledger, &programs.asset, 0x72);
    let mut provider = Wallet { key: PROVIDER, a: wallets_a[0].clone(), b: wallets_b[0].clone(), lp: None };
    let swaps = model(&[json!({"kind":"swap_a","amount":"1234"}), json!({"kind":"swap_b","amount":"4321"})]);
    let (mut pool, _) = initialise(&programs, &mut ledger, [a.clone(), b.clone()], &mut provider, &swaps[0]);
    let (unrelated, _) = initialise_configured(&programs, &mut ledger, [a.clone(), b.clone()], &mut provider, &swaps[0], 30, 2, 200);
    let unrelated_state = quoted_state(&ledger, &unrelated);
    let vault_a = open_and_fund(&a, &wallets_a[1], 2000, 301, &programs, &claim_programs, &mut ledger);
    let vault_b = open_and_fund(&b, &wallets_b[1], 4321, 311, &programs, &claim_programs, &mut ledger);

    for (step, (vault, sold_asset, bought_asset)) in [(vault_a, &a, &b), (vault_b, &b, &a)].into_iter().enumerate() {
        let quote = &swaps[step + 1];
        let sold = number(quote, "input");
        let paid = number(quote, "received");
        let remaining = vault.supply - sold;
        let fee = ledger.seed_funding(HOLDER, 320 + step as u32);
        let mut inputs = vault.points[..3].to_vec();
        inputs.extend(pool.points.iter().cloned());
        inputs.push(fee);
        let mut outputs = vault.outputs(claims, &programs.reserve, remaining, 2);
        outputs.extend([token(&programs.asset, bought_asset, HOLDER, paid), vault.change(claims, remaining)]);
        outputs.extend(state_outputs(&programs, &pool, quote));
        outputs.push(cell(owner_lock(HOLDER), None, vec![]));

        let vault_witness = claims.witness(&[Arg::U64(0), Arg::U64(0)]);
        let (a_max, b_max, min_a, min_b) = if step == 0 { (sold, 0, 0, paid) } else { (0, sold, paid, 0) };
        let pool_witness = programs.pool.witness(&[
            Arg::U64(5 + step as u64),
            Arg::U64(3),
            Arg::U64(4),
            Arg::U128(a_max),
            Arg::U128(b_max),
            Arg::U128(0),
            Arg::U128(min_a),
            Arg::U128(min_b),
            Arg::Hash([0; 32]),
        ]);
        let witnesses = vec![vault_witness.clone(), Bytes::new().pack(), vault_witness, pool_witness];

        if step == 0 {
            let mut redirected = outputs.clone();
            redirected[2] = token(&programs.asset, bought_asset, PROVIDER, paid);
            let tx = ledger.build(&inputs, redirected, 7, witnesses.clone());
            ledger.reject(&tx, &["Inputs[0].Type"], "claim-swap-payout-follows-the-holder-lock");

            let mut split = outputs.clone();
            split[2] = token(&programs.asset, bought_asset, HOLDER, paid - 1);
            split.push(token(&programs.asset, bought_asset, HOLDER, 1));
            let tx = ledger.build(&inputs, split, 7, witnesses.clone());
            ledger.reject(&tx, &["Inputs[0].Type"], "claim-swap-payout-must-equal-the-pool-debit");

            let mut other_pool = outputs.clone();
            other_pool[4..7].clone_from_slice(&state_outputs(&programs, &unrelated, quote));
            let tx = ledger.build(&inputs, other_pool, 7, witnesses.clone());
            ledger.reject(
                &tx,
                &["Inputs[0].Type", "Inputs[3].Lock", "Inputs[4].Lock", "Inputs[5].Lock"],
                "claim-swap-cannot-credit-a-different-pool",
            );
        }

        let tx = ledger.build(&inputs, outputs, 7, witnesses);
        let name = if step == 0 { "claim-swap-a-for-b" } else { "claim-swap-b-for-a" };
        let points = checked_commit_with("claim-swap", &installed, &mut ledger, &tx, name);
        let trade = ledger.records.last().unwrap();
        println!("{}: {} cycles, {} tx bytes", trade["case"], trade["transaction_cycles"], trade["transaction_bytes"]);
        pool.points = points[4..7].to_vec();
        pool.revision += 1;
        assert_model_state(quoted_state(&ledger, &pool), quote);
        let state = &ledger.live[&points[0]].1;
        assert_eq!(u128::from_le_bytes(state[64..80].try_into().unwrap()), remaining);
        assert_eq!(value(&ledger, &points[1]), remaining);
        assert_eq!(ledger.live[&points[1]].0.type_().to_opt().as_ref(), Some(sold_asset));
        assert_eq!(value(&ledger, &points[2]), paid);
        assert_eq!(ledger.live[&points[2]].0.type_().to_opt().as_ref(), Some(bought_asset));
        assert_eq!(ledger.live[&points[2]].0.lock(), owner_lock(HOLDER));
        if remaining == 0 {
            assert!(ledger.live[&points[3]].0.type_().is_none());
        } else {
            assert_eq!(value(&ledger, &points[3]), remaining);
        }
        assert_eq!(quoted_state(&ledger, &unrelated), unrelated_state);
    }
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/claim-swap");
    ledger.archive(&archive, &installed);
}

#[test]
fn backed_claims_fund_an_atomic_pool_deposit() {
    let mut programs = Programs::compile();
    programs.evidence_namespace = "claim-liquidity-pool";
    let claim_programs = claim_programs(&programs);
    let claims = &claim_programs.claims;
    let installed = [programs.all().as_slice(), &[&claim_programs.control, claims]].concat();
    let mut ledger = Ledger::new(&installed, &[PROVIDER, HOLDER, 0x71, 0x72]);
    let (a, wallets_a) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wallets_b) = issue(&mut ledger, &programs.asset, 0x72);
    let mut provider = Wallet { key: PROVIDER, a: wallets_a[0].clone(), b: wallets_b[0].clone(), lp: None };
    let model = model(&[json!({"kind":"deposit","a":"1000","b":"10000"})]);
    let (mut pool, _) = initialise(&programs, &mut ledger, [a.clone(), b.clone()], &mut provider, &model[0]);
    let vault_a = open_and_fund(&a, &wallets_a[1], 1_000, 401, &programs, &claim_programs, &mut ledger);
    let vault_b = open_and_fund(&b, &wallets_b[1], 10_000, 411, &programs, &claim_programs, &mut ledger);
    let expected = &model[1];
    let minted = number(expected, "minted");
    let used_a = number(expected, "usedA");
    let used_b = number(expected, "usedB");
    let remaining_b = vault_b.supply - used_b;
    assert_eq!((minted, used_a, used_b, remaining_b), (2236, 1000, 5000, 5000));

    let witnesses = |owner, minimum| {
        let mut entries = vec![packed::WitnessArgs::default().as_bytes().pack(); 9];
        entries[0] = witness(&programs.pool, 9, 0, vault_a.supply, vault_b.supply, minimum, 0, 0, owner);
        for (vault_in, vault_out) in [(3, 4), (6, 7)] {
            let entry = claims.witness(&[Arg::U64(vault_in), Arg::U64(vault_out)]);
            entries[vault_in as usize] = entry.clone();
            entries[vault_in as usize + 2] = entry;
        }
        entries
    };
    let fee = ledger.seed_funding(HOLDER, 420);
    let claim_capacity = ledger.live[&vault_a.points[2]].0.capacity();
    let inputs = [&pool.points[..], &vault_a.points[..3], &vault_b.points[..3], std::slice::from_ref(&fee)].concat();
    let mut outputs = state_outputs(&programs, &pool, expected);
    outputs.push(shares(&programs.lp, &pool, owner_lock(HOLDER), minted));
    outputs.extend(vault_a.outputs(claims, &programs.reserve, 0, 2));
    outputs.push(vault_a.change(claims, 0));
    outputs.extend(vault_b.outputs(claims, &programs.reserve, remaining_b, 2));
    outputs.push(vault_b.change(claims, remaining_b));
    outputs.push(cell(owner_lock(HOLDER), None, vec![]));

    let mut redirected = outputs.clone();
    redirected[3] = shares(&programs.lp, &pool, owner_lock(PROVIDER), minted);
    let tx = ledger.build(&inputs, redirected, 10, witnesses(PROVIDER, minted));
    ledger.reject(&tx, &["Inputs[3].Type", "Inputs[6].Type"], "claim-funded-liquidity-rejects-a-different-lp-holder");

    let mut mismatched = outputs.clone();
    mismatched[4..6].clone_from_slice(&vault_a.outputs(claims, &programs.reserve, 1, 2));
    mismatched[6] = vault_a.change(claims, 1);
    let additional = vault_a.points[3].clone();
    mismatched.push(token(&programs.asset, &a, HOLDER, value(&ledger, &additional) - 1));
    let mixed_funding = [inputs.as_slice(), std::slice::from_ref(&additional)].concat();
    let tx = ledger.build(&mixed_funding, mismatched, 10, witnesses(HOLDER, minted));
    ledger.reject(&tx, &["Inputs[3].Type"], "another-funding-cell-cannot-cover-a-claim-debit-shortfall");

    let tx = ledger.build(&inputs, outputs.clone(), 10, witnesses(HOLDER, minted + 1));
    ledger.reject(&tx, &["Inputs[0].Lock"], "claim-funded-liquidity-enforces-the-minimum-lp-credit");

    let tx = ledger.build(&inputs, outputs, 10, witnesses(HOLDER, minted));
    let points = checked_commit_with("claim-liquidity", &installed, &mut ledger, &tx, "two-backed-claims-fund-one-lp-deposit");
    let trade = ledger.records.last().unwrap();
    println!(
        "{}: {} cycles, {} tx bytes, {} witness bytes",
        trade["case"], trade["transaction_cycles"], trade["transaction_bytes"], trade["witness_bytes"]
    );
    pool.points = points[..3].to_vec();
    assert_model_state(quoted_state(&ledger, &pool), expected);
    assert_eq!(value(&ledger, &points[3]), minted);
    assert_eq!(value(&ledger, &points[5]), 0);
    assert!(ledger.live[&points[6]].0.type_().is_none());
    assert_eq!(ledger.live[&points[6]].0.capacity(), claim_capacity);
    assert_eq!(value(&ledger, &points[8]), remaining_b);
    assert_eq!(value(&ledger, &points[9]), remaining_b);
    assert_eq!(ledger.live[&points[9]].0.lock(), owner_lock(HOLDER));
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/claim-liquidity");
    ledger.archive(&archive, &installed);
}
