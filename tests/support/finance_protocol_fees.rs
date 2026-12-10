//! Separate protocol fee accrual and collection under both fee hook routes.

use super::*;
use crate::finance_native_pool::{native, native_output};

#[path = "finance_extension_fees.rs"]
mod extension_custody;
#[path = "finance_native_protocol_fees.rs"]
mod native_custody;

#[path = "../../examples/finance_client/swap_fees.rs"]
#[allow(dead_code)]
mod fee_quotes;

const BENEFICIARY: u8 = 0x74;
const SHARE_BPS: u64 = 2_500;

pub(super) struct Deployment<'a> {
    pub state: &'a Program,
    pub vault: &'a Program,
    pub beneficiary: u8,
    pub share_bps: u64,
}

pub(super) fn protocol_cut(gross: u128, fee: u64, share: u64) -> u128 {
    fee_quotes::split_constant_product_fee(gross, fee, share).unwrap().protocol_credit
}

#[derive(Clone)]
struct Treasury {
    balance: [u128; 2],
    transcript: [u8; 32],
}

struct Custody {
    pool_id: packed::Byte32,
    assets: [Option<packed::Script>; 2],
}

impl Custody {
    fn payout(&self, asset: &Program, index: usize, owner: u8, amount: u128) -> Cell {
        match &self.assets[index] {
            Some(script) => token(asset, script, owner, amount),
            None => native(owner, amount),
        }
    }

    fn empty_vault(&self, index: usize, lock: packed::Script) -> Cell {
        let data = Bytes::copy_from_slice(&0u128.to_le_bytes());
        match &self.assets[index] {
            Some(script) => vault_capacity(cell(lock, Some(script.clone()), data.to_vec())),
            None => (native_output(lock, data.len(), 0).unwrap(), data),
        }
    }
}

impl Treasury {
    fn encode(&self, program: &Program, custody: &Custody) -> Vec<u8> {
        let asset_hashes =
            custody.assets.each_ref().map(|asset| asset.as_ref().map(packed::Script::calc_script_hash).unwrap_or_default());
        program.data(
            "ProtocolState",
            &[
                ("pool", custody.pool_id.as_slice().to_vec()),
                ("beneficiary", owner_lock(BENEFICIARY).calc_script_hash().as_slice().to_vec()),
                ("asset_a", asset_hashes[0].as_slice().to_vec()),
                ("asset_b", asset_hashes[1].as_slice().to_vec()),
                ("share_bps", SHARE_BPS.to_le_bytes().to_vec()),
                ("accrued_a", self.balance[0].to_le_bytes().to_vec()),
                ("accrued_b", self.balance[1].to_le_bytes().to_vec()),
                ("transcript", self.transcript.to_vec()),
            ],
        )
    }
}

fn occupied(cell: Cell) -> Cell {
    let capacity = cell.0.occupied_capacity(Capacity::bytes(cell.1.len()).unwrap()).unwrap().as_u64();
    (cell.0.as_builder().capacity(capacity).build(), cell.1)
}

fn vault_capacity(cell: Cell) -> Cell {
    let cell = occupied(cell);
    (cell.0.clone().as_builder().capacity(u64::from(cell.0.capacity()) + 1).build(), cell.1)
}

fn append_genesis(ledger: &Ledger, tx: &TransactionView, cells: &[Cell]) -> TransactionView {
    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    let used = cells.iter().map(|(output, _)| u64::from(output.capacity())).sum::<u64>();
    let change = u64::from(outputs[7].capacity()) - used;
    outputs[7] = outputs[7].clone().as_builder().capacity(change).build();
    outputs.extend(cells.iter().map(|(output, _)| output.clone()));
    let data = tx.outputs_data().into_iter().chain(cells.iter().map(|(_, data)| data.pack())).collect();
    ledger.authorize(&tx.as_advanced_builder().set_outputs(outputs).set_outputs_data(data).build())
}

