//! Bind a multi-pool settlement plan to one confirmed opening snapshot.

use super::{
    claim_cells::ClaimCells,
    concentrated_multi_batch::{
        self as batch, ClaimCredit, Execution, Market, Operation, PositionInputs, PositionLane, MAX_ASSETS, MAX_OWNERS, MAX_POOLS,
    },
    concentrated_pool::{script_hash, PoolKey, PositionCell, SettlementDeployment},
    concentrated_range_settlement::PositionFunding,
    concentrated_tick_history::TickSnapshot,
    live_settlement_cells::{claim_opening, require_pool_opening, wallet_amount, ClaimOpening},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{ChainSnapshot, Identity},
};
use anyhow::{ensure, Context, Result};
use cellscript::{ckb_blake2b256, CompileMetadata};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{
    core::TransactionView,
    packed::{OutPoint, Script, WitnessArgs},
    prelude::*,
};
use std::collections::{BTreeMap, BTreeSet};

pub struct PoolInput<'a> {
    pub identity: &'a Script,
    pub key: &'a PoolKey,
    pub ticks: TickSnapshot,
    pub cells: [LiveCell; 3],
}

pub struct ClaimInput<'a> {
    pub layout: &'a ClaimCells,
    pub asset: &'a Script,
    pub owner: usize,
    pub cells: [LiveCell; 3],
}

pub struct PositionInput<'a> {
    pub pool: usize,
    pub owner: usize,
    pub identity: &'a Script,
    pub cell: LiveCell,
}

pub struct Opening<'a> {
    pub origin: ChainSnapshot,
    pub codes: [Identity; 6],
    pub position_metadata: &'a CompileMetadata,
    pub pools: Vec<PoolInput<'a>>,
    pub owners: &'a [Script],
    pub wallets: Vec<LiveCell>,
    pub claims: Vec<ClaimInput<'a>>,
    pub positions: Vec<PositionInput<'a>>,
    pub fee: LiveCell,
    pub dependencies: Vec<LiveCell>,
}

pub struct BatchQuote {
    pub origin: ChainSnapshot,
    pub opening: Vec<Vec<u128>>,
    pub claims: Vec<ClaimOpening>,
    pub pool_roots: Vec<Identity>,
    pub execution: Execution,
    operations: Vec<Operation>,
    inputs: Vec<LiveCell>,
    dependencies: Vec<LiveCell>,
}

impl BatchQuote {
    pub fn inputs(&self) -> impl Iterator<Item = &OutPoint> {
        self.inputs.iter().map(|cell| &cell.out_point)
    }

    pub fn dependencies(&self) -> impl Iterator<Item = &OutPoint> {
        self.dependencies.iter().map(|cell| &cell.out_point)
    }

    pub fn freshness(&self, client: &CkbRpcClient) -> Result<QuoteFreshness> {
        let cells = self.inputs.iter().chain(&self.dependencies).cloned().collect::<Vec<_>>();
        Ok(observe_freshness(client, self.origin, &cells)?)
    }

    pub fn verify_candidate(&self, tx: &TransactionView, client: &CkbRpcClient) -> Result<()> {
        let inputs = tx.inputs();
        ensure!(
            inputs.len() == self.inputs.len()
                && inputs.into_iter().zip(self.inputs()).all(|(input, point)| input.previous_output() == *point),
            "multi-pool candidate differs from the quoted inputs"
        );
        for point in self.dependencies() {
            ensure!(
                tx.cell_deps().into_iter().any(|dep| dep.out_point() == *point && dep.dep_type().as_slice() == [0]),
                "multi-pool candidate is missing a quoted executable dependency"
            );
        }
        let tape = tx.witnesses().get(tx.outputs().len()).context("missing ordered settlement witness")?.raw_data();
        let witness = WitnessArgs::from_slice(&tape)?;
        ensure!(
            witness.output_type().to_opt().is_some_and(|data| data.raw_data().as_ref() == self.execution.tape.as_slice()),
            "multi-pool candidate differs from the quoted transcript"
        );
        let freshness = self.freshness(client)?;
        ensure!(freshness == QuoteFreshness::Current, "multi-pool quote is stale before signing: {freshness:?}");
        Ok(())
    }
}

