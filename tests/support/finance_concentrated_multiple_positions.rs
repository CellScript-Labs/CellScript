use super::*;
use concentrated_tick_index::Tick;
use std::collections::BTreeMap;

const ALICE: u8 = 0x65;
const BOB: u8 = 0x66;

#[path = "finance_concentrated_campaign.rs"]
mod campaign;
#[path = "finance_price_observation.rs"]
mod price_observation;
#[path = "finance_concentrated_range_settlement.rs"]
mod range_settlement;
#[path = "finance_concentrated_swap_batch.rs"]
mod swap_batch;
#[path = "finance_concentrated_swap_settlement.rs"]
mod swap_settlement;
#[path = "finance_concentrated_transfer_close.rs"]
mod transfer_close;

struct Position {
    opening: PositionOpening,
    wallet: usize,
    account: FeeAccount,
    script: packed::Script,
    point: packed::OutPoint,
}

struct PoolFixture<'a> {
    programs: &'a Programs,
    ledger: Ledger,
    wallets: [Wallet; 2],
    key: PoolKey,
    script: packed::Script,
    cells: [packed::OutPoint; 3],
    balances: PoolBalances,
    ticks: BTreeMap<u64, Tick>,
    payment_nonce: u32,
}

impl<'a> PoolFixture<'a> {
    fn create(programs: &'a Programs) -> Self {
        let mut ledger = Ledger::new(&programs.all(), &[0x41, 0x42, ALICE, BOB]);
        let mut assets = [issue(&mut ledger, &programs.asset, 0x41, ALICE), issue(&mut ledger, &programs.asset, 0x42, ALICE)];
        assets.sort_by_key(|(ty, _)| hash(ty));
        let [(a, a_point), (b, b_point)] = assets;
        let key =
            PoolKey { assets: [a, b], network: NETWORK, deployment: programs.deployment, fee: 30, fee_policy: None, spacing: 60 };
        let payment = ledger.seed_funding(ALICE, 1);
        let recipients = [ALICE, BOB];
        let mut outputs: Vec<_> = recipients
            .into_iter()
            .flat_map(|owner| key.assets.each_ref().map(|asset| wallet_asset(&programs.asset, asset, owner, 50_000)))
            .collect();
        outputs.push(cell(owner_lock(ALICE), None, vec![]));
        let transfer = ledger.build(&[a_point, b_point, payment], outputs, 4, vec![]);
        let points = ledger.commit(&transfer, "fund-both-owners-from-the-same-asset-issuances");
        let mut wallets = std::array::from_fn(|i| Wallet { owner: recipients[i], assets: positions_at(&points, i * 2) });
        let payment = ledger.seed_funding(ALICE, 2);
        let (created, script) = genesis(programs, &ledger, &key, &wallets[0], &payment, 0, None);
        check_budget(&ledger, &created, 0, "multi-position genesis");
        let points = ledger.commit(&created, "multi-position-genesis");
        wallets[0].assets = positions_at(&points, 3);
        Self {
            programs,
            ledger,
            wallets,
            key,
            script,
            cells: positions_at(&points, 0),
            balances: PoolBalances {
                price: price_at_tick(4096).unwrap(),
                tick: 4096,
                root: [0; 32],
                liquidity: 0,
                principal: [0; 2],
                position_fees: [0; 2],
                protocol_fees: [0; 2],
                growth: [0; 2],
                surplus: [0; 2],
                revision: 0,
            },
            ticks: BTreeMap::new(),
            payment_nonce: 2,
        }
    }

    fn index(&self) -> TickIndex {
        TickIndex::reconstruct(hash(&self.script), self.balances.root, self.ticks.iter().map(|(&i, &tick)| (i, tick))).unwrap()
    }

    fn fee_input(&mut self, owner: u8) -> packed::OutPoint {
        self.payment_nonce += 1;
        self.ledger.seed_funding(owner, self.payment_nonce)
    }