fn transition_receipt(ledger: &Ledger, tx: &TransactionView, custody: &Custody, point: &packed::OutPoint) -> [u8; 32] {
    let raw_witness = tx.witnesses().get(0).unwrap().raw_data();
    let witness = packed::WitnessArgs::from_slice(&raw_witness).unwrap();
    let gross = witness.output_type().to_opt().unwrap().raw_data();
    ckb_blake2b256(
        &[
            &[1],
            custody.pool_id.as_slice(),
            tx.inputs().get(0).unwrap().previous_output().as_slice(),
            &ckb_blake2b256(&tx.outputs_data().get(0).unwrap().raw_data()),
            point.as_slice(),
            &ckb_blake2b256(&ledger.live[point].1),
            &ckb_blake2b256(&tx.outputs_data().get(6).unwrap().raw_data()),
            &ckb_blake2b256(&gross),
        ]
        .concat(),
    )
}

fn vault_output(ledger: &Ledger, previous: &packed::OutPoint, amount: u128) -> Cell {
    let data = Bytes::copy_from_slice(&amount.to_le_bytes());
    let output = &ledger.live[previous].0;
    let next = if output.type_().is_none() { native_output(output.lock(), data.len(), amount).unwrap() } else { output.clone() };
    (next, data)
}

fn treasury_outputs(
    ledger: &Ledger,
    custody: &Custody,
    program: &Program,
    prior: &[packed::OutPoint; 3],
    next: &Treasury,
) -> [Cell; 3] {
    [
        (ledger.live[&prior[0]].0.clone(), Bytes::from(next.encode(program, custody))),
        vault_output(ledger, &prior[1], next.balance[0]),
        vault_output(ledger, &prior[2], next.balance[1]),
    ]
}

fn add_treasury(
    ledger: &Ledger,
    tx: &TransactionView,
    custody: &Custody,
    program: &Program,
    prior: &[packed::OutPoint; 3],
    next: &Treasury,
) -> TransactionView {
    let treasury = treasury_outputs(ledger, custody, program, prior, next);
    let inputs = tx
        .inputs()
        .into_iter()
        .chain(prior.iter().map(|point| packed::CellInput::new_builder().previous_output(point.clone()).build()))
        .collect();
    let old_capacity = prior.iter().map(|point| u64::from(ledger.live[point].0.capacity())).sum::<u64>();
    let new_capacity = treasury.iter().map(|(output, _)| u64::from(output.capacity())).sum::<u64>();
    let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
    let change = u64::from(outputs[5].capacity()) + old_capacity - new_capacity;
    outputs[5] = outputs[5].clone().as_builder().capacity(change).build();
    outputs.extend(treasury.iter().map(|cell| cell.0.clone()));
    let data = tx.outputs_data().into_iter().chain(treasury.iter().map(|cell| cell.1.pack())).collect();
    ledger.authorize(&tx.as_advanced_builder().set_inputs(inputs).set_outputs(outputs).set_outputs_data(data).build())
}

fn collect(
    programs: &Programs,
    ledger: &Ledger,
    custody: &Custody,
    program: &Program,
    prior: &[packed::OutPoint; 3],
    funding: &packed::OutPoint,
    next: &Treasury,
    payout: [u128; 2],
    recipient: u8,
) -> TransactionView {
    let inputs = [funding.clone(), prior[0].clone(), prior[1].clone(), prior[2].clone()];
    let mut outputs = treasury_outputs(ledger, custody, program, prior, next).to_vec();
    outputs.extend([
        custody.payout(&programs.asset, 0, recipient, payout[0]),
        custody.payout(&programs.asset, 1, recipient, payout[1]),
        cell(owner_lock(BENEFICIARY), None, vec![]),
    ]);
    ledger.build(&inputs, outputs, 5, vec![])
}

fn report(label: &str, ledger: &Ledger) {
    let record = ledger.records.last().unwrap();
    let cycles = record["transaction_cycles"].as_u64().unwrap();
    let bytes = record["transaction_bytes"].as_u64().unwrap();
    let witnesses = record["witness_bytes"].as_u64().unwrap();
    assert!(cycles < 10_000_000 && bytes < 6000 && witnesses < 512);
    println!("{label}, {cycles} cycles, {bytes} bytes, {witnesses} witness bytes");
}

