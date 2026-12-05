//! Position accounting vectors evaluated against the complete tick tree and CKB-VM.

use std::collections::BTreeMap;

use super::{
    concentrated_positions::{quote_principal, FeeAccount, FundingChange, TickRange, Q64},
    concentrated_swaps, execute_cases, locked_probe, proof_arg, sdk_range_case, Arg, Case, CellDataTransition, Digest, Index,
    RangeChange, Tick, POOL,
};

#[derive(Clone, Copy, Default)]
struct PositionAccount {
    liquidity: u64,
    fees: FeeAccount,
}

impl PositionAccount {
    fn wire_argument(self) -> Arg {
        let mut bytes = Vec::new();
        for number in
            [u128::from(self.liquidity), self.fees.checkpoint[0], self.fees.checkpoint[1], self.fees.owed[0], self.fees.owed[1]]
        {
            bytes.extend(number.to_le_bytes());
        }
        for fraction in self.fees.fraction {
            bytes.extend(fraction.to_le_bytes());
        }
        Arg::Bytes(bytes)
    }
}

fn settlement_arg(price: u128, principal: [u64; 2], paid: [u128; 2]) -> Arg {
    Arg::Bytes(
        [price, u128::from(principal[0]), u128::from(principal[1]), paid[0], paid[1]]
            .into_iter()
            .flat_map(u128::to_le_bytes)
            .collect(),
    )
}

fn position_case(
    label: &'static str,
    index: &Index,
    change: RangeChange,
    before: PositionAccount,
    paid: [u128; 2],
    price: u128,
) -> (Case, PositionAccount) {
    let [lower, upper] = change.bounds;
    let lower_before = index.at(lower);
    let upper_before = index.at(upper);
    let range = TickRange::new(lower as u64, upper as u64, change.spacing).unwrap();
    let growth_inside = |lower: Tick, upper: Tick| {
        range
            .inside_growth(change.current as u64, change.growth, [lower.growth_a, lower.growth_b], [upper.growth_a, upper.growth_b])
            .unwrap()
    };
    let mut after = before;
    let (mut case, principal) = if change.amount == 0 {
        (
            Case {
                label,
                entry: "realise",
                args: vec![
                    Arg::Hash(POOL),
                    change.wire_arguments(change.active),
                    Arg::Bytes(lower_before.bytes()),
                    proof_arg(index.proof(lower)),
                    Arg::Bytes(upper_before.bytes()),
                    proof_arg(index.proof(upper)),
                    Arg::Hash(index.root()),
                ],
                accepts: true,
                cells: None,
            },
            [0; 2],
        )
    } else {
        let delta = u64::try_from(change.amount).unwrap();
        after.liquidity = if change.increase { before.liquidity + delta } else { before.liquidity - delta };
        let lower_after = change.after_tick(lower_before, lower);
        let upper_after = change.after_tick(upper_before, upper);
        if before.liquidity == 0 {
            after.fees.checkpoint = growth_inside(lower_after, upper_after);
        }
        let prices = [lower, upper].map(|tick| concentrated_swaps::price_at_tick(tick as u64).unwrap());
        let direction = if change.increase { FundingChange::Add } else { FundingChange::Remove };
        let principal = quote_principal(prices, price, delta, direction).unwrap();
        (Case { entry: "fund", ..sdk_range_case(label, index, change, [lower_after, upper_after]) }, principal)
    };
    if before.liquidity != 0 {
        after.fees = before.fees.accrue(before.liquidity, growth_inside(lower_before, upper_before), change.growth).unwrap();
    }
    for (owed, paid) in after.fees.owed.iter_mut().zip(paid) {
        *owed = owed.checked_sub(paid).unwrap();
    }
    let settlement_price = if change.amount == 0 { 0 } else { price };
    case.args.extend([before.wire_argument(), after.wire_argument(), settlement_arg(settlement_price, principal, paid)]);
    (case, after)
}