    fn mint(&mut self, wallet: usize, bounds: [u64; 2], liquidity: u64, label: &str) -> Position {
        let funding_wallet = self.wallets[wallet].clone();
        let owner = owner_lock(funding_wallet.owner);
        let pool = hash(&self.script);
        let range = TickRange::new(bounds[0], bounds[1], self.key.spacing).unwrap();
        let prior = self.balances;
        let update = self
            .index()
            .range_liquidity_update(RangeLiquidityChange {
                range,
                current: prior.tick,
                funding: FundingChange::Add,
                amount: liquidity,
                active_before: prior.liquidity,
                growth: prior.growth,
            })
            .unwrap();
        let prices = bounds.map(|tick| price_at_tick(tick).unwrap());
        let payment = quote_principal(prices, prior.price, liquidity, FundingChange::Add).unwrap().map(u128::from);
        let next = PoolBalances {
            liquidity: update.active_after,
            root: update.next_root,
            principal: std::array::from_fn(|i| prior.principal[i] + payment[i]),
            revision: prior.revision + 1,
            ..prior
        };
        let opening = PositionOpening { pool, owner: hash(&owner), boundaries: bounds, liquidity };
        let script = opening.script(self.programs.position.script(&[]).code_hash(), &self.cells[0]);
        let checkpoint = range
            .inside_growth(prior.tick, prior.growth, update.lower.after.growth_outside, update.upper.after.growth_outside)
            .unwrap();
        let account = FeeAccount { checkpoint, ..FeeAccount::default() };
        let state = self.programs.position.data("PositionState", &opening.fields_with_fees(account));
        let mut outputs = next.cells(self.programs, &self.key, &self.script);
        outputs.push(cell(owner.clone(), Some(script.clone()), state));
        for (asset, principal) in payment.into_iter().enumerate() {
            let quantity = amount(&self.ledger, &funding_wallet.assets[asset]) - principal;
            outputs.push(wallet_asset(&self.programs.asset, &self.key.assets[asset], funding_wallet.owner, quantity));
        }
        outputs.push(cell(owner, None, vec![]));
        let funding = self.fee_input(funding_wallet.owner);
        let inputs: Vec<_> = self.cells.iter().chain(&funding_wallet.assets).chain([&funding]).cloned().collect();
        let proof = update.position_funding_proof();
        let compact = prior.root == [0; 32] && prior.principal == [0; 2] && prior.growth == [0; 2];
        let proof_bytes = if compact { &[][..] } else { &proof[..] };
        let tx = self.ledger.build(&inputs, outputs.clone(), 6, position_witnesses(self.programs, proof_bytes));
        if checkpoint != [0; 2] {
            let reset = replace_output_data(&tx, 3, |bytes| bytes[96..128].fill(0));
            self.ledger.reject(&reset, &["Outputs[3].Type"], "mint-cannot-backdate-the-fee-checkpoint");
            let wrong_owner = owner_lock(self.wallets[1 - wallet].owner);
            assert_ne!(opening.owner, hash(&wrong_owner));
            let fake = PositionOpening { owner: hash(&wrong_owner), ..opening };
            let fake_script = fake.script(self.programs.position.script(&[]).code_hash(), &self.cells[0]);
            let mut wrong_outputs = outputs;
            wrong_outputs[3] =
                cell(wrong_owner, Some(fake_script), self.programs.position.data("PositionState", &fake.fields_with_fees(account)));
            let wrong_consent = self.ledger.build(&inputs, wrong_outputs, 6, position_witnesses(self.programs, proof_bytes));
            self.ledger.reject(&wrong_consent, &["Inputs[0].Type", "Outputs[3].Type"], "mint-requires-the-named-owners-consent");
        }
        if compact {
            check_budget(&self.ledger, &tx, 0, label);
        } else {
            check_budget_with_limits(&self.ledger, &tx, 0, label, MAX_FUNDING_TX_BYTES, MAX_FUNDING_WITNESS_BYTES);
        }
        let points = self.ledger.commit(&tx, label);
        self.cells = positions_at(&points, 0);
        self.wallets[wallet].assets = positions_at(&points, 4);
        self.ticks.insert(bounds[0], update.lower.after);
        self.ticks.insert(bounds[1], update.upper.after);
        self.balances = next;
        self.check_reserves();
        Position { opening, wallet, account, script, point: points[3].clone() }
    }

