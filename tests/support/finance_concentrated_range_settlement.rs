use super::*;
use concentrated_range_settlement::{prepare_range_swap, PositionFunding, RangeSwapPlan};
use concentrated_swaps::{quote_swap, Amount, Direction, Request, Snapshot};

#[test]
fn one_position_reinvests_swap_outputs_and_reuses_withdrawn_principal_in_order() {
    let programs = Programs::compile();
    for withdraw in [false, true] {
        execute(&programs, withdraw);
    }
}

fn execute(programs: &Programs, withdraw: bool) {
    let mut fixture = PoolFixture::create(programs);
    let owned = fixture.mint(0, [4036, 4156], 4096, "range-swap-owned-position");
    fixture.mint(1, [4036, 4216], 8192, "range-swap-supporting-liquidity");
    fixture.donate([96, 48], "range-swap-accrued-fees");
    let prior = fixture.balances;
    let pool = hash(&fixture.script);
    let position = PositionFunding { opening: owned.opening, account: owned.account };
    let plan = |opening_wallet, withdraw, deposit| RangeSwapPlan {
        position,
        owner: position.opening.owner,
        opening_wallet,
        withdraw,
        swap: Request {
            direction: Direction::BToA,
            amount: Amount::ExactOutput { output: 6, maximum_input: 14 },
            price_limit: price_at_tick(4130).unwrap(),
            fee_bps: fixture.key.fee,
            step_limit: 8,
        },
        deposit,
    };
    let prepare = |plan| prepare_range_swap(pool, fixture.key.spacing, prior, fixture.index(), plan);

    let opening = [0, if withdraw { 0 } else { 100 }];
    let removed = if withdraw { position.opening.liquidity } else { 0 };
    let selected = plan(opening, removed, 512);
    let execution = prepare(selected).unwrap();
    {
        let added = 512;
        let withdrawn = execution.withdrawal.as_ref().map_or([0; 2], |step| step.principal);
        let starting = execution.withdrawal.as_ref().map_or(prior, |step| step.balances);
        let [lower, upper] = position.opening.boundaries.map(|tick| price_at_tick(tick).unwrap());
        if let Some(step) = &execution.withdrawal {
            let expected_withdrawal = [
                u128::from(removed) * (1 << 32) * (upper - prior.price) / (upper * prior.price),
                u128::from(removed) * (prior.price - lower) / (1 << 32),
            ];
            assert_eq!(withdrawn, expected_withdrawal);
            assert_eq!(step.balances.liquidity, 8192);
            assert_ne!(step.balances.root, prior.root);
            assert_eq!(step.position.opening.liquidity, 0);
            assert_eq!(step.position.account.owed, [32, 16]);
            assert_eq!(step.position.account.fraction, [0, 0]);
        }
        let index = if let Some(step) = &execution.withdrawal {
            fixture.index().apply_range_update(&step.update).unwrap()
        } else {
            fixture.index()
        };
        let reference = quote_swap(
            Snapshot {
                price: starting.price,
                liquidity: starting.liquidity,
                principal: starting.principal,
                fee_inventory: starting.position_fees,
                growth: starting.growth,
            },
            index.swap_ticks(),
            selected.swap,
        )
        .unwrap();
        assert_eq!(execution.swap_amounts, [reference.gross_input, reference.output]);
        assert!(!execution.swap_tape.is_empty());
        assert_eq!(execution.swapped.principal, reference.state.principal);
        assert_eq!(execution.swapped.growth, reference.state.growth);
        assert_eq!(execution.swapped.position_fees, reference.state.fee_inventory);

        let midpoint = reference.state.price;
        let funded = execution.deposit.principal;
        assert_eq!(
            funded,
            [
                (u128::from(added) * (1 << 32) * (upper - midpoint)).div_ceil(upper * midpoint),
                (u128::from(added) * (midpoint - lower)).div_ceil(1 << 32),
            ]
        );
        assert!(funded[0] > opening[0]);
        if removed > 0 {
            assert!(withdrawn[1] >= u128::from(reference.gross_input));
            assert_eq!(execution.deposit.position.account.owed, [32, 16]);
            assert_eq!(execution.deposit.position.account.checkpoint, execution.swapped.growth);
        }
        let received = [u128::from(reference.output), 0];
        let spent = [0, u128::from(reference.gross_input)];
        assert_eq!(execution.closing_wallet, std::array::from_fn(|i| opening[i] + withdrawn[i] + received[i] - spent[i] - funded[i]));
        assert_eq!(execution.deposit.balances.principal, std::array::from_fn(|i| reference.state.principal[i] + funded[i]));
        assert_eq!(execution.deposit.balances.revision, prior.revision + 1);
        assert_eq!(execution.deposit.position.opening.liquidity, position.opening.liquidity - removed + added);
        assert!(execution.index.matches(pool, execution.deposit.balances.root));
    }

    assert!(prepare(plan([0, 0], 0, 512)).is_none(), "a later deposit cannot fund the earlier swap");
    assert!(prepare(plan([0, 0], 4097, 512)).is_none(), "withdrawal is limited by the owned position");
    assert!(prepare(plan([0, 100], 0, 10_000)).is_none(), "a deposit cannot exceed the wallet after its swap");
    assert!(prepare(RangeSwapPlan { owner: hash(&owner_lock(BOB)), ..plan([0, 100], 0, 512) }).is_none());
    let foreign_pool = RangeSwapPlan {
        position: PositionFunding { opening: PositionOpening { pool: [1; 32], ..position.opening }, ..position },
        ..plan([0, 100], 0, 512)
    };
    assert!(prepare(foreign_pool).is_none());
}
