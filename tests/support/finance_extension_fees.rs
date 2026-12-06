//! Complete signed CKB/token swaps with independently backed extension deltas.

use super::*;
use crate::finance_native_pool::{initialise_native_candidate, principal, seed_wallet, CKB};

const AUTHORITY: u8 = 0x62;
const MAXIMUM: u64 = 500_000;

#[derive(Clone)]
struct ExtensionBalance {
    amounts: [u128; 2],
    transcript: [u8; 32],
}

impl ExtensionBalance {
    fn encode(&self, program: &Program, custody: &Custody) -> Vec<u8> {
        program.data(
            "ExtensionState",
            &[
                ("pool", custody.pool_id.as_slice().to_vec()),
                ("authority", owner_lock(AUTHORITY).calc_script_hash().as_slice().to_vec()),
                ("asset_a", vec![0; 32]),
                ("asset_b", custody.assets[1].as_ref().unwrap().calc_script_hash().as_slice().to_vec()),
                ("maximum_charge", MAXIMUM.to_le_bytes().to_vec()),
                ("maximum_rebate", MAXIMUM.to_le_bytes().to_vec()),
                ("balance_a", self.amounts[0].to_le_bytes().to_vec()),
                ("balance_b", self.amounts[1].to_le_bytes().to_vec()),
                ("transcript", self.transcript.to_vec()),
            ],
        )
    }
}

struct ExtensionVaults<'a> {
    program: &'a Program,
    custody: &'a Custody,
    points: [packed::OutPoint; 3],
    balance: ExtensionBalance,
}

impl ExtensionVaults<'_> {
    fn outputs(&self, ledger: &Ledger, next: &ExtensionBalance) -> [Cell; 3] {
        [
            (ledger.live[&self.points[0]].0.clone(), Bytes::from(next.encode(self.program, self.custody))),
            vault_output(ledger, &self.points[1], next.amounts[0]),
            vault_output(ledger, &self.points[2], next.amounts[1]),
        ]
    }

    fn observe(&self, ledger: &Ledger) {
        assert_eq!(ledger.live[&self.points[0]].1.as_ref(), self.balance.encode(self.program, self.custody));
        assert_eq!(principal(ledger, &self.points[1]), self.balance.amounts[0]);
        assert_eq!(value(ledger, &self.points[1]), self.balance.amounts[0]);
        assert_eq!(value(ledger, &self.points[2]), self.balance.amounts[1]);
    }
}

fn manage(
    programs: &Programs,
    ledger: &Ledger,
    extension: &ExtensionVaults<'_>,
    owner: &Wallet,
    funding: &packed::OutPoint,
    next: &ExtensionBalance,
) -> TransactionView {
    let mut inputs = vec![funding.clone()];
    inputs.extend(extension.points.clone());
    inputs.extend([owner.a.clone(), owner.b.clone()]);
    let prior = extension.balance.amounts;
    let mut outputs = extension.outputs(ledger, next).to_vec();
    outputs.extend([
        extension.custody.payout(&programs.asset, 0, owner.key, principal(ledger, &owner.a) + prior[0] - next.amounts[0]),
        extension.custody.payout(&programs.asset, 1, owner.key, value(ledger, &owner.b) + prior[1] - next.amounts[1]),
        cell(owner_lock(owner.key), None, vec![]),
    ]);
    ledger.build(&inputs, outputs, 5, vec![])
}

#[derive(Clone, Copy)]
struct Adjustment {
    kind: u64,
    amount: u64,
    cap: u64,
}

impl Adjustment {
    fn bytes(&self) -> Vec<u8> {
        [b"CSEXT1\0\0".as_slice(), &self.kind.to_le_bytes(), &self.amount.to_le_bytes(), &self.cap.to_le_bytes()].concat()
    }
}