fn fund_cell_case(label: &'static str, proof: &Case, change: RangeChange) -> Case {
    let hash = |index: usize| match &proof.args[index] {
        Arg::Hash(value) => *value,
        _ => panic!("expected a root in slot {index}"),
    };
    let bytes = |index: usize| match &proof.args[index] {
        Arg::Bytes(value) => value.clone(),
        _ => panic!("expected a record in slot {index}"),
    };
    let amounts = bytes(13);
    let amount = |index| u128::from_le_bytes(amounts[index * 16..(index + 1) * 16].try_into().unwrap());
    let initial_reserves = [1_000_000, 2_000_000, 4_000_000, 8_000_000];
    let next_principal = |index| {
        if change.increase {
            initial_reserves[index] + amount(index + 1)
        } else {
            initial_reserves[index] - amount(index + 1)
        }
    };
    let pool_cell = |active: u128, root: Digest, reserves: [u128; 4]| {
        let mut data = (change.current as u64).to_le_bytes().to_vec();
        data.extend(active.to_le_bytes());
        data.extend(root);
        for number in [amount(0), change.growth[0], change.growth[1]].into_iter().chain(reserves) {
            data.extend(number.to_le_bytes());
        }
        data.extend(change.spacing.to_le_bytes());
        data.extend(POOL);
        data
    };
    let before = [pool_cell(change.active, hash(8), initial_reserves), bytes(11)];
    let after = [
        pool_cell(
            change.next_active(),
            hash(10),
            [next_principal(0), next_principal(1), initial_reserves[2] - amount(3), initial_reserves[3] - amount(4)],
        ),
        bytes(12),
    ];
    let mut args = proof.args[..8].to_vec();
    args.extend([proof.args[9].clone(), Arg::Bytes(amounts)]);
    Case { label, entry: "fund_cells", args, accepts: true, cells: Some(CellDataTransition { before, after }) }
}

