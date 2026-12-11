//! Price one ordered extension receipt using confirmed policy, ticks and funding.

use super::{
    claim_cells::ClaimCells,
    concentrated_extension_pair::{self as pair, ClaimOrder, Execution, Order, Terms},
    concentrated_extension_quotes::ExtensionQuote,
    concentrated_fee_quotes::FeePolicyQuote,
    concentrated_pool::{script_hash, PoolFeePolicy, PoolKey},
    concentrated_swaps::{Direction, Request},
    concentrated_tick_history::TickSnapshot,
    live_settlement_cells::{claim_opening, require_pool_opening, wallet_amount},
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        governed::{ExtensionVault, SettlementShape},
        ChainSnapshot, Identity,
    },
    swap_fees::ExtensionAdjustment,
};
use anyhow::{ensure, Context, Result};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{
    core::TransactionView,
    packed::{self, OutPoint, Script},
};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub struct PairOrder {
    pub request: Request,
    pub maximum_debit: u128,
    pub adjustment: ExtensionAdjustment,
}

pub enum Funding<'a> {
    Wallets([[LiveCell; 2]; 2]),
    Mixed { wallet: [LiveCell; 2], claim: [LiveCell; 3], layout: &'a ClaimCells, position: ClaimOrder },
}

pub struct Market<'a> {
    pub pool: &'a Script,
    pub key: &'a PoolKey,
    pub ticks: &'a TickSnapshot,
    pub policy: &'a FeePolicyQuote,
    pub extension: &'a ExtensionQuote,
    pub pool_inputs: [LiveCell; 3],
}

pub struct PairQuote {
    pub origin: ChainSnapshot,
    pub policy: packed::CellDep,
    pub policy_executable: OutPoint,
    pub vault: ExtensionVault,
    pub orders: [Order; 2],
    pub terms: Terms,
    pub execution: Execution,
    inputs: Vec<LiveCell>,
    dependencies: Vec<LiveCell>,
}

impl PairQuote {
    pub fn inputs(&self) -> impl Iterator<Item = &OutPoint> {
        self.inputs.iter().map(|cell| &cell.out_point)
    }

    pub fn verify_candidate(&self, tx: &TransactionView, client: &CkbRpcClient) -> Result<()> {
        let inputs = tx.inputs();
        let fee =
            inputs.get(self.inputs.len()).context("missing distinct capacity funding for the ordered extension")?.previous_output();
        ensure!(
            inputs.len() == self.inputs.len() + 1
                && !self.inputs().any(|quoted| *quoted == fee)
                && inputs.into_iter().zip(self.inputs()).all(|(input, quoted)| input.previous_output() == *quoted),
            "ordered extension candidate differs from the quoted inputs"
        );
        for expected in &self.dependencies {
            ensure!(
                tx.cell_deps().into_iter().any(|dep| dep.out_point() == expected.out_point && dep.dep_type().as_slice() == [0]),
                "ordered extension candidate is missing a quoted dependency"
            );
        }
        let observations = self.inputs.iter().chain(&self.dependencies).cloned().collect::<Vec<_>>();
        let current = observe_freshness(client, self.origin, &observations)?;
        ensure!(current == QuoteFreshness::Current, "ordered extension quote is stale before signing: {current:?}");
        Ok(())
    }
}

impl Market<'_> {
    pub fn quote(self, requests: [PairOrder; 2], funding: Funding<'_>) -> Result<PairQuote> {
        let Self { pool, key, ticks, policy, extension, pool_inputs } = self;
        let pool_hash = script_hash(pool);
        policy.require_tick_snapshot(key, pool_hash, ticks)?;
        let vault = &extension.vault;
        ensure!(
            matches!(key.fee_policy, Some(PoolFeePolicy::Treasury(_)))
                && vault.origin == policy.origin
                && vault.pool == pool_hash
                && vault.currencies == key.assets.each_ref().map(script_hash),
            "ordered extension quote requires matching in-pool treasury, ticks and extension custody"
        );

        require_pool_opening(pool, &key.assets, ticks, &pool_inputs)?;

        let mut inputs = Vec::with_capacity(11);
        let ([a, b], claim) = match funding {
            Funding::Wallets(wallets) => {
                ensure!(vault.shape == SettlementShape::WalletPair, "two-wallet quote requires the admitted wallet-pair extension");
                let a = wallet_opening(&wallets[0], &key.assets)?;
                let b = wallet_opening(&wallets[1], &key.assets)?;
                inputs.extend(pool_inputs);
                inputs.extend(wallets.into_iter().flatten());
                ([a, b], None)
            }
            Funding::Mixed { wallet, claim, layout, position } => {
                ensure!(vault.shape == SettlementShape::MixedPair, "mixed quote requires the admitted wallet-Claim extension");
                let sold = usize::from(requests[position.index()].request.direction == Direction::BToA);
                let authenticated = claim_opening(&claim, layout, key.network, &key.assets[sold])?;
                let mut opening = [0; 2];
                opening[sold] = authenticated.ticket;
                let mut owners = [wallet_opening(&wallet, &key.assets)?; 2];
                owners[position.index()] = (authenticated.owner, opening);
                inputs.extend(claim);
                inputs.extend(pool_inputs);
                inputs.extend(wallet);
                (owners, Some((position, authenticated.backing)))
            }
        };
        ensure!(a.0 != b.0 && a.0 != vault.authority && b.0 != vault.authority, "each order needs its own funding owner");
        let (custody, executables) = extension.observations().split_at(3);
        inputs.extend(custody.iter().cloned());
        let dependencies = policy.observations().iter().chain(executables).cloned().collect::<Vec<_>>();
        let mut unique = BTreeSet::new();
        ensure!(
            inputs.iter().chain(&dependencies).all(|cell| unique.insert(&cell.out_point)),
            "ordered extension quote repeats a Cell"
        );

        let terms = Terms {
            revision: policy.revision,
            share_bps: policy.treasury.context("missing live treasury terms")?.share_bps,
            opening_vault: vault.balances,
            charge_cap: u128::from(vault.maximum_charge),
            rebate_cap: u128::from(vault.maximum_rebate),
        };
        let orders = std::array::from_fn(|slot| {
            let order = requests[slot];
            Order {
                opening: [a.1, b.1][slot],
                request: policy.price(order.request),
                maximum_debit: order.maximum_debit,
                adjustment: order.adjustment,
            }
        });
        let execution = match claim {
            Some((position, backing)) => {
                pair::prepare_mixed(pool_hash, ticks.balances, ticks.index.clone(), orders, terms, position, backing)
            }
            None => pair::prepare(pool_hash, ticks.balances, ticks.index.clone(), orders, terms),
        }
        .context("unquotable ordered extension pair")?;
        Ok(PairQuote {
            origin: policy.origin,
            policy: policy.dependency(),
            policy_executable: policy.observations()[1].out_point.clone(),
            vault: vault.clone(),
            orders,
            terms,
            execution,
            inputs,
            dependencies,
        })
    }
}

fn wallet_opening(cells: &[LiveCell; 2], assets: &[Script; 2]) -> Result<(Identity, [u128; 2])> {
    let owner = cells[0].output.lock();
    let [a, b] = [0, 1].map(|slot| wallet_amount(&cells[slot], &owner, &assets[slot]));
    Ok((script_hash(&owner), [a?, b?]))
}