    fn donate(&mut self, quantities: [u64; 2], label: &str) {
        let prior = self.balances;
        let next = prior.donated(quantities);
        let wallet = self.wallets[0].clone();
        let mut outputs = next.cells(self.programs, &self.key, &self.script);
        for (asset, donation) in quantities.into_iter().enumerate() {
            let quantity = amount(&self.ledger, &wallet.assets[asset]) - u128::from(donation);
            outputs.push(wallet_asset(&self.programs.asset, &self.key.assets[asset], wallet.owner, quantity));
        }
        outputs.push(cell(owner_lock(wallet.owner), None, vec![]));
        let funding = self.fee_input(wallet.owner);
        let inputs: Vec<_> = self.cells.iter().chain(&wallet.assets).chain([&funding]).cloned().collect();
        let tx = self.ledger.build(&inputs, outputs, 5, vec![self.programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])]);
        check_budget(&self.ledger, &tx, 0, label);
        let points = self.ledger.commit(&tx, label);
        self.cells = positions_at(&points, 0);
        self.wallets[0].assets = positions_at(&points, 3);
        self.balances = next;
        self.check_reserves();
    }

    fn settle(&mut self, position: &mut Position, expected: [u128; 2], label: &str, previous_owner: Option<u8>) {
        let prior = self.balances;
        let [lower, upper] = position.opening.boundaries;
        let range = TickRange::new(lower, upper, self.key.spacing).unwrap();
        let [lower_tick, upper_tick] = [lower, upper].map(|tick| self.ticks.get(&tick).copied().unwrap_or_default());
        let inside = range.inside_growth(prior.tick, prior.growth, lower_tick.growth_outside, upper_tick.growth_outside).unwrap();
        let (payout, after) = position.account.accrue(position.opening.liquidity, inside, prior.growth).unwrap().quote_collection();
        assert_eq!(payout, expected, "independent fee allocation disagrees with SDK for {label}");
        let proof = self.index().position_fee_proof(range);
        let quantities = if expected == [0; 2] { [1; 2] } else { expected };
        let next = PoolBalances {
            position_fees: std::array::from_fn(|i| prior.position_fees[i] - quantities[i]),
            revision: prior.revision + 1,
            ..prior
        };
        let mut outputs = next.cells(self.programs, &self.key, &self.script);
        let owner = self.wallets[position.wallet].owner;
        let new_position = self.programs.position.data("PositionState", &position.opening.fields_with_fees(after));
        outputs.push(cell(owner_lock(owner), Some(position.script.clone()), new_position));
        for (asset, quantity) in quantities.into_iter().enumerate() {
            outputs.push(wallet_asset(&self.programs.asset, &self.key.assets[asset], owner, quantity));
        }
        outputs.push(cell(owner_lock(owner), None, vec![]));
        let funding = self.fee_input(owner);
        let inputs: Vec<_> = self.cells.iter().chain([&position.point, &funding]).cloned().collect();
        if let Some(previous_owner) = previous_owner {
            let mut redirected = outputs.clone();
            redirected[4].0 = redirected[4].0.clone().as_builder().lock(owner_lock(previous_owner)).build();
            let wrong = self.ledger.build(&inputs, redirected, 6, position_witnesses(self.programs, &proof));
            self.ledger.reject(&wrong, &["Inputs[3].Type"], "former-owner-cannot-receive-transferred-accrual");
        }
        let tx = self.ledger.build(&inputs, outputs, 6, position_witnesses(self.programs, &proof));
        if expected == [0; 2] {
            self.ledger.reject(&tx, &["Inputs[3].Type"], label);
            return;
        }
        check_budget_with_limits(&self.ledger, &tx, 0, label, MAX_FEE_TX_BYTES, MAX_FEE_WITNESS_BYTES);
        let points = self.ledger.commit(&tx, label);
        for (index, quantity) in quantities.into_iter().enumerate() {
            assert_eq!(amount(&self.ledger, &points[4 + index]), quantity);
        }
        position.point = points[3].clone();
        position.account = after;
        self.cells = positions_at(&points, 0);
        self.balances = next;
        self.check_reserves();
    }

    fn check_reserves(&self) {
        for (i, point) in self.cells[1..].iter().enumerate() {
            let balances = self.balances;
            assert_eq!(amount(&self.ledger, point), balances.principal[i] + balances.position_fees[i]);
        }
    }
}