fn bind_adjustment(
    programs: &Programs,
    ledger: &Ledger,
    swap: &TransactionView,
    extension: &ExtensionVaults<'_>,
    approval_funding: &packed::OutPoint,
    quoted: Adjustment,
    adjustment: i128,
    forward: bool,
    next_amounts: [u128; 2],
) -> (TransactionView, ExtensionBalance) {
    let approval = quoted.bytes();
    let entry = packed::WitnessArgs::from_slice(&swap.witnesses().get(0).unwrap().raw_data()).unwrap();
    let pool_before = swap.inputs().get(0).unwrap().previous_output();
    let pool_after = swap.outputs_data().get(0).unwrap().raw_data();
    let state = &extension.points[0];
    let transcript = ckb_blake2b256(
        &[
            &[1],
            extension.custody.pool_id.as_slice(),
            pool_before.as_slice(),
            &ckb_blake2b256(&pool_after),
            state.as_slice(),
            &ckb_blake2b256(&ledger.live[state].1),
            &ckb_blake2b256(&entry.input_type().to_opt().unwrap().raw_data()),
            &ckb_blake2b256(&entry.output_type().to_opt().unwrap().raw_data()),
            &ckb_blake2b256(&approval),
        ]
        .concat(),
    );
    let next = ExtensionBalance { amounts: next_amounts, transcript };
    let mut inputs = swap.inputs().into_iter().map(|input| input.previous_output()).collect::<Vec<_>>();
    inputs.extend(extension.points.clone());
    inputs.push(approval_funding.clone());
    let mut outputs =
        swap.outputs().into_iter().zip(swap.outputs_data()).map(|(output, data)| (output, data.raw_data())).collect::<Vec<_>>();
    let index = usize::from(!forward);
    let original = &outputs[3 + index];
    let amount = if forward {
        u128::from(u64::from(original.0.capacity()) - u64::from(occupied(original.clone()).0.capacity()))
    } else {
        u128::from_le_bytes(original.1.as_ref().try_into().unwrap())
    };
    let adjusted = u128::try_from(i128::try_from(amount).unwrap() - adjustment).unwrap();
    outputs[3 + index] = extension.custody.payout(&programs.asset, index, TRADER, adjusted);
    outputs.extend(extension.outputs(ledger, &next));
    outputs.push(ledger.live[approval_funding].clone());
    let mut witnesses = swap.witnesses().into_iter().collect::<Vec<_>>();
    witnesses.resize(14, packed::WitnessArgs::default().as_bytes().pack());
    witnesses[10] = packed::WitnessArgs::new_builder().output_type(Some(Bytes::from(approval)).pack()).build().as_bytes().pack();
    (ledger.build(&inputs, outputs, 5, witnesses), next)
}

#[derive(Debug, PartialEq, Eq)]
struct Effects {
    reserves: [u128; 2],
    wallet: [u128; 2],
    protocol: [u128; 2],
    extension_withdrawal: [u128; 2],
    capacity: u64,
}

