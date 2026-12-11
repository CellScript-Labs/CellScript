use super::*;
use crate::finance_native_pool::seed_wallet;
use serde_json::json;
use std::fs;

#[path = "../../examples/finance_client/native_claim_campaign.rs"]
mod plan;
use plan::{Action, Command, Difference, Plan, Posting};

const OWNERS: [u8; 2] = [PROVIDER, HOLDER];
const BACKING: [u128; 2] = [250 * CKB, 250_000];
const CYCLES: u64 = 7_000_000;

struct Basis {
    programs: Programs,
    claims: ClaimPrograms,
    pool: NativePool,
    native: [NativeVault; 2],
    typed: [Vault; 2],
    ledger: Ledger,
    initial: [Owner; 2],
}

#[derive(Clone)]
struct Owner {
    wallet: [packed::OutPoint; 2],
    payouts: [Vec<packed::OutPoint>; 2],
    native: [packed::OutPoint; 2],
    typed: [packed::OutPoint; 3],
    revisions: [u64; 2],
    lp: Option<packed::OutPoint>,
    expected_wallet: [u128; 2],
    expected_backing: [u128; 2],
    expected_lp: u128,
}

impl Basis {
    fn new() -> Self {
        let mut programs = Programs::compile_pool_entry([0x11; 32], "verify_lifecycle");
        programs.evidence_namespace = "generated-native-claims";
        let claims = claim_programs(&programs);
        let installed = [programs.all().as_slice(), &[&claims.control, &claims.claims]].concat();
        let mut ledger = Ledger::new(&installed, &[PROVIDER, HOLDER, 0x71]);
        let (token, original) = issue(&mut ledger, &programs.asset, 0x71);
        let a = seed_wallet(PROVIDER, &mut ledger);
        let pool = initialise_native(
            &programs,
            &mut ledger,
            token.clone(),
            a,
            original[0].clone(),
            &model_with_reserves(plan::OPENING, &[])[0],
        );
        let opening = [
            [packed::OutPoint::new(pool.points[0].tx_hash(), 3), packed::OutPoint::new(pool.points[0].tx_hash(), 4)],
            [seed_wallet(HOLDER, &mut ledger), original[1].clone()],
        ];
        let [(a, a_tokens, first), (b, b_tokens, second)] = [0, 1].map(|i| {
            let owner = OWNERS[i];
            let (native, change) = issue_native_claims(&claims, &mut ledger, opening[i][0].clone(), owner, BACKING[0]);
            let typed = open_and_fund_for(&token, &opening[i][1], BACKING[1], 804, &programs, &claims, &mut ledger, owner);
            let wallet = [change, typed.points[3].clone()];
            let local = Owner {
                expected_wallet: [principal(&ledger, &wallet[0]), value(&ledger, &wallet[1])],
                wallet,
                payouts: Default::default(),
                native: [native.point.clone(), native.ticket.clone()],
                typed: typed.points[..3].to_vec().try_into().unwrap(),
                revisions: [1, 1],
                lp: None,
                expected_backing: BACKING,
                expected_lp: 0,
            };
            (native, typed, local)
        });
        Self { programs, claims, pool, native: [a, b], typed: [a_tokens, b_tokens], ledger, initial: [first, second] }
    }

    fn installed(&self) -> Vec<&Program> {
        [self.programs.all().as_slice(), &[&self.claims.control, &self.claims.claims]].concat()
    }

    fn entry(&self) -> packed::Bytes {
        self.claims.claims.witness(&[Arg::U64(0), Arg::U64(0)])
    }