fn position_cases() -> Vec<Case> {
    let empty = Index::new(BTreeMap::new());
    let change =
        RangeChange { bounds: [4036, 4156], current: 4096, spacing: 60, amount: 7000, increase: true, active: 0, growth: [0; 2] };
    let price = concentrated_swaps::price_at_tick(change.current as u64).unwrap();
    let [lower, upper] = change.bounds;
    let price_at_upper = concentrated_swaps::price_at_tick(upper as u64).unwrap();
    let initial = PositionAccount::default();
    let open_ticks = change.bounds.map(|index| change.after_tick(empty.at(index), index));
    let opened = empty.changed(lower, open_ticks[0]).changed(upper, open_ticks[1]);
    let (open, account) = position_case("initial position with rounded-up two-asset funding", &empty, change, initial, [0; 2], price);
    let running = RangeChange { active: change.amount, growth: [Q64 + Q64 / 7, 2 * Q64 + Q64 / 9], ..change };
    let second = RangeChange { amount: 1379, ..running };
    let (new_owner, new_account) =
        position_case("existing range with no backdated fees for new liquidity", &opened, second, initial, [0; 2], price);
    assert_eq!(new_account.fees.checkpoint, running.growth);
    assert_eq!(new_account.fees.owed, [0; 2]);
    let (increase, _) = position_case("accrue at the earlier size and fund more liquidity", &opened, second, account, [1, 2], price);
    let removal = RangeChange { amount: 1000, increase: false, ..running };
    let (partial, _) = position_case("round down principal while collecting accrued fees", &opened, removal, account, [1, 2], price);
    let increase_cells = fund_cell_case("live Cell data records increased principal and paid fees", &increase, second);
    let removal_cells = fund_cell_case("live Cell data records returned principal and paid fees", &partial, removal);
    let close = RangeChange { increase: false, ..running };
    let (closed, closed_account) =
        position_case("withdraw all liquidity and retain accrued fees", &opened, close, account, [0; 2], price);
    let realise = RangeChange { amount: 0, increase: false, ..running };
    let complete_payment = account.fees.accrue(account.liquidity, running.growth, running.growth).unwrap().owed;
    let (both_fee_assets, collected_account) =
        position_case("realise both fees without changing the tick root", &opened, realise, account, complete_payment, price);
    let zero_active = RangeChange { active: 0, ..realise };
    let (closed_collect, _) =
        position_case("collect after retiring both tick leaves", &empty, zero_active, closed_account, closed_account.fees.owed, price);
    let (after_repeat, _) =
        position_case("repeat checkpoint does not earn the same fees again", &opened, realise, collected_account, [0; 2], price);
    let crossed = opened.changed(upper, Tick { growth_a: running.growth[0], growth_b: running.growth[1], ..opened.at(upper) });
    let beyond_range =
        RangeChange { current: upper, active: 0, growth: [running.growth[0] + Q64, running.growth[1] + Q64], ..realise };
    let (outside, outside_account) = position_case(
        "outside-range fees stop accruing after crossing the upper tick",
        &crossed,
        beyond_range,
        account,
        [0; 2],
        price_at_upper,
    );
    assert_eq!(outside_account.fees.owed, complete_payment);
    let adjacent = RangeChange { bounds: [3976, lower], amount: 1379, ..running };
    let (mint_adjacent, adjacent_account) =
        position_case("initialize a range with a negative inside checkpoint", &opened, adjacent, initial, [0; 2], price);
    assert_eq!(adjacent_account.fees.checkpoint, running.growth.map(u128::wrapping_neg));
    let adjacent_ticks = adjacent.bounds.map(|index| adjacent.after_tick(opened.at(index), index));
    let before_cross = opened.changed(3976, adjacent_ticks[0]);
    let after_cross =
        before_cross.changed(lower, Tick { growth_a: running.growth[0], growth_b: running.growth[1], ..adjacent_ticks[1] });
    let after_donation = RangeChange {
        amount: 0,
        current: lower - 1,
        active: adjacent.amount,
        growth: running.growth.map(|growth| growth * 3),
        increase: false,
        ..adjacent
    };
    let (cross_zero, crossed_account) = position_case(
        "realise fees after inside growth passes through zero",
        &after_cross,
        after_donation,
        adjacent_account,
        [0; 2],
        concentrated_swaps::price_at_tick(after_donation.current as u64).unwrap(),
    );
    assert_eq!(crossed_account.fees.checkpoint, running.growth);
    assert_eq!(crossed_account.fees.owed, running.growth.map(|growth| growth * 2 * adjacent.amount / Q64));
    let above_tick = RangeChange { current: upper - 1, ..change };
    let (boundary_price, _) =
        position_case("exact boundary price with preceding active tick", &empty, above_tick, initial, [0; 2], price_at_upper);
    let mut cases = vec![
        open.clone(),
        new_owner,
        increase.clone(),
        partial,
        closed,
        both_fee_assets.clone(),
        closed_collect,
        after_repeat.clone(),
        outside,
        mint_adjacent,
        cross_zero,
        boundary_price,
        increase_cells.clone(),
        removal_cells,
    ];

    for (mut case, label, argument, replacement) in [
        (open.clone(), "wrong funding amount with authentic roots", 13, settlement_arg(price, [0, 0], [0; 2])),
        (
            open.clone(),
            "price from a different current tick",
            13,
            settlement_arg(
                price_at_upper,
                quote_principal(
                    [concentrated_swaps::price_at_tick(lower as u64).unwrap(), price_at_upper],
                    price_at_upper,
                    change.amount as u64,
                    FundingChange::Add,
                )
                .unwrap(),
                [0; 2],
            ),
        ),
        (open, "position successor does not match the pool delta", 12, PositionAccount { liquidity: 1, ..account }.wire_argument()),
        (
            increase,
            "accrual overflows the outstanding fee balance",
            11,
            PositionAccount { fees: FeeAccount { owed: [u128::MAX; 2], ..account.fees }, ..account }.wire_argument(),
        ),
        (both_fee_assets.clone(), "zero-delta settlement cannot draw principal", 9, settlement_arg(0, [1, 0], complete_payment)),
        (both_fee_assets.clone(), "zero-delta settlement has no price", 9, settlement_arg(price, [0; 2], complete_payment)),
        (both_fee_assets.clone(), "fee payment above accrued balance", 9, settlement_arg(0, [0; 2], [u128::MAX, 2])),
        (after_repeat, "same realised payout cannot be paid again", 9, settlement_arg(0, [0; 2], complete_payment)),
    ] {
        case.label = label;
        case.args[argument] = replacement;
        case.accepts = false;
        cases.push(case);
    }
    let mut lost_fraction = both_fee_assets;
    lost_fraction.label = "fee collection must preserve fractional carry";
    lost_fraction.accepts = false;
    let Arg::Bytes(after) = &mut lost_fraction.args[8] else { unreachable!() };
    after[80] ^= 1;
    cases.push(lost_fraction);
    for (label, cell, offset) in [
        ("actual successor pool has a different tick root", 0, 24),
        ("actual successor pool misstates principal", 0, 104),
        ("actual successor pool misstates fee inventory", 0, 136),
        ("actual successor pool misstates tick spacing", 0, 168),
        ("actual successor pool misstates its key", 0, 176),
        ("actual successor position misstates liquidity", 1, 0),
    ] {
        let mut case = increase_cells.clone();
        case.label = label;
        case.accepts = false;
        case.cells.as_mut().unwrap().after[cell][offset] ^= 1;
        cases.push(case);
    }
    cases
}

#[test]
fn position_transitions_bind_principal_and_fees_to_the_authenticated_ticks() {
    let dir = locked_probe(
        "finance_position_accounting_vectors",
        include_str!("finance_concentrated_position_accounting.cell"),
        &[
            ("finance_concentrated_position_accounting", "concentrated-position-accounting"),
            ("finance_concentrated_tick_index", "concentrated-tick-index"),
        ],
    );
    execute_cases(
        dir.path(),
        &position_cases(),
        &[("fund", 72 * 1024, 1792), ("realise", 40 * 1024, 1536), ("fund_cells", 90 * 1024, 1536)],
    );
}