#[derive(Debug, PartialEq, Eq)]
struct Effects {
    pool: [u128; 2],
    wallet: [u128; 2],
    collected: [u128; 2],
    claim_backing: u128,
    custody_capacity: u64,
    supply: u128,
}

struct VaultPrograms {
    callback: Option<Program>,
    fee: Program,
    hold: Program,
    state: Program,
    vault: Program,
}

impl VaultPrograms {
    fn compile(programs: &mut Programs, child: bool) -> Self {
        Self::compile_with_extension(programs, child, None)
    }

    fn compile_with_extension(programs: &mut Programs, child: bool, extension: Option<&ExtensionTerms<'_>>) -> Self {
        let root = programs._directory.path().join("finance");
        let fee = root.join("fee-hook");
        let entry = if child { "child_policy" } else { "receipt_policy" };
        let callback = child.then(|| Program::compile_entry(&fee, "protocol-fee-callback", true, "fee_callback"));
        let fee = Program::compile_entry(&fee, "protocol-fee-policy", true, entry);
        let hold = Program::compile_entry(&root.join("fee-hook"), "protocol-state-hold", false, "hold");
        let treasury = root.join("protocol-fees");
        let state = Program::compile(&treasury, "protocol-treasury", true);
        let vault = Program::compile_entry(&treasury, "protocol-vault", false, "hold_vault");
        let deployment = Deployment { state: &state, vault: &vault, beneficiary: BENEFICIARY, share_bps: SHARE_BPS };
        bind_pool(programs, callback.as_ref(), &fee, &hold, Some(&deployment), extension);
        Self { callback, fee, hold, state, vault }
    }

    fn cells(&self) -> [&Program; 4] {
        [&self.fee, &self.hold, &self.state, &self.vault]
    }

    fn ledger(&self, programs: &Programs, keys: &[u8]) -> Ledger {
        let mut ledger = Ledger::new(&programs.all(), keys);
        assert_eq!(ledger.deps.len(), 7);
        for program in self.callback.iter().chain(self.cells()) {
            let out_point = ledger.context.deploy_cell(Bytes::copy_from_slice(program.code()));
            ledger.deps.push(packed::CellDep::new_builder().out_point(out_point).build());
        }
        ledger
    }

    fn fee_output(&self, custody: &Custody, policy: &Policy) -> Cell {
        let fee_type = self.fee.script(custody.pool_id.as_slice());
        occupied(cell(self.hold.script(&[]), Some(fee_type), policy.encode(&self.fee, &custody.pool_id)))
    }

    fn genesis_outputs(&self, custody: &Custody, treasury: &Treasury) -> [Cell; 3] {
        let state_type = self.state.script(custody.pool_id.as_slice());
        let vault_lock = self.vault.script(state_type.calc_script_hash().as_slice());
        [
            occupied(cell(self.hold.script(&[]), Some(state_type), treasury.encode(&self.state, custody))),
            custody.empty_vault(0, vault_lock.clone()),
            custody.empty_vault(1, vault_lock),
        ]
    }
}

fn genesis_policy() -> Policy {
    Policy {
        governor: owner_lock(GOVERNOR).calc_script_hash(),
        epoch: 0,
        base: 30,
        exact_output: 30,
        last_pool_revision: 0,
        last_bps: 0,
        transcript: [0; 32],
    }
}