    fn candidate(&self, run: &mut Run, command: &Command, posting: &Posting) -> TransactionView {
        let owner = OWNERS[command.owner];
        let prior = &run.owners[command.owner];
        let generation = run.revision + 1;
        let base = 1_000 + command.id * 4;
        let fee = run.ledger.seed_funding(owner, base);
        let pool = self.pool.outputs(&self.programs, &posting.step, generation);
        let change = native(owner, 0);
        match command.action {
            Action::ExactInput { native_sold, .. } | Action::ExactOutput { native_sold, .. } => {
                let swap =
                    Swap { step: &posting.step, exact_output: matches!(command.action, Action::ExactOutput { .. }), ordinal: base };
                let got = number(&posting.step, "received");
                let side = usize::from(!native_sold);
                let remaining = prior.expected_backing[side] - posting.claim_debit[side];
                let revision = prior.revisions[side] + 1;
                if native_sold {
                    let vault = &self.native[command.owner];
                    let capacity = u64::from(run.ledger.live[&prior.native[1]].0.capacity());
                    let mut outputs = vec![
                        native_state(&vault.cells, &self.claims.claims, remaining, revision),
                        token(&self.programs.asset, &self.pool.cells.token, owner, got),
                        native_claim_change(&vault.cells, &self.claims.claims, owner, remaining, capacity),
                    ];
                    outputs.extend(pool);
                    outputs.push(change);
                    let inputs = [&prior.native[..], &run.pool[..], &[fee]].concat();
                    let entries = vec![self.entry(), self.entry(), swap.entry(&self.programs.pool, 2, true)];
                    run.ledger.build(&inputs, outputs, 6, entries)
                } else {
                    let vault = &self.typed[command.owner];
                    let mut outputs = vault.outputs(&self.claims.claims, &self.programs.reserve, remaining, revision);
                    outputs.extend([native(owner, got), vault.change(&self.claims.claims, remaining)]);
                    outputs.extend(pool);
                    outputs.push(change);
                    let storage = payout_storage(&mut run.ledger, owner, base + 1);
                    let inputs = [&prior.typed[..], &run.pool[..], &[storage, fee]].concat();
                    let entries = vec![self.entry(), Bytes::new().pack(), self.entry(), swap.entry(&self.programs.pool, 3, false)];
                    run.ledger.build(&inputs, outputs, 7, entries)
                }
            }
            Action::Deposit | Action::Donate { .. } => {
                let [a, b] = [0, 1]
                    .map(|i| asset_amount(&run.ledger, &prior.wallet[i], i).checked_add_signed(posting.wallet_delta[i]).unwrap());
                let mut outputs = pool;
                outputs.extend([native(owner, a), token(&self.programs.asset, &self.pool.cells.token, owner, b)]);
                let (mode, a_max, b_max, shares) = match command.action {
                    Action::Donate { native, token } => (12, u128::from(native), u128::from(token), 0),
                    _ => {
                        let data = self.programs.lp.data("ShareData", &self.pool.cells.share_fields(posting.lp));
                        outputs.push(cell(owner_lock(owner), Some(self.pool.cells.lp.clone()), data));
                        (3, 8 * CKB, 20_000, posting.lp)
                    }
                };
                let change_slot = outputs.len();
                outputs.push(change);
                let inputs = [&run.pool[..], &[fee, prior.wallet[0].clone(), prior.wallet[1].clone()]].concat();
                let entries = vec![witness(&self.programs.pool, mode, 0, a_max, b_max, shares, 0, 0, owner)];
                run.ledger.build(&inputs, outputs, change_slot, entries)
            }
            Action::Withdraw => {
                let mut outputs = pool;
                let [a, b] = [number(&posting.step, "paidA"), number(&posting.step, "paidB")];
                outputs.extend([native(owner, a), token(&self.programs.asset, &self.pool.cells.token, owner, b), change]);
                let inputs = [&run.pool[..], &[fee, prior.lp.clone().unwrap()]].concat();
                let entries = vec![witness(&self.programs.pool, 4, 0, 0, 0, number(&posting.step, "burned"), a, b, owner)];
                run.ledger.build(&inputs, outputs, 5, entries)
            }
        }
    }

