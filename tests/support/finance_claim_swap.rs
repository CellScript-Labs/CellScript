use super::*;

#[path = "../../examples/finance_client/claim_accounting.rs"]
#[allow(dead_code)]
mod claim_accounting;
#[path = "../../examples/finance_client/claim_cells.rs"]
#[allow(dead_code)]
mod claim_cells;

use claim_cells::{ClaimCells, ClaimDeployment};

const PROVIDER: u8 = 0x61;
const HOLDER: u8 = 0x62;

struct Vault {
    cells: ClaimCells,
    asset: packed::Script,
    supply: u128,
    points: Vec<packed::OutPoint>,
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
            return cell(owner_lock(HOLDER), None, vec![]);
        }
        cell(
            owner_lock(HOLDER),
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
    let finance = programs._directory.path().join("finance");
    let control = Program::compile(&finance.join("concentrated-state-lock"), "claim-state-lock", false);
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
    let claims = Program::compile(&finance.join("claims"), "claim-swap", true);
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
    let claims = &claim_programs.claims;
    let cells = claim_programs.deployment.open(asset, funding, 0).unwrap();
    let mut vault = Vault { cells, asset: asset.clone(), supply, points: Vec::new() };
    let entry = claims.witness(&[Arg::U64(0), Arg::U64(0)]);
    let fee = ledger.seed_funding(HOLDER, ordinal);
    let mut genesis = vault.outputs(claims, &programs.reserve, 0, 0);
    genesis.extend([ledger.live[funding].clone(), cell(owner_lock(HOLDER), None, vec![])]);
    let tx = ledger.build(&[funding.clone(), fee], genesis, 3, vec![entry.clone()]);
    let points = ledger.commit(&tx, "open-amm-funding-vault");
    let fee = ledger.seed_funding(HOLDER, ordinal + 1);
    let mut deposit = vault.outputs(claims, &programs.reserve, supply, 1);
    deposit.extend([
        vault.change(claims, supply),
        token(&programs.asset, asset, HOLDER, value(ledger, &points[2]) - supply),
        cell(owner_lock(HOLDER), None, vec![]),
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

#[test]
fn backed_claims_pay_both_directions_of_an_authentic_amm_swap() {
    let programs = Programs::compile();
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
            ledger.reject(&tx, &["Inputs[0].Type", "Inputs[3].Lock"], "claim-swap-cannot-credit-a-different-pool");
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
