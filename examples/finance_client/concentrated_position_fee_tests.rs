use super::*;
use crate::{
    concentrated_positions::{FundingChange, Q64},
    concentrated_tick_index::RangeLiquidityChange,
};

fn pool(root: [u8; 32], growth: [u128; 2]) -> PoolBalances {
    PoolBalances {
        price: 1 << 32,
        tick: 4096,
        liquidity: 4,
        root,
        principal: [100; 2],
        position_fees: [7, 8],
        protocol_fees: [0; 2],
        growth,
        surplus: [3; 2],
        revision: 7,
    }
}

#[test]
fn partial_collection_keeps_whole_liability_and_fraction_at_authenticated_boundaries() -> Result<()> {
    let id = [7; 32];
    let position = PositionOpening { pool: id, owner: [8; 32], boundaries: [4000, 4200], liquidity: 2 };
    let range = TickRange::new(4000, 4200, 1).unwrap();
    let empty = TickIndex::reconstruct(id, [0; 32], []).unwrap();
    let funded = empty
        .range_liquidity_update(RangeLiquidityChange {
            range,
            current: 4096,
            amount: 4,
            funding: FundingChange::Add,
            active_before: 0,
            growth: [0; 2],
        })
        .unwrap();
    let ticks = empty.apply_range_update(&funded).unwrap();
    let observed = pool(ticks.root_hash(), [Q64 + Q64 / 4, Q64 / 8]);
    let opening = FeeAccount { owed: [1, 0], fraction: [0, (Q64 / 4) as u64], ..FeeAccount::default() };
    let (accrued, proof) = accrue(1, observed, &ticks, position, opening)?;
    assert_eq!(accrued.owed, [3, 0]);
    assert_eq!(accrued.fraction, [(Q64 / 2) as u64; 2]);
    assert_eq!(proof, ticks.position_fee_proof(range));
    let realised = collection(accrued, observed, [0, 0])?;
    assert_eq!(realised.account, accrued);
    assert_eq!(realised.pool.position_fees, observed.position_fees);
    let partial = collection(accrued, observed, [1, 0])?;
    assert_eq!(partial.account.owed, [2, 0]);
    assert_eq!(partial.account.fraction, accrued.fraction);
    assert_eq!(partial.pool.position_fees, [6, 8]);
    assert_eq!(partial.pool.principal, observed.principal);
    let (next, _) = accrue(1, partial.pool, &ticks, position, partial.account)?;
    assert_eq!(next, partial.account);
    assert!(collection(next, partial.pool, [3, 0]).is_err());
    assert!(accrue(1, PoolBalances { root: [1; 32], ..observed }, &ticks, position, opening).is_err());
    Ok(())
}

#[test]
fn a_retired_position_uses_the_carried_liability_even_when_both_ticks_are_absent() -> Result<()> {
    let position = PositionOpening { pool: [7; 32], owner: [8; 32], boundaries: [4000, 4200], liquidity: 0 };
    let ticks = TickIndex::reconstruct(position.pool, [0; 32], []).unwrap();
    let observed = PoolBalances { liquidity: 0, ..pool([0; 32], [Q64; 2]) };
    let carried = FeeAccount { checkpoint: [Q64 + 1, 13], owed: [4, 2], fraction: [9, 11] };
    let (accrued, proof) = accrue(1, observed, &ticks, position, carried)?;
    assert_eq!(accrued, carried);
    assert_eq!(proof, [0; 2 * OPENING_BYTES]);
    let settled = collection(accrued, observed, [4, 2])?;
    assert_eq!(settled.account, FeeAccount { owed: [0, 0], ..carried });
    assert!(accrue(1, observed, &ticks, PositionOpening { liquidity: 1, ..position }, carried).is_err());
    Ok(())
}