    fn redeem(&self, run: &mut Run, index: usize) -> Result<Value, Failure> {
        let owner = OWNERS[index];
        let active = &mut run.owners[index];
        let fee = run.ledger.seed_funding(owner, 1_300);
        let [native_amount, token_amount] = active.expected_backing;
        let storage = payout_storage(&mut run.ledger, owner, 1_301);
        let (native_ticket, typed_ticket) = (&run.ledger.live[&active.native[1]], &run.ledger.live[&active.typed[2]]);
        let native_storage = u64::from(native_ticket.0.capacity());
        let typed_storage = u64::from(typed_ticket.0.capacity());
        let native_vault = &self.native[index];
        let typed_vault = &self.typed[index];
        let inputs = [&active.native[..], &[storage], &active.typed[..], &[fee]].concat();
        let mut outputs = vec![
            native_state(&native_vault.cells, &self.claims.claims, 0, active.revisions[0] + 1),
            native(owner, native_amount),
            set_capacity(native(owner, 0), native_storage),
        ];
        outputs.extend(typed_vault.outputs(&self.claims.claims, &self.programs.reserve, 0, active.revisions[1] + 1));
        outputs.extend([
            token(&self.programs.asset, &self.pool.cells.token, owner, token_amount),
            set_capacity(native(owner, 0), typed_storage),
            native(owner, 0),
        ]);
        let typed_entry = self.claims.claims.witness(&[Arg::U64(3), Arg::U64(3)]);
        let entries = vec![self.entry(), self.entry(), Bytes::new().pack(), typed_entry.clone(), Bytes::new().pack(), typed_entry];
        let tx = run.ledger.build(&inputs, outputs, 7, entries);
        let name = "redeem-both-remaining-backed-claims";
        let id = plan::CLOSE_ID + index as u32;
        let points = run.ledger.try_commit(&tx, name, CYCLES).map_err(|error| Failure {
            signature: (id, "ckb-vm"),
            detail: error.to_string(),
            candidate: Some(run.ledger.record(&tx, name)),
        })?;
        let discrepancy = |property: &'static str| Failure {
            signature: (id, property),
            detail: "signed redemption differs from its closing account".to_owned(),
            candidate: run.ledger.records.last().cloned(),
        };
        for (slot, capacity) in [(2, native_storage), (6, typed_storage)] {
            let refund = &run.ledger.live[&points[slot]];
            if refund.0.lock() != owner_lock(owner)
                || refund.0.type_().is_some()
                || !refund.1.is_empty()
                || u64::from(refund.0.capacity()) != capacity
            {
                return Err(discrepancy("storage-refund"));
            }
        }
        if principal(&run.ledger, &points[0]) != 0 || value(&run.ledger, &points[4]) != 0 {
            return Err(discrepancy("closing-backing"));
        }
        active.payouts[0].push(points[1].clone());
        active.payouts[1].push(points[5].clone());
        active.expected_wallet[0] += native_amount;
        active.expected_wallet[1] += token_amount;
        active.expected_backing = [0; 2];
        if active.actual_wallet(&run.ledger, owner, &self.pool.cells.token) != Some(active.expected_wallet) {
            return Err(discrepancy("closing-wallet"));
        }
        Ok(json!({"owner":owner,"redeemed":[native_amount,token_amount],"wallet":active.expected_wallet,
                  "claim_backing":active.expected_backing,"claim_storage_refunds":[native_storage,typed_storage],
                  "retained_lp":active.expected_lp}))
    }
}

struct Run {
    ledger: Ledger,
    owners: [Owner; 2],
    pool: Vec<packed::OutPoint>,
    revision: u64,
    postings: Vec<Value>,
    closing: Vec<Value>,
}

fn asset_amount(ledger: &Ledger, point: &packed::OutPoint, side: usize) -> u128 {
    if side == 0 {
        principal(ledger, point)
    } else {
        value(ledger, point)
    }
}

impl Owner {
    fn actual_wallet(&self, ledger: &Ledger, owner: u8, asset: &packed::Script) -> Option<[u128; 2]> {
        let mut balances = [0; 2];
        for (side, total) in balances.iter_mut().enumerate() {
            for point in std::iter::once(&self.wallet[side]).chain(&self.payouts[side]) {
                let cell = ledger.live.get(point)?;
                let ty = cell.0.type_().to_opt();
                if cell.0.lock() != owner_lock(owner)
                    || (side == 0 && (ty.is_some() || !cell.1.is_empty()))
                    || (side == 1 && (ty.as_ref() != Some(asset) || cell.1.len() != 16))
                {
                    return None;
                }
                *total += asset_amount(ledger, point, side);
            }
        }
        Some(balances)
    }