fn run_extension(child: bool) -> Effects {
    let mut programs = Programs::compile();
    programs.evidence_namespace = if child { "extension-fees-child" } else { "extension-fees-type" };
    let source = programs._directory.path().join("finance/extension-fees");
    let state = Program::compile(&source, "extension-state", true);
    let vault = Program::compile_entry(&source, "extension-vault", false, "hold_extension_vault");
    let terms = ExtensionTerms {
        state: (&state.module).into(),
        vault: (&vault.module).into(),
        authority: owner_lock(AUTHORITY).calc_script_hash().unpack(),
        maximum_charge: MAXIMUM,
        maximum_rebate: MAXIMUM,
    };
    let fees = VaultPrograms::compile_with_extension(&mut programs, child, Some(&terms));
    let executables = programs.all().into_iter().chain(fees.cells()).chain([&state, &vault]).collect::<Vec<_>>();
    let mut ledger = fees.ledger(&programs, &[TRADER, GOVERNOR, BENEFICIARY, AUTHORITY, 0x71]);
    for executable in [&state, &vault] {
        let point = ledger.context.deploy_cell(Bytes::copy_from_slice(executable.code()));
        ledger.deps.push(packed::CellDep::new_builder().out_point(point).build());
    }
    let (token, wallets) = issue(&mut ledger, &programs.asset, 0x71);
    let mut trader = Wallet { key: TRADER, a: seed_wallet(TRADER, &mut ledger), b: wallets[0].clone(), lp: None };
    let mut owner = Wallet { key: AUTHORITY, a: seed_wallet(AUTHORITY, &mut ledger), b: wallets[1].clone(), lp: None };
    let initial = [500 * CKB, 500_000];
    let reference = model_with_reserves(
        initial,
        &[
            json!({"kind":"swap_a","amount":(20 * CKB).to_string(),"fee":75,"protocol_share":SHARE_BPS}),
            json!({"kind":"swap_b","amount":"8000","fee":75,"protocol_share":SHARE_BPS}),
            json!({"kind":"swap_a_out","amount":"5000","fee":125,"protocol_share":SHARE_BPS}),
            json!({"kind":"swap_b_out","amount":(10 * CKB).to_string(),"fee":125,"protocol_share":SHARE_BPS}),
            json!({"kind":"swap_b","amount":"5","fee":75,"protocol_share":SHARE_BPS}),
        ],
    );
    let (mut pool, genesis) = initialise_native_candidate(&programs, &mut ledger, token.clone(), &trader, &reference[0], Some([0, 0]));
    let custody = Custody { pool_id: pool.cells.identity.calc_script_hash(), assets: [None, Some(token)] };
    let mut fee = genesis_policy();
    let mut protocol = Treasury { balance: [0; 2], transcript: [0; 32] };
    let initial_extension = ExtensionBalance { amounts: [0; 2], transcript: [0; 32] };
    let type_script = state.script(custody.pool_id.as_slice());
    let vault_lock = vault.script(type_script.calc_script_hash().as_slice());
    let extension_cells = [
        occupied(cell(fees.hold.script(&[]), Some(type_script), initial_extension.encode(&state, &custody))),
        custody.empty_vault(0, vault_lock.clone()),
        custody.empty_vault(1, vault_lock),
    ];
    let capacity = extension_cells.iter().map(|(output, _)| u64::from(output.capacity())).sum();
    let genesis = attach_genesis(&ledger, &genesis, &fees.fee_output(&custody, &fee));
    let genesis = append_genesis(&ledger, &genesis, &fees.genesis_outputs(&custody, &protocol));
    ledger.reject(&genesis, &["Inputs[1].Lock"], "extension-deployment-requires-the-authentic-treasury");
    let genesis = append_genesis(&ledger, &genesis, &extension_cells);
    let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &genesis, "extension-pool-genesis");
    pool.observe(&ledger, &out, &reference[0], 0);
    trader.a = out[3].clone();
    trader.b = out[4].clone();
    let mut fee_point = out[8].clone();
    let mut vaults = [out[9].clone(), out[10].clone(), out[11].clone()];
    let mut extension = ExtensionVaults {
        program: &state,
        custody: &custody,
        points: [out[12].clone(), out[13].clone(), out[14].clone()],
        balance: initial_extension,
    };
    let mut funding = ledger.seed_funding(GOVERNOR, 310);
    fee = Policy { epoch: 1, base: 75, exact_output: 125, ..fee };
    let update = update_transaction(&ledger, &fee_point, &funding, fee.encode(&fees.fee, &custody.pool_id));
    fee_point =
        checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &update, "extension-pool-rate-update")[0].clone();

    funding = ledger.seed_funding(AUTHORITY, 310);
    let seed = ExtensionBalance { amounts: [200_000, 10], ..extension.balance.clone() };
    let tx = manage(&programs, &ledger, &extension, &owner, &funding, &seed);
    let out =
        checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, "independently-prefund-extension-vaults");
    extension.points = [out[0].clone(), out[1].clone(), out[2].clone()];
    extension.balance = seed;
    extension.observe(&ledger);
    owner.a = out[3].clone();
    owner.b = out[4].clone();

    let trades = [
        (1, 20 * CKB, 75, 1, 100_000, [300_000, 10]),
        (2, 8_000, 75, 2, 7, [300_000, 3]),
        (10, 5_000, 125, 2, 200_000, [100_000, 3]),
        (11, 10 * CKB, 125, 1, 9, [100_000, 12]),
        (2, 5, 75, 0, 0, [100_000, 12]),
    ];
    for (i, (mode, amount, bps, kind, magnitude, balances)) in trades.into_iter().enumerate() {
        let step = &reference[i + 1];
        let quote = Quote { mode, amount, epoch: fee.epoch, bps };
        let gross = number(step, "input");
        let received = number(step, "received");
        let prior_wallet = [principal(&ledger, &trader.a), value(&ledger, &trader.b)];
        let forward = quote.forward();
        let debit = if kind == 1 {
            i128::from(magnitude)
        } else if kind == 2 {
            -i128::from(magnitude)
        } else {
            0
        };
        let approval =
            Adjustment { kind, amount: magnitude, cap: u64::try_from(gross).unwrap() + if kind == 1 { magnitude } else { 0 } };
        let adjustment = match kind {
            0 => fee_quotes::ExtensionAdjustment::None,
            1 => fee_quotes::ExtensionAdjustment::Charge(u128::from(magnitude)),
            2 => fee_quotes::ExtensionAdjustment::Rebate(u128::from(magnitude)),
            _ => unreachable!(),
        };
        let sdk = fee_quotes::constant_product_extension_settlement(gross, u128::from(approval.cap), adjustment).unwrap();
        assert_eq!(sdk.witness.as_slice(), approval.bytes());
        assert_eq!(sdk.upfront_debit, u128::from(approval.cap));
        assert_eq!(sdk.rebate, debit.unsigned_abs() * u128::from(kind == 2));
        let base = native_custody::native_trade(&programs, &mut ledger, &pool, &trader, step, &quote);
        let (base, next_fee) = attach_fee(&ledger, &fees.fee, &base, &custody.pool_id, &fee_point, &fee, &quote);
        let mut next_protocol = protocol.clone();
        next_protocol.balance[usize::from(!forward)] += number(step, "protocol");
        next_protocol.transcript = transition_receipt(&ledger, &base, &custody, &vaults[0]);
        let base = add_treasury(&ledger, &base, &custody, &fees.state, &vaults, &next_protocol);
        let funding = ledger.seed_funding(AUTHORITY, 430 + i as u32);
        let (tx, next_extension) =
            bind_adjustment(&programs, &ledger, &base, &extension, &funding, approval, debit, forward, balances);
        if i == 0 {
            ledger.reject(&base, &["Inputs[0].Lock"], "opted-in-swap-requires-extension-settlement");
            let wrong_signer = ledger.seed_funding(GOVERNOR, 430);
            let wrong = bind_adjustment(&programs, &ledger, &base, &extension, &wrong_signer, approval, debit, forward, balances).0;
            ledger.reject(&wrong, &["Inputs[10].Type"], "governor-cannot-authorize-an-extension-charge");
            let low_cap = Adjustment { cap: approval.cap - 1, ..approval };
            let wrong = bind_adjustment(&programs, &ledger, &base, &extension, &funding, low_cap, debit, forward, balances).0;
            ledger.reject(&wrong, &["Inputs[0].Lock", "Inputs[10].Type"], "extension-charge-cannot-exceed-the-signed-cap");
            let too_high = MAXIMUM + 1;
            let high_charge = Adjustment { amount: too_high, cap: u64::try_from(gross).unwrap() + too_high, ..approval };
            let wrong = bind_adjustment(
                &programs,
                &ledger,
                &base,
                &extension,
                &funding,
                high_charge,
                i128::from(too_high),
                forward,
                [extension.balance.amounts[0] + u128::from(too_high), balances[1]],
            )
            .0;
            ledger.reject(&wrong, &["Inputs[10].Type"], "extension-charge-exceeds-the-deployment-limit");
        } else if i == 1 {
            let stale = ExtensionBalance { transcript: extension.balance.transcript, ..next_extension.clone() };
            let mut data = tx.outputs_data().into_iter().collect::<Vec<_>>();
            data[10] = Bytes::from(stale.encode(&state, &custody)).pack();
            let wrong = tx.as_advanced_builder().set_outputs_data(data).build();
            ledger.reject(&wrong, &["Inputs[10].Type"], "extension-receipt-cannot-be-replayed");
        } else if i == 2 {
            let excessive = u64::try_from(extension.balance.amounts[0]).unwrap() + 1;
            let overdraw = Adjustment { amount: excessive, ..approval };
            let wrong =
                bind_adjustment(&programs, &ledger, &base, &extension, &funding, overdraw, -i128::from(excessive), forward, balances)
                    .0;
            ledger.reject(&wrong, &["Inputs[10].Type"], "extension-rebate-must-have-prior-vault-backing");
        } else if i == 4 {
            let noncanonical = Adjustment { kind: 1, ..approval };
            let wrong = bind_adjustment(&programs, &ledger, &base, &extension, &funding, noncanonical, 0, forward, balances).0;
            ledger.reject(&wrong, &["Inputs[10].Type"], "zero-extension-adjustment-uses-the-none-tag");
        }
        let out =
            checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, "swap-with-independent-extension-delta");
        pool.observe(&ledger, &out, step, pool.revision + 1);
        trader.a = out[3].clone();
        trader.b = out[4].clone();
        let mut expected_wallet = prior_wallet;
        let sold = usize::from(!forward);
        expected_wallet[sold] = u128::try_from(i128::try_from(prior_wallet[sold] - gross).unwrap() - debit).unwrap();
        expected_wallet[1 - sold] += received;
        assert_eq!([principal(&ledger, &trader.a), value(&ledger, &trader.b)], expected_wallet);
        fee_point = out[6].clone();
        fee = next_fee;
        vaults = [out[7].clone(), out[8].clone(), out[9].clone()];
        protocol = next_protocol;
        assert_eq!(ledger.live[&vaults[0]].1.as_ref(), protocol.encode(&fees.state, &custody));
        assert_eq!([principal(&ledger, &vaults[1]), value(&ledger, &vaults[2])], protocol.balance);
        extension.points = [out[10].clone(), out[11].clone(), out[12].clone()];
        extension.balance = next_extension;
        extension.observe(&ledger);
        let record = ledger.records.last().unwrap();
        let route = if child { "child" } else { "state-type" };
        let split = fee_quotes::split_constant_product_fee(gross, bps, SHARE_BPS).unwrap();
        let lp_fee = split.whole_fee - split.protocol_credit;
        println!(
            "{route} mode={mode} gross={gross} received={received} bps={bps} lp_fee={lp_fee} protocol_cut={} \
             extension_charge={debit} extension_balance={balances:?} cycles={} bytes={} witness_bytes={}",
            split.protocol_credit, record["transaction_cycles"], record["transaction_bytes"], record["witness_bytes"],
        );
    }
    let withdrawn = extension.balance.amounts;
    let balance = ExtensionBalance { amounts: [0; 2], ..extension.balance.clone() };
    let prior_wallet = [principal(&ledger, &owner.a), value(&ledger, &owner.b)];
    let unrelated = ledger.seed_funding(BENEFICIARY, 500);
    let wrong = manage(&programs, &ledger, &extension, &owner, &unrelated, &balance);
    ledger.reject(&wrong, &["Inputs[1].Type"], "protocol-beneficiary-cannot-withdraw-extension-balances");
    let funding = ledger.seed_funding(AUTHORITY, 500);
    let tx = manage(&programs, &ledger, &extension, &owner, &funding, &balance);
    let out = checked_commit_with(programs.evidence_namespace, &executables, &mut ledger, &tx, "withdraw-only-extension-assets");
    assert_eq!(
        [principal(&ledger, &out[3]), value(&ledger, &out[4])],
        [prior_wallet[0] + withdrawn[0], prior_wallet[1] + withdrawn[1]]
    );
    extension.points = [out[0].clone(), out[1].clone(), out[2].clone()];
    extension.balance = balance;
    extension.observe(&ledger);
    assert_eq!(extension.points.iter().map(|point| u64::from(ledger.live[point].0.capacity())).sum::<u64>(), capacity);
    assert!(vaults.iter().chain(&pool.points).chain([&fee_point]).all(|point| ledger.live.contains_key(point)));

    Effects {
        reserves: [value(&ledger, &pool.points[1]), value(&ledger, &pool.points[2])],
        wallet: [principal(&ledger, &trader.a), value(&ledger, &trader.b)],
        protocol: protocol.balance,
        extension_withdrawal: withdrawn,
        capacity,
    }
}

#[test]
fn signed_extension_charges_and_rebates_preserve_lp_and_protocol_accounting() {
    let child = run_extension(true);
    assert_eq!(child, run_extension(false));
    println!("{child:?}");
}
