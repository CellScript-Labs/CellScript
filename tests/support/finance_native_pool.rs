use super::*;
use ckb_testtool::ckb_types::core::Capacity;

#[path = "../../examples/finance_client/native_pool.rs"]
mod native_pool;
#[path = "finance_native_pool_retirement.rs"]
mod retirement;
#[path = "finance_native_pool_storage.rs"]
mod storage;
pub(super) use native_pool::native_output;
use native_pool::{NativePoolCells, NativePoolDeployment};

pub(super) const CKB: u128 = 100_000_000;
const PROVIDER: u8 = 0x61;
const TRADER: u8 = 0x62;

pub(super) fn occupied(cell: &Cell) -> u64 {
    cell.0.occupied_capacity(Capacity::bytes(cell.1.len()).unwrap()).unwrap().as_u64()
}

pub(super) fn native(owner: u8, amount: u128) -> Cell {
    (native_output(owner_lock(owner), 0, amount).unwrap(), Bytes::new())
}

pub(super) fn principal(ledger: &Ledger, point: &packed::OutPoint) -> u128 {
    let cell = &ledger.live[point];
    u128::from(u64::from(cell.0.capacity()) - occupied(cell))
}

fn state_at(step: &Value) -> quote::PoolState {
    quote::PoolState { reserve_a: number(step, "a"), reserve_b: number(step, "b"), total_lp: number(step, "supply"), fee_bps: 30 }
}

pub(super) struct NativePool {
    pub(super) cells: NativePoolCells,
    pub(super) points: Vec<packed::OutPoint>,
    pub(super) revision: u64,
}

impl NativePool {
    fn state_data(&self, programs: &Programs, step: &Value, revision: u64) -> Vec<u8> {
        programs.pool.data("PoolState", &self.cells.state_fields(state_at(step), revision))
    }

    fn reserve_a(&self, programs: &Programs, amount: u128) -> Cell {
        let data = programs.reserve.data("ReserveData", &self.cells.reserve_fields(amount, true));
        (self.cells.native_reserve_output(amount).unwrap(), Bytes::from(data))
    }

    pub(super) fn outputs(&self, programs: &Programs, step: &Value, revision: u64) -> Vec<Cell> {
        let data = self.state_data(programs, step, revision);
        let b_data = programs.reserve.data("ReserveData", &self.cells.reserve_fields(number(step, "b"), false));
        vec![
            cell(self.cells.controller.clone(), Some(self.cells.identity.clone()), data),
            self.reserve_a(programs, number(step, "a")),
            cell(self.cells.token_reserve.clone(), Some(self.cells.token.clone()), b_data),
        ]
    }

    fn shares(&self, programs: &Programs, lock: packed::Script, amount: u128) -> Cell {
        cell(lock, Some(self.cells.lp.clone()), programs.lp.data("ShareData", &self.cells.share_fields(amount)))
    }

    pub(super) fn observe(&mut self, ledger: &Ledger, points: &[packed::OutPoint], step: &Value, revision: u64) {
        self.points = points[..3].to_vec();
        self.revision = revision;
        let (state, bytes) = &ledger.live[&points[0]];
        assert_eq!(state.lock(), self.cells.controller);
        assert_eq!(decode_quoted_state(bytes, 30), state_at(step));
        assert_eq!(u64::from_le_bytes(bytes[256..264].try_into().unwrap()), revision);
        let reserve = &ledger.live[&points[1]];
        assert!(reserve.0.type_().is_none());
        assert_eq!(reserve.0.lock(), self.cells.native_reserve);
        assert_eq!(occupied(reserve), 185 * CKB as u64);
        assert_eq!(principal(ledger, &points[1]), number(step, "a"));
        assert_eq!(value(ledger, &points[1]), number(step, "a"));
        assert_eq!(value(ledger, &points[2]), number(step, "b"));
    }
}

pub(super) fn seed_wallet(owner: u8, ledger: &mut Ledger) -> packed::OutPoint {
    let funding = ledger.seed_funding(owner, 701);
    let tx = ledger.build(&[funding], vec![native(owner, 2_000 * CKB), cell(owner_lock(owner), None, vec![])], 1, vec![]);
    ledger.commit(&tx, "allocate-signed-native-wallet-capacity")[0].clone()
}