    fn advance(&mut self, command: &Command, posting: &Posting, points: &[packed::OutPoint]) -> usize {
        for (side, delta) in posting.wallet_delta.into_iter().enumerate() {
            self.expected_wallet[side] = self.expected_wallet[side].checked_add_signed(delta).unwrap();
            self.expected_backing[side] -= posting.claim_debit[side];
        }
        self.expected_lp = posting.lp;
        match command.action {
            Action::ExactInput { native_sold: true, .. } | Action::ExactOutput { native_sold: true, .. } => {
                self.revisions[0] += 1;
                self.native = [points[0].clone(), points[2].clone()];
                self.payouts[1].push(points[1].clone());
                3
            }
            Action::ExactInput { native_sold: false, .. } | Action::ExactOutput { native_sold: false, .. } => {
                self.revisions[1] += 1;
                self.typed = [points[0].clone(), points[1].clone(), points[3].clone()];
                self.payouts[0].push(points[2].clone());
                4
            }
            Action::Deposit | Action::Donate { .. } => {
                self.wallet = [points[3].clone(), points[4].clone()];
                if command.action == Action::Deposit {
                    self.lp = Some(points[5].clone());
                }
                0
            }
            Action::Withdraw => {
                self.payouts[0].push(points[3].clone());
                self.payouts[1].push(points[4].clone());
                self.lp = None;
                0
            }
        }
    }
}

fn amount_at(data: &[u8], offset: usize) -> Option<u128> {
    Some(u128::from_le_bytes(data.get(offset..offset + 16)?.try_into().ok()?))
}

fn check_step(basis: &Basis, run: &Run, posting: &Posting, probe: bool) -> Result<Value, &'static str> {
    let (output, state) = run.ledger.live.get(&run.pool[0]).ok_or("pool-predecessor")?;
    let reserves = [principal(&run.ledger, &run.pool[1]), value(&run.ledger, &run.pool[2])];
    let native_reserve = &run.ledger.live[&run.pool[1]];
    let token_reserve = &run.ledger.live[&run.pool[2]];
    let mut totals = reserves;
    if output.lock() != basis.pool.cells.controller
        || output.type_().to_opt().as_ref() != Some(&basis.pool.cells.identity)
        || native_reserve.0.lock() != basis.pool.cells.native_reserve
        || native_reserve.0.type_().is_some()
        || amount_at(&native_reserve.1, 0) != Some(reserves[0])
        || token_reserve.0.lock() != basis.pool.cells.token_reserve
        || token_reserve.0.type_().to_opt().as_ref() != Some(&basis.pool.cells.token)
        || amount_at(state, 208) != Some(reserves[0])
        || amount_at(state, 224) != Some(reserves[1])
        || reserves != [number(&posting.step, "a"), number(&posting.step, "b")]
        || amount_at(state, 240) != Some(number(&posting.step, "supply"))
        || state.get(256..264) != Some(&run.revision.to_le_bytes())
    {
        return Err("pool-account");
    }
    let shares = run.ledger.live.values().filter(|cell| cell.0.type_().to_opt().as_ref() == Some(&basis.pool.cells.lp));
    let share_supply =
        shares.map(|cell| amount_at(&cell.1, 0).ok_or("lp-supply")).try_fold(0u128, |sum, entry| entry.map(|amount| sum + amount))?;
    if share_supply != number(&posting.step, "supply") {
        return Err("lp-supply");
    }
    let mut balances = Vec::new();
    for (index, owner) in run.owners.iter().enumerate() {
        let key = OWNERS[index];
        let wallet = owner.actual_wallet(&run.ledger, key, &basis.pool.cells.token).ok_or("wallet-identity")?;
        let native = &run.ledger.live[&owner.native[0]];
        let typed = &run.ledger.live[&owner.typed[0]];
        let native_ticket = &run.ledger.live[&owner.native[1]];
        let typed_ticket = &run.ledger.live[&owner.typed[2]];
        let mut measured = [principal(&run.ledger, &owner.native[0]), value(&run.ledger, &owner.typed[1])];
        if probe && index == 0 {
            measured[0] += 1;
        }
        let lp = if let Some(point) = &owner.lp {
            let claim = &run.ledger.live[point];
            if claim.0.type_().to_opt().as_ref() != Some(&basis.pool.cells.lp) || claim.0.lock() != owner_lock(key) {
                return Err("lp-owner");
            }
            value(&run.ledger, point)
        } else {
            0
        };
        if wallet != owner.expected_wallet || lp != owner.expected_lp {
            return Err("owner-account");
        }
        if measured != owner.expected_backing
            || amount_at(&native.1, 64) != Some(measured[0])
            || amount_at(&typed.1, 64) != Some(measured[1])
            || amount_at(&native_ticket.1, 0) != Some(measured[0])
            || amount_at(&typed_ticket.1, 0) != Some(measured[1])
            || native_ticket.0.lock() != owner_lock(key)
            || typed_ticket.0.lock() != owner_lock(key)
            || native_ticket.0.type_().to_opt().as_ref() != Some(&basis.native[index].cells.claim_type)
            || typed_ticket.0.type_().to_opt().as_ref() != Some(&basis.typed[index].cells.claim_type)
        {
            return Err("claim-backing");
        }
        for side in 0..2 {
            totals[side] += wallet[side] + measured[side];
        }
        balances.push(json!({"owner":key,"wallet":wallet,"claim_backing":measured,"shares":lp}));
    }
    let opening = [0, 1].map(|side| {
        plan::OPENING[side]
            + basis.initial.iter().map(|owner| owner.expected_wallet[side] + owner.expected_backing[side]).sum::<u128>()
    });
    if totals != opening {
        return Err("asset-conservation");
    }
    Ok(json!({"reserves":reserves,"owners":balances,"revision":run.revision,"asset_totals":totals}))
}