impl Opening<'_> {
    /// Replay the original commands against authenticated successor pools.
    /// All non-pool inputs and deployed executables stay bound to the order.
    pub fn rebuild(self, previous: &BatchQuote) -> Result<BatchQuote> {
        let quote = self.quote(&previous.operations)?;
        let market_count = previous.execution.markets.len();
        let same_cells = |before: &[LiveCell], after: &[LiveCell]| {
            before.len() == after.len()
                && before.iter().zip(after).all(|(a, b)| a.out_point == b.out_point && a.output == b.output && a.data == b.data)
        };
        ensure!(
            quote.origin.genesis == previous.origin.genesis
                && quote.execution.markets.len() == market_count
                && quote.execution.markets.iter().zip(&previous.execution.markets).all(|(a, b)| {
                    a.pool == b.pool
                        && a.assets == b.assets
                        && a.deployment == b.deployment
                        && a.fee == b.fee
                        && a.spacing == b.spacing
                })
                && same_cells(&previous.inputs[market_count * 3..], &quote.inputs[market_count * 3..])
                && same_cells(&previous.dependencies, &quote.dependencies),
            "multi-pool rebuild changed the bound markets, funding or code"
        );
        Ok(quote)
    }

    pub fn quote(self, operations: &[Operation]) -> Result<BatchQuote> {
        let Self { origin, codes, position_metadata, pools, owners, wallets, claims, positions, fee, dependencies } = self;
        ensure!(
            origin.confirmed && (2..=MAX_POOLS).contains(&pools.len()) && (1..=MAX_OWNERS).contains(&owners.len()),
            "multi-pool quote needs a confirmed tip and bounded pools and owners"
        );
        let owner_hashes = owners.iter().map(script_hash).collect::<Vec<_>>();
        ensure!(
            owner_hashes.iter().collect::<BTreeSet<_>>().len() == owners.len()
                && fee.output.lock() == owners[0]
                && fee.output.type_().is_none()
                && fee.data.is_empty(),
            "multi-pool owners and sponsor capacity must be distinct and bound"
        );
        let assets: BTreeMap<_, _> =
            pools.iter().flat_map(|pool| pool.key.assets.each_ref()).map(|asset| (script_hash(asset), asset)).collect();
        ensure!(
            (2..=MAX_ASSETS).contains(&assets.len())
                && wallets.len() == owners.len() * assets.len()
                && assets.values().all(|asset| exact_data2(asset, codes[0])),
            "multi-pool funding must cover each admitted asset for every owner"
        );
        let mut executables = codes.into_iter().collect::<BTreeSet<_>>();
        let mut inputs = Vec::new();
        let mut markets = Vec::with_capacity(pools.len());
        for pool in pools {
            let hash = script_hash(pool.identity);
            let key = pool.key;
            ensure!(
                key.network == origin.genesis
                    && pool.ticks.tip.hash == origin.tip
                    && pool.ticks.tip.height == origin.height
                    && pool.ticks.matches_pool(hash, key, pool.ticks.tip)
                    && key.fee_policy.is_none()
                    && key.deployment == SettlementDeployment::new(codes).committed
                    && u8::from(pool.identity.hash_type()) == 4,
                "multi-pool quote differs from a fixed-fee deployment or its confirmed tick snapshot"
            );
            require_pool_opening(pool.identity, &key.assets, &pool.ticks, &pool.cells)?;
            require_pool_locks(&pool.cells, hash, key, codes[1], codes[2])?;
            executables.insert(pool.identity.code_hash().unpack());
            markets.push(Market {
                pool: hash,
                assets: key.assets.each_ref().map(script_hash),
                fee: key.fee,
                spacing: key.spacing,
                deployment: key.deployment,
                balances: pool.ticks.balances,
                index: pool.ticks.index.clone(),
            });
            inputs.extend(pool.cells);
        }
        let pool_roots = markets.iter().map(|market| market.balances.root).collect();
        let opening = owners
            .iter()
            .zip(wallets.chunks_exact(assets.len()))
            .map(|(owner, funding)| {
                assets.values().zip(funding).map(|(asset, cell)| wallet_amount(cell, owner, asset)).collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        inputs.extend(wallets);
        let mut credits = Vec::with_capacity(claims.len());
        let mut claim_openings = Vec::with_capacity(claims.len());
        for claim in claims {
            let asset = script_hash(claim.asset);
            let live = claim_opening(&claim.cells, claim.layout, origin.genesis, claim.asset)?;
            ensure!(
                assets.contains_key(&asset) && owner_hashes.get(claim.owner) == Some(&live.owner),
                "Claim does not fund its quoted wallet lane"
            );
            credits.push(ClaimCredit {
                owner: claim.owner,
                asset,
                vault: claim.layout.identity().custody,
                ticket: live.ticket,
                supply: live.backing,
            });
            claim_openings.push(live);
            executables.insert(claim.layout.claim_type.code_hash().unpack());
            inputs.extend(claim.cells);
        }
        ensure!(
            positions.is_empty() || position_metadata.artifact_hash.as_deref() == Some(hex::encode(codes[3]).as_str()),
            "Position layout belongs to a different executable"
        );
        let mut lanes = Vec::with_capacity(positions.len());
        for position in positions {
            let market = markets.get(position.pool).context("Position names an unknown market")?;
            ensure!(
                exact_data2(position.identity, codes[3])
                    && position.identity.args().raw_data().len() == 32
                    && owners.get(position.owner) == Some(&position.cell.output.lock()),
                "Position Type or owner differs from the quoted funding lane"
            );
            let (opening, account) =
                PositionCell::read(position_metadata, &position.cell.output, &position.cell.data, position.identity, market.pool)
                    .and_then(|cell| cell.fee_state())
                    .context("Position differs from its live pool or generated schema")?;
            lanes.push(PositionLane {
                owner: position.owner,
                pool: position.pool,
                identity: script_hash(position.identity),
                state: PositionFunding { opening, account },
            });
            inputs.push(position.cell);
        }
        inputs.push(fee);
        let observed: BTreeSet<_> = dependencies.iter().map(|cell| ckb_blake2b256(&cell.data)).collect();
        ensure!(observed == executables, "multi-pool quote lacks the exact deployed executables");
        let mut unique = BTreeSet::new();
        ensure!(
            inputs.iter().chain(&dependencies).all(|cell| unique.insert(&cell.out_point)),
            "multi-pool settlement repeats a quoted Cell"
        );
        let execution = if !lanes.is_empty() {
            batch::prepare_batch(markets, opening.clone(), operations, &credits, Some(PositionInputs { positions: &lanes, codes }))
        } else if !credits.is_empty() {
            batch::prepare_with_claims(markets, opening.clone(), operations, &credits)
        } else {
            batch::prepare(markets, opening.clone(), operations)
        }
        .context("unquotable ordered settlement from the live inputs")?;
        Ok(BatchQuote {
            origin,
            opening,
            claims: claim_openings,
            pool_roots,
            execution,
            operations: operations.to_vec(),
            inputs,
            dependencies,
        })
    }
}

fn exact_data2(script: &Script, code: Identity) -> bool {
    u8::from(script.hash_type()) == 4 && script.code_hash().as_slice() == code
}

fn require_pool_locks(
    cells: &[LiveCell; 3],
    pool: Identity,
    key: &PoolKey,
    reserve_code: Identity,
    state_code: Identity,
) -> Result<()> {
    let state = cells[0].output.lock();
    ensure!(
        exact_data2(&state, state_code) && state.args().raw_data().as_ref() == pool,
        "pool Lock differs from the admitted deployment"
    );
    let controller = script_hash(&state);
    for (cell, asset) in cells[1..].iter().zip(&key.assets) {
        let binding = [pool, controller, script_hash(asset)].concat();
        let lock = cell.output.lock();
        ensure!(
            exact_data2(&lock, reserve_code)
                && lock.args().raw_data().as_ref() == ckb_blake2b256(&binding)
                && cell.data[16..] == binding,
            "pool reserve differs from the admitted Lock and asset domain"
        );
    }
    Ok(())
}