pub(super) fn seed_wallets(ledger: &mut Ledger) -> [packed::OutPoint; 2] {
    [PROVIDER, TRADER].map(|owner| seed_wallet(owner, ledger))
}

pub(super) fn initialise_native(
    programs: &Programs,
    ledger: &mut Ledger,
    token_type: packed::Script,
    native_point: packed::OutPoint,
    token_point: packed::OutPoint,
    step: &Value,
) -> NativePool {
    let wallet = Wallet { key: PROVIDER, a: native_point, b: token_point, lp: None };
    let (mut pool, tx) = initialise_native_candidate(programs, ledger, token_type, &wallet, step, None);
    let mut short = tx.outputs().into_iter().collect::<Vec<_>>();
    short[1] = short[1].clone().as_builder().capacity(u64::from(short[1].capacity()) - 1).build();
    short[7] = short[7].clone().as_builder().capacity(u64::from(short[7].capacity()) + 1).build();
    let invalid = tx.as_advanced_builder().set_outputs(short).build();
    ledger.reject(&invalid, &["Inputs[1].Lock"], "native-pool-genesis-requires-backed-principal");
    let points = checked_commit(programs, ledger, &tx, "open-native-constant-product-pool");
    pool.observe(ledger, &points, step, 0);
    pool
}

pub(super) fn initialise_native_candidate(
    programs: &Programs,
    ledger: &mut Ledger,
    token_type: packed::Script,
    wallet: &Wallet,
    step: &Value,
    fee_fields: Option<[u64; 2]>,
) -> (NativePool, TransactionView) {
    let owner = wallet.key;
    let funding = ledger.seed_funding(owner, 702);
    let first = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let deployment = NativePoolDeployment {
        network: [0x11; 32],
        pool: programs.pool.script(&[]).code_hash(),
        asset: programs.asset.script(&[]).code_hash(),
        reserve: programs.reserve.script(&[]).code_hash(),
        lp: programs.lp.script(&[]).code_hash(),
        minimum: programs.minimum.script(&[]).code_hash(),
    };
    let cells = deployment.open(&first, token_type, 30, 1).unwrap();
    let pool = NativePool { cells, points: Vec::new(), revision: 0 };
    let bootstrap_funding = ledger.seed_funding(owner, 703);
    let bootstrap = ledger.build(
        &[bootstrap_funding],
        vec![cell(pool.cells.controller.clone(), None, pool.state_data(programs, step, 0)), cell(owner_lock(owner), None, vec![])],
        1,
        vec![],
    );
    let boot = ledger.commit(&bootstrap, "open-native-pool-bootstrap");
    let [a, b, minted] = ["a", "b", "minted"].map(|field| number(step, field));
    let mut outputs = pool.outputs(programs, step, 0);
    outputs.extend([
        native(owner, principal(ledger, &wallet.a) - a),
        token(&programs.asset, &pool.cells.token, owner, value(ledger, &wallet.b) - b),
        pool.shares(programs, owner_lock(owner), minted),
        pool.shares(programs, pool.cells.minimum.clone(), 1_000),
        cell(owner_lock(owner), None, vec![]),
    ]);
    let inputs = [funding, boot[0].clone(), wallet.a.clone(), wallet.b.clone()];
    let mut args = witness_args(0, 1, a, b, minted, 0, 0, owner).to_vec();
    args.extend(fee_fields.into_iter().flatten().map(Arg::U64));
    let entries = vec![Bytes::new().pack(), programs.pool.witness(&args)];
    let tx = ledger.build(&inputs, outputs, 7, entries);
    (pool, tx)
}