struct Failure {
    signature: Difference,
    detail: String,
    candidate: Option<Value>,
}

fn execute(basis: &Basis, plan: &Plan, probe: Option<u32>) -> (Run, Option<Failure>) {
    let mut run = Run {
        ledger: basis.ledger.clone(),
        owners: basis.initial.clone(),
        pool: basis.pool.points.clone(),
        revision: 0,
        postings: Vec::new(),
        closing: Vec::new(),
    };
    let planned = match plan::quote_plan(plan) {
        Ok(planned) => planned,
        Err(signature) => return (run, Some(Failure { signature, detail: signature.1.to_owned(), candidate: None })),
    };
    for (command, posting) in plan.commands.iter().zip(&planned) {
        let name = format!("native-campaign-command-{}", command.id);
        let tx = basis.candidate(&mut run, command, posting);
        let points = match run.ledger.try_commit(&tx, &name, CYCLES) {
            Ok(points) => points,
            Err(error) => {
                let candidate = run.ledger.record(&tx, &name);
                return (
                    run,
                    Some(Failure { signature: (command.id, "ckb-vm"), detail: error.to_string(), candidate: Some(candidate) }),
                );
            }
        };
        let start = run.owners[command.owner].advance(command, posting, &points);
        run.pool = points[start..start + 3].to_vec();
        run.revision += 1;
        let observed = match check_step(basis, &run, posting, probe == Some(command.id)) {
            Ok(observed) => observed,
            Err(property) => {
                let candidate = run.ledger.records.last().cloned();
                return (
                    run,
                    Some(Failure {
                        signature: (command.id, property),
                        detail: "signed outputs differ from planned accounting".into(),
                        candidate,
                    }),
                );
            }
        };
        run.postings.push(json!({"command":command,"observed":observed}));
    }
    for owner in 0..OWNERS.len() {
        match basis.redeem(&mut run, owner) {
            Ok(closing) => run.closing.push(closing),
            Err(failure) => return (run, Some(failure)),
        }
    }
    (run, None)
}