fn positions_at<const N: usize>(points: &[packed::OutPoint], offset: usize) -> [packed::OutPoint; N] {
    std::array::from_fn(|index| points[offset + index].clone())
}

#[test]
fn independent_positions_share_only_the_donations_earned_in_their_ranges() {
    let programs = Programs::compile();
    let mut fixture = PoolFixture::create(&programs);
    let mut first = fixture.mint(0, [4036, 4156], 4096, "first-range-for-alice");
    let early = [64, 40];
    fixture.donate(early, "donations-before-additional-positions");
    let mut same = fixture.mint(1, [4036, 4156], 1024, "identical-range-for-bob");
    let mut disjoint = fixture.mint(0, [3976, 4036], 2048, "disjoint-range-for-alice");
    let mut overlap = fixture.mint(1, [4096, 4216], 3072, "overlapping-range-for-bob");
    assert_ne!(same.script, first.script);
    assert_ne!(same.script, overlap.script);
    assert_eq!(fixture.balances.liquidity, 8192);
    assert_eq!(same.account.checkpoint, early.map(|value| u128::from(value) * (1 << 64) / 4096));
    assert_eq!(disjoint.account.checkpoint, same.account.checkpoint.map(u128::wrapping_neg));
    assert_eq!(overlap.account.checkpoint, [0; 2]);
    let late = [80, 48];
    fixture.donate(late, "donations-with-overlapping-and-inactive-positions");

    // The active sizes are 1/2, 1/8 and 3/8. Only Alice's original
    // position existed for the earlier donation. These vectors divide
    // exactly in Q64, so no rounding convention is needed by this oracle.
    let first_payment = std::array::from_fn(|i| u128::from(early[i] + late[i] / 2));
    let same_payment = late.map(|value| u128::from(value / 8));
    let overlap_payment = late.map(|value| u128::from(value * 3 / 8));
    let principal = fixture.balances.principal;
    let root = fixture.balances.root;
    fixture.settle(&mut disjoint, [0; 2], "inactive-position-cannot-collect-donations", None);
    fixture.settle(&mut same, same_payment, "identical-range-collects-only-after-its-mint", None);
    fixture.settle(&mut same, [0; 2], "settled-position-cannot-collect-another-owners-inventory", None);
    fixture.settle(&mut overlap, overlap_payment, "overlapping-range-claims-its-own-liquidity-share", None);
    fixture.settle(&mut first, first_payment, "first-range-retains-its-earned-fees", None);
    for position in [&first, &same, &overlap, &disjoint] {
        assert_eq!(position.account.fraction, [0; 2]);
    }
    assert_eq!(fixture.balances.position_fees, [0; 2]);
    assert_eq!(fixture.balances.principal, principal);
    assert_eq!(fixture.balances.root, root);
    assert!(fixture.ledger.live.contains_key(&disjoint.point));
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence/concentrated-multiple-positions");
    fixture.ledger.archive(&directory, &programs.all());
}