fn trade(programs: &Programs, ledger: &mut Ledger, pool: &mut NativePool, wallet: &mut Wallet, step: &Value) {
    let input = number(step, "input");
    let received = number(step, "received");
    let (mode, a_max, b_max, min_a, min_b, forward) = match step["operation"].as_str().unwrap() {
        "swap_a" => (1, input, 0, 0, received, true),
        "swap_b" => (2, 0, input, received, 0, false),
        "swap_a_out" => (10, input, received, 0, 0, true),
        "swap_b_out" => (11, received, input, 0, 0, false),
        _ => unreachable!(),
    };
    let funding = ledger.seed_funding(wallet.key, 710 + pool.revision as u32);
    let inputs = [&pool.points[..], &[funding, wallet.a.clone(), wallet.b.clone()]].concat();
    let mut outputs = pool.outputs(programs, step, pool.revision + 1);
    let a = principal(ledger, &wallet.a);
    let b = value(ledger, &wallet.b);
    let (a, b) = if forward { (a - input, b + received) } else { (a + received, b - input) };
    outputs.extend([
        native(wallet.key, a),
        token(&programs.asset, &pool.cells.token, wallet.key, b),
        cell(owner_lock(wallet.key), None, vec![]),
    ]);
    let entries = vec![witness(&programs.pool, mode, 0, a_max, b_max, 0, min_a, min_b, wallet.key)];
    if mode == 2 {
        let mut short = outputs.clone();
        short[3] = native(wallet.key, a - 1);
        let tx = ledger.build(&inputs, short, 5, entries.clone());
        ledger.reject(&tx, &["Inputs[0].Lock"], "native-pool-cannot-charge-a-trader-one-shannon-from-payout");

        let funding = ledger.seed_funding(wallet.key, 750);
        let unsolicited = ledger.live[&pool.points[1]].clone();
        let tx = ledger.build(&[funding], vec![unsolicited, cell(owner_lock(wallet.key), None, vec![])], 1, vec![]);
        let created = ledger.commit(&tx, "fund-an-unrelated-native-cell-under-the-same-reserve-lock");
        let mut wrong = inputs.clone();
        wrong[1] = created[0].clone();
        let tx = ledger.build(&wrong, outputs.clone(), 5, entries.clone());
        ledger.reject(&tx, &["Inputs[0].Lock"], "native-reserve-must-be-the-actual-predecessor-sibling");
    }
    if mode == 11 {
        let limit = witness(&programs.pool, mode, 0, a_max, b_max - 1, 0, min_a, min_b, wallet.key);
        let tx = ledger.build(&inputs, outputs.clone(), 5, vec![limit]);
        ledger.reject(&tx, &["Inputs[0].Lock"], "native-exact-output-enforces-the-signed-maximum");
    }
    let tx = ledger.build(&inputs, outputs, 5, entries);
    let points = ledger.commit(&tx, step["operation"].as_str().unwrap());
    pool.observe(ledger, &points, step, pool.revision + 1);
    wallet.a = points[3].clone();
    wallet.b = points[4].clone();
    assert_eq!(principal(ledger, &wallet.a), a);
}

fn change_liquidity(programs: &Programs, ledger: &mut Ledger, pool: &mut NativePool, wallet: &mut Wallet, step: &Value) {
    let funding = ledger.seed_funding(wallet.key, 720 + pool.revision as u32);
    let (tx, change) = liquidity_candidate(programs, ledger, pool, wallet, &funding, step, None);
    if change == 5 {
        let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
        outputs[5] = outputs[5].clone().as_builder().lock(owner_lock(PROVIDER)).build();
        ledger.reject(
            &tx.as_advanced_builder().set_outputs(outputs).build(),
            &["Inputs[0].Lock"],
            "native-pool-refunds-the-closed-lp-cell-to-its-holder",
        );
    }
    let points = ledger.commit(&tx, step["operation"].as_str().unwrap());
    observe_liquidity(ledger, pool, wallet, step, &points, change);
}