fn write_archive(path: &Path, basis: &Basis, plan: &Plan, run: &Run, failure: Option<&Failure>, probe: Option<u32>) {
    run.ledger.archive(path, &basis.installed());
    let outcome = failure.map(|failure| json!({"signature":failure.signature,"detail":failure.detail,"candidate":failure.candidate}));
    let record = json!({"schema":"cellscript-finance-native-campaign-v1","cycle_ceiling":CYCLES,"plan":plan,
        "postings":run.postings,"closing":run.closing,"failure":outcome,"observer_probe":probe});
    fs::write(path.join("campaign.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

fn shrink(mut plan: Plan, mut reproduces: impl FnMut(&Plan) -> bool) -> (Plan, usize) {
    let mut attempts = 0;
    let mut parts = 2usize;
    while !plan.commands.is_empty() {
        let chunk = plan.commands.len().div_ceil(parts);
        let mut reduced = false;
        for start in (0..plan.commands.len()).step_by(chunk) {
            let end = (start + chunk).min(plan.commands.len());
            let mut candidate = plan.clone();
            candidate.commands.drain(start..end);
            if candidate.valid_commands() {
                attempts += 1;
                if reproduces(&candidate) {
                    plan = candidate;
                    parts = parts.saturating_sub(1).max(2);
                    reduced = true;
                    break;
                }
            }
        }
        if !reduced {
            if chunk == 1 {
                break;
            }
            parts = (parts * 2).min(plan.commands.len());
        }
    }
    (plan, attempts)
}

fn retain_failure(root: &Path, basis: &Basis, plan: &Plan, run: &Run, failure: &Failure, probe: Option<u32>) -> Plan {
    write_archive(&root.join("original"), basis, plan, run, Some(failure), probe);
    let reproduces = |other: &Failure| other.signature == failure.signature && other.detail == failure.detail;
    let (small, attempts) =
        shrink(plan.clone(), |candidate| execute(basis, candidate, probe).1.is_some_and(|error| reproduces(&error)));
    let (run, reproduced) = execute(basis, &small, probe);
    let reduced = reproduced.filter(reproduces).expect("reduced plan must reproduce the same failure");
    write_archive(&root.join("reduced"), basis, &small, &run, Some(&reduced), probe);
    fs::write(root.join("reduced-plan.json"), serde_json::to_vec_pretty(&small).unwrap()).unwrap();
    fs::write(
        root.join("shrink.json"),
        serde_json::to_vec_pretty(&json!({"attempts":attempts,"original":plan.commands.len(),
        "reduced":small.commands.len(),"signature":failure.signature}))
        .unwrap(),
    )
    .unwrap();
    small
}

#[test]
fn generated_native_claim_campaign_replays_and_shrinks_signed_histories() -> anyhow::Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-native-campaigns");
    let basis = Basis::new();
    let replay = std::env::var_os("CELLSCRIPT_FINANCE_NATIVE_PLAN");
    let plans = if let Some(path) = &replay {
        vec![serde_json::from_slice::<Plan>(&fs::read(path)?)?]
    } else {
        [0x434b42, 0x2027].map(Plan::generate).to_vec()
    };
    for plan in &plans {
        anyhow::ensure!(plan.valid_commands(), "campaign plan is outside the bounded command domain");
        let directory = if replay.is_some() {
            root.join("replays").join(hex::encode(cellscript::ckb_blake2b256(&serde_json::to_vec(plan)?)))
        } else {
            root.join(format!("{:016x}", plan.seed))
        };
        let (run, failed) = execute(&basis, plan, None);
        if let Some(failure) = failed {
            let identity =
                cellscript::ckb_blake2b256(&serde_json::to_vec(&(plan, failure.signature, &failure.detail, &failure.candidate))?);
            retain_failure(&directory.join("failures").join(hex::encode(identity)), &basis, plan, &run, &failure, None);
            anyhow::bail!("campaign {} command {} {}: {}", plan.seed, failure.signature.0, failure.signature.1, failure.detail);
        }
        write_archive(&directory, &basis, plan, &run, None, None);
    }
    if replay.is_none() {
        let plan = &plans[0];
        let withdraw = plan.commands.iter().find(|entry| entry.action == Action::Withdraw).unwrap();
        let probe = Some(withdraw.id);
        let (run, failed) = execute(&basis, plan, probe);
        let failure = failed.expect("the synthetic observer discrepancy must be detected after signing and execution");
        assert_eq!(failure.signature, (withdraw.id, "claim-backing"));
        let reduced = retain_failure(&root.join("observer-probe"), &basis, plan, &run, &failure, probe);
        assert_eq!(reduced.commands.iter().map(|command| command.action).collect::<Vec<_>>(), [Action::Deposit, Action::Withdraw]);
    }
    Ok(())
}