fn run(child: bool) -> Effects {
    let mut programs = Programs::compile();
    programs.evidence_namespace = if child { "protocol-fee-child" } else { "protocol-fee-type" };
    let state_entry = if child { "child_policy" } else { "receipt_policy" };
    let modules = VaultPrograms::compile(&mut programs, child);
    let fee_state = &modules.fee;
    let state = &modules.state;
    let executables = programs.all().into_iter().chain(modules.cells()).collect::<Vec<_>>();
    let mut ledger = modules.ledger(&programs, &[TRADER, GOVERNOR, BENEFICIARY, 0x71, 0x72]);
    let (a, wa) = issue(&mut ledger, &programs.asset, 0x71);
    let (b, wb) = issue(&mut ledger, &programs.asset, 0x72);
    let mut wallet = Wallet { key: TRADER, a: wa[0].clone(), b: wb[0].clone(), lp: None };
    let reference = model(&[
        json!({"kind":"swap_a","amount":"3000","fee":75,"protocol_share":SHARE_BPS}),
        json!({"kind":"swap_b","amount":"2500","fee":75,"protocol_share":SHARE_BPS}),
        json!({"kind":"swap_a_out","amount":"5085","fee":125,"protocol_share":SHARE_BPS}),
        json!({"kind":"swap_b_out","amount":"1234","fee":125,"protocol_share":SHARE_BPS}),
        json!({"kind":"swap_a","amount":"8","fee":75,"protocol_share":SHARE_BPS}),
    ]);
    let (pool, genesis) =
        initialise_candidate_with_quote(&programs, &mut ledger, [a, b], &wallet, &reference[0], [30, 1], 100, Some([0, 0]));
    let mut policy = genesis_policy();
    let mut treasury = Treasury { balance: [0; 2], transcript: [0; 32] };
    let custody = Custody { pool_id: pool.identity.calc_script_hash(), assets: pool.assets.clone().map(Some) };
    let genesis = attach_genesis(&ledger, &genesis, &modules.fee_output(&custody, &policy));
    ledger.reject(&genesis, &["Inputs[1].Lock"], "protocol-deployment-requires-the-authentic-treasury");
    let cells = modules.genesis_outputs(&custody, &treasury);
    let custody_capacity = cells.iter().map(|(output, _)| u64::from(output.capacity())).sum();
    let genesis = append_genesis(&ledger, &genesis, &cells);
    let mut fee_point = packed::OutPoint::new(genesis.hash(), 8);
    let mut points = [9, 10, 11].map(|index| packed::OutPoint::new(genesis.hash(), index));
    let (mut pool, _) =
        finish_initialisation(programs.evidence_namespace, &executables, &mut ledger, &mut wallet, pool, &genesis, 100);
    let updated = Policy { epoch: 1, base: 75, exact_output: 125, ..policy.clone() };
    let funding = ledger.seed_funding(GOVERNOR, 301);
    let update = update_transaction(&ledger, &fee_point, &funding, updated.encode(fee_state, &custody.pool_id));
    fee_point =
        checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &update, "update-rate-without-protocol-authority")
            [0]
        .clone();
    policy = updated;

    let funding = ledger.seed_funding(TRADER, 302);
    let equal = ledger.build(
        &[funding, wallet.a.clone()],
        vec![ledger.live[&wallet.a].clone(), ledger.live[&points[1]].clone(), cell(owner_lock(TRADER), None, vec![])],
        2,
        vec![],
    );
    let duplicate = ledger.commit(&equal, "create-unrecognized-equal-vault");
    wallet.a = duplicate[0].clone();

    let sequence = [(1, 3000, 75), (2, 2500, 75), (10, 5085, 125), (11, 1234, 125), (1, 8, 75)];
    for (i, (mode, amount, bps)) in sequence.into_iter().enumerate() {
        let quote = Quote { mode, amount, epoch: policy.epoch, bps };
        let funding = ledger.seed_funding(TRADER, 410 + i as u32);
        let (wallet_swap, fill) = swap_with_split(&programs, &ledger, &pool, &wallet, &funding, &quote, false, Some(SHARE_BPS));
        let expected = &reference[i + 1];
        assert_model_state(fill.next, expected);
        assert_eq!((fill.amount_in, fill.amount_out), (number(expected, "input"), number(expected, "received")));
        let cut = protocol_cut(fill.amount_in, bps, SHARE_BPS);
        assert_eq!(cut, number(expected, "protocol"));
        let (swap, next_fee) = attach_fee(&ledger, fee_state, &wallet_swap, &custody.pool_id, &fee_point, &policy, &quote);
        ledger.reject(&swap, &["Inputs[0].Lock"], "protocol-trade-requires-the-treasury");
        let mut next = treasury.clone();
        next.balance[usize::from(!quote.forward())] += cut;
        next.transcript = transition_receipt(&ledger, &swap, &custody, &points[0]);
        let transaction = add_treasury(&ledger, &swap, &custody, state, &points, &next);
        if i == 0 {
            let mut inputs = transaction.inputs().into_iter().collect::<Vec<_>>();
            inputs[8] = inputs[8].clone().as_builder().previous_output(duplicate[1].clone()).build();
            let forged = transaction.as_advanced_builder().set_inputs(inputs).build();
            ledger.reject(&forged, &["Inputs[7].Type"], "vault-must-be-the-authentic-treasury-sibling");
            let mut excessive = next.clone();
            excessive.balance[0] = fill.amount_in * u128::from(bps) / 10_000;
            // Move the excess out of the pool's actual reserve and rebuild
            // both receipts so the candidate preserves total asset supply.
            let reserve_a = fill.next.reserve_a - (excessive.balance[0] - next.balance[0]);
            let mut data = wallet_swap.outputs_data().into_iter().collect::<Vec<_>>();
            data[0] =
                Bytes::from(pool_data(&programs.pool, &pool, reserve_a, fill.next.reserve_b, fill.next.total_lp, pool.revision + 1))
                    .pack();
            data[1] = reserve(&programs.reserve, &pool, 0, reserve_a).1.pack();
            let moved = wallet_swap.as_advanced_builder().set_outputs_data(data).build();
            let (moved, _) = attach_fee(&ledger, fee_state, &moved, &custody.pool_id, &fee_point, &policy, &quote);
            excessive.transcript = transition_receipt(&ledger, &moved, &custody, &points[0]);
            let wrong = add_treasury(&ledger, &moved, &custody, state, &points, &excessive);
            ledger.reject(
                &wrong,
                &["Inputs[0].Lock", "Inputs[4].Type", "Inputs[7].Type", "Inputs[8].Type"],
                "cannot-route-the-lp-share-to-the-treasury",
            );

            let mut witnesses = swap.witnesses().into_iter().collect::<Vec<_>>();
            let witness = packed::WitnessArgs::from_slice(&witnesses[0].raw_data()).unwrap();
            let data = [b"CSCUTv1\0".as_slice(), &(u64::try_from(fill.amount_in).unwrap() + 1).to_le_bytes()].concat();
            witnesses[0] = witness.as_builder().output_type(Some(Bytes::from(data)).pack()).build().as_bytes().pack();
            let wrong_base = swap.as_advanced_builder().set_witnesses(witnesses).build();
            let mut wrong_state = next.clone();
            wrong_state.transcript = transition_receipt(&ledger, &wrong_base, &custody, &points[0]);
            let wrong = add_treasury(&ledger, &wrong_base, &custody, state, &points, &wrong_state);
            ledger.reject(&wrong, &["Inputs[0].Lock"], "declared-gross-must-match-the-swap-even-with-a-valid-receipt");
        }
        let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &transaction, "accrue-protocol-fee");
        println!(
            "{state_entry} mode {mode} at {bps} bps, gross {}, output {}, protocol {cut}, reserves [{}, {}]",
            fill.amount_in, fill.amount_out, fill.next.reserve_a, fill.next.reserve_b
        );
        report("protocol accrual", &ledger);
        assert!(!ledger.live.contains_key(&points[0]));
        points = [out[7].clone(), out[8].clone(), out[9].clone()];
        assert_eq!(ledger.live[&points[0]].1.as_ref(), next.encode(state, &custody));
        fee_point = out[6].clone();
        policy = next_fee;
        pool.points = out[..3].to_vec();
        wallet.a = out[3].clone();
        wallet.b = out[4].clone();
        pool.revision += 1;
        treasury = next;
    }

    let accrued = treasury.balance;
    assert!(accrued[0] > 3 && accrued[1] > 2);
    let original_pool = pool.points.clone();
    let mut receipts = Vec::new();
    for (i, payout) in [[3, 2], [accrued[0] - 3, accrued[1] - 2]].into_iter().enumerate() {
        let mut next = treasury.clone();
        for (balance, amount) in next.balance.iter_mut().zip(payout) {
            *balance -= amount;
        }
        let funding = ledger.seed_funding(BENEFICIARY, 500 + i as u32);
        if i == 0 {
            let wrong = ledger.seed_funding(GOVERNOR, 500);
            let wrong_signer = collect(&programs, &ledger, &custody, state, &points, &wrong, &next, payout, BENEFICIARY);
            ledger.reject(&wrong_signer, &["Inputs[1].Type"], "rate-governor-cannot-collect-beneficiary-fees");
            let wrong_recipient = collect(&programs, &ledger, &custody, state, &points, &funding, &next, payout, TRADER);
            ledger.reject(&wrong_recipient, &["Inputs[1].Type"], "protocol-collection-cannot-redirect-payout");
            let naked = ledger.build(
                &[points[1].clone(), points[2].clone(), funding.clone()],
                vec![
                    token(&programs.asset, &pool.assets[0], BENEFICIARY, accrued[0]),
                    token(&programs.asset, &pool.assets[1], BENEFICIARY, accrued[1]),
                    cell(owner_lock(BENEFICIARY), None, vec![]),
                ],
                2,
                vec![],
            );
            ledger.reject(&naked, &["Inputs[0].Lock"], "vault-collection-requires-authentic-protocol-state");
        }
        let tx = collect(&programs, &ledger, &custody, state, &points, &funding, &next, payout, BENEFICIARY);
        if i == 0 {
            let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
            let vault = u64::from(outputs[1].capacity()) - 1;
            let change = u64::from(outputs[5].capacity()) + 1;
            outputs[1] = outputs[1].clone().as_builder().capacity(vault).build();
            outputs[5] = outputs[5].clone().as_builder().capacity(change).build();
            let wrong = tx.as_advanced_builder().set_outputs(outputs).build();
            ledger.reject(&wrong, &["Inputs[1].Type"], "protocol-collection-cannot-sweep-vault-capacity");
        }
        let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, "collect-protocol-fees");
        report("protocol collection", &ledger);
        assert!(!ledger.live.contains_key(&points[0]));
        points = [out[0].clone(), out[1].clone(), out[2].clone()];
        receipts.push([out[3].clone(), out[4].clone()]);
        treasury = next;
    }
    let funding = ledger.seed_funding(BENEFICIARY, 502);
    let replay = collect(&programs, &ledger, &custody, state, &points, &funding, &treasury, [3, 2], BENEFICIARY);
    ledger.reject(&replay, &["Inputs[1].Type", "Inputs[2].Type", "Inputs[3].Type"], "cannot-collect-a-second-time-after-depletion");
    assert!(original_pool.iter().all(|point| ledger.live.contains_key(point)));
    assert!(ledger.live.contains_key(&fee_point));
    assert_eq!(treasury.balance, [0; 2]);
    let collected = std::array::from_fn(|i| receipts.iter().map(|pair| value(&ledger, &pair[i])).sum());
    assert_eq!(collected, accrued);
    let claim_backing =
        crate::finance_claim_swap::back_collected_asset(&programs, &mut ledger, &pool.assets[0], &receipts[0][0], BENEFICIARY);
    assert_eq!(claim_backing, 3);
    assert!(points.iter().chain(&original_pool).all(|point| ledger.live.contains_key(point)));
    let retained_capacity = points.iter().map(|point| u64::from(ledger.live[point].0.capacity())).sum::<u64>();
    assert_eq!(custody_capacity, retained_capacity);
    let final_pool = quoted_state(&ledger, &pool);
    assert_model_state(final_pool, &reference[sequence.len()]);
    Effects {
        pool: [final_pool.reserve_a, final_pool.reserve_b],
        wallet: [value(&ledger, &wallet.a), value(&ledger, &wallet.b)],
        collected,
        claim_backing,
        custody_capacity,
        supply: final_pool.total_lp,
    }
}

#[test]
fn protocol_vault_accrual_and_collection_match_in_both_hook_routes() {
    let child = run(true);
    let receipt = run(false);
    assert_eq!(child, receipt);
    println!("{child:?}");
}