pub(super) fn liquidity_candidate(
    programs: &Programs,
    ledger: &Ledger,
    pool: &NativePool,
    wallet: &Wallet,
    funding: &packed::OutPoint,
    step: &Value,
    fee_fields: Option<[u64; 2]>,
) -> (TransactionView, usize) {
    let mut inputs = pool.points.clone();
    inputs.push(funding.clone());
    let mut outputs = pool.outputs(programs, step, pool.revision + 1);
    let (entry, change) = if step["operation"] == "deposit" {
        let minted = number(step, "minted");
        inputs.extend([wallet.a.clone(), wallet.b.clone()]);
        outputs.extend([
            native(wallet.key, principal(ledger, &wallet.a) - number(step, "usedA")),
            token(&programs.asset, &pool.cells.token, wallet.key, value(ledger, &wallet.b) - number(step, "usedB")),
            pool.shares(programs, owner_lock(wallet.key), minted),
        ]);
        (witness_args(3, 0, 8 * CKB, 20_000, minted, 0, 0, wallet.key), 6)
    } else {
        let shares = wallet.lp.as_ref().unwrap();
        let burned = number(step, "burned");
        let remaining = value(ledger, shares) - burned;
        let [a, b] = ["paidA", "paidB"].map(|field| number(step, field));
        inputs.push(shares.clone());
        outputs.extend([native(wallet.key, a), token(&programs.asset, &pool.cells.token, wallet.key, b)]);
        if remaining != 0 {
            outputs.push(pool.shares(programs, owner_lock(wallet.key), remaining));
        }
        (witness_args(4, 0, 0, 0, burned, a, b, wallet.key), outputs.len())
    };
    outputs.push(cell(owner_lock(wallet.key), None, vec![]));
    let mut args = entry.to_vec();
    args.extend(fee_fields.into_iter().flatten().map(Arg::U64));
    let tx = ledger.build(&inputs, outputs, change, vec![programs.pool.witness(&args)]);
    (tx, change)
}

pub(super) fn observe_liquidity(
    ledger: &Ledger,
    pool: &mut NativePool,
    wallet: &mut Wallet,
    step: &Value,
    points: &[packed::OutPoint],
    change: usize,
) {
    pool.observe(ledger, points, step, pool.revision + 1);
    wallet.a = points[3].clone();
    wallet.b = points[4].clone();
    wallet.lp = (change == 6).then(|| points[5].clone());
    if step["operation"] == "withdraw" {
        assert_eq!(principal(ledger, &wallet.a), number(step, "paidA"));
        assert_eq!(value(ledger, &wallet.b), number(step, "paidB"));
    }
}

#[test]
fn native_constant_product_pool_uses_principal_for_swaps_and_liquidity() {
    let mut programs = Programs::compile();
    programs.evidence_namespace = "native-pool";
    let mut ledger = Ledger::new(&programs.all(), &[PROVIDER, TRADER, 0x71]);
    let (token_type, token_points) = issue(&mut ledger, &programs.asset, 0x71);
    let [provider, a] = seed_wallets(&mut ledger);
    let mut trader = Wallet { key: TRADER, a, b: token_points[1].clone(), lp: None };
    let initial = [500 * CKB, 500_000];
    let operations = [
        json!({"kind":"swap_a","amount":(20 * CKB).to_string()}),
        json!({"kind":"swap_b","amount":"8000"}),
        json!({"kind":"swap_a_out","amount":"5000"}),
        json!({"kind":"swap_b_out","amount":(10 * CKB).to_string()}),
        json!({"kind":"deposit","a":(8 * CKB).to_string(),"b":"20000"}),
        json!({"kind":"withdraw","shares":"1000000"}),
    ];
    let trace = model_with_reserves(initial, &operations);
    let mut pool = initialise_native(&programs, &mut ledger, token_type, provider, token_points[0].clone(), &trace[0]);
    for index in 1..=4 {
        trade(&programs, &mut ledger, &mut pool, &mut trader, &trace[index]);
    }
    for index in 5..=6 {
        change_liquidity(&programs, &mut ledger, &mut pool, &mut trader, &trace[index]);
    }
    let remaining = value(&ledger, trader.lp.as_ref().unwrap());
    let trace =
        model_with_reserves(initial, &[operations.as_slice(), &[json!({"kind":"withdraw","shares":remaining.to_string()})]].concat());
    change_liquidity(&programs, &mut ledger, &mut pool, &mut trader, &trace[7]);
    assert!(trader.lp.is_none());
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/native-pool");
    ledger.archive(&archive, &programs.all());
}
