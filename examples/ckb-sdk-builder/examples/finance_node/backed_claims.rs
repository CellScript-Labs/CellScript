//! A funded two-asset claim lifecycle on the disposable pinned node.

#[path = "claim_pool_recipe.rs"]
mod claim_pool;

#[path = "claim_lifecycle_recipe.rs"]
mod lifecycle;

#[path = "claim_swap_batch.rs"]
mod claim_swap_batch;
pub(super) use claim_swap_batch::{run as run_swap_batch, run_mixed as run_mixed_swap_batch, run_native_mixed, NativeMixedProfile};

#[path = "signed_claim.rs"]
mod signed_claim;
pub(super) use signed_claim::run as run_signed_intent;

#[path = "native_claim_campaign.rs"]
pub(super) mod native_claim_campaign;
#[path = "native_claims.rs"]
mod native_claims;
#[path = "native_pool_swaps.rs"]
pub(super) mod native_pool_swaps;

use super::{
    backend::{cell, prefixed, Backend, Cell, Program},
    bundle,
    claim_accounting::{estimate, Action, Holding, Operation, Vault, VaultBalances, WalletAsset},
    claim_cells::{hash, ClaimCells, ClaimDeployment},
    pool_operation_recipe::{compose, Operation as PoolOperation},
    protocol::{self, deploy_and_fund, issue_asset, token_cell, value, Pool, SwapAmount, Wallet},
    quote,
    recipe_builder::ComparedCandidate,
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::EntryWitnessArg::U64;
use cellscript_ckb_adapter::CkbSdkAcceptance;
use ckb_types::{core::TransactionView, packed, prelude::*};
use lifecycle::{Backing, Leg, Operation as ClaimOperation};
use serde_json::json;
use std::{fs, path::Path};

pub struct Programs {
    pub(super) pool: protocol::Programs,
    lock: Program,
    claims: Program,
}

const STOCK: u128 = 1_000_000;
const BUDGET: CommitBudget = CommitBudget { cycles: 7_000_000, transaction_bytes: 8192, witness_bytes: 1024 };

pub(super) fn pin_claim_deployment(
    finance: &Path,
    node: &Backend,
    asset: &Program,
    reserve: &Program,
    lock: &Program,
    pool: Option<&Program>,
) -> Result<()> {
    let mut bindings = String::from("module finance_claim_deployment;\n");
    for (name, digest) in [
        ("asset_code_hash", ckb_hash::blake2b_256(asset.code())),
        ("reserve_code_hash", ckb_hash::blake2b_256(reserve.code())),
        ("state_lock_code_hash", ckb_hash::blake2b_256(lock.code())),
        ("swap_pool_code_hash", pool.map_or([0; 32], |program| ckb_hash::blake2b_256(program.code()))),
        ("network_domain", node.network_domain),
    ] {
        let literal = digest.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
        bindings.push_str(&format!("public fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
    }
    fs::write(finance.join("claim-deployment/src/lib.cell"), bindings)?;
    Ok(())
}

impl Programs {
    pub fn compile(node: &Backend, root: &Path, cellc: &Path) -> Result<Self> {
        let pool = protocol::Programs::compile(root, &node.run_dir, cellc, node, false)?;
        Self::with_pool(node, cellc, pool)
    }

    pub(super) fn compile_campaign(node: &Backend, root: &Path, cellc: &Path) -> Result<Self> {
        let pool = protocol::Programs::compile_lifecycle(root, cellc, node)?;
        Self::with_pool(node, cellc, pool)
    }

    fn with_pool(node: &Backend, cellc: &Path, pool: protocol::Programs) -> Result<Self> {
        let finance = node.run_dir.join("packages/finance");
        let artifacts = node.run_dir.join("artifacts");
        let compile = |name, action| Program::compile(&finance.join(name), name, action, cellc, node, &artifacts);
        let lock = compile("concentrated-state-lock", false)?;
        pin_claim_deployment(&finance, node, &pool.asset, &pool.reserve, &lock, Some(&pool.pool))?;
        let claims = compile("claims", true)?;
        Ok(Self { pool, lock, claims })
    }

    pub fn all(&self) -> [&Program; 7] {
        [&self.pool.asset, &self.pool.reserve, &self.lock, &self.claims, &self.pool.pool, &self.pool.lp, &self.pool.minimum]
    }

    fn custody(&self) -> ClaimPrograms<'_> {
        ClaimPrograms { asset: &self.pool.asset, reserve: &self.pool.reserve, lock: &self.lock, claims: &self.claims }
    }

    fn deployment(&self, network: [u8; 32]) -> ClaimDeployment {
        self.custody().deployment(network)
    }

    fn vault_cells(&self, layouts: &ClaimCells, asset: &packed::Script, supply: u128, revision: u64) -> Result<[Cell; 2]> {
        self.custody().vault_cells(layouts, asset, supply, revision)
    }

    fn ticket(&self, node: &Backend, vault: &Position, holder: u8, amount: u128) -> Result<Cell> {
        self.custody().ticket(node, &vault.layout, holder, amount)
    }

    fn witness(&self, slots: &[(usize, u64, u64)]) -> Result<Vec<packed::WitnessArgs>> {
        self.custody().witness(slots)
    }
}

pub(super) struct ClaimPrograms<'a> {
    pub(super) asset: &'a Program,
    pub(super) reserve: &'a Program,
    pub(super) lock: &'a Program,
    pub(super) claims: &'a Program,
}

impl ClaimPrograms<'_> {
    pub(super) fn deployment(&self, network: [u8; 32]) -> ClaimDeployment {
        ClaimDeployment {
            network,
            claims: self.claims.script(&[]).code_hash(),
            asset: self.asset.script(&[]).code_hash(),
            reserve_lock: self.reserve.script(&[]).code_hash(),
            state_lock: self.lock.script(&[]).code_hash(),
        }
    }

    pub(super) fn vault_cells(&self, layouts: &ClaimCells, asset: &packed::Script, supply: u128, revision: u64) -> Result<[Cell; 2]> {
        Ok([
            cell(
                layouts.state_lock.clone(),
                Some(layouts.vault_type.clone()),
                self.claims.data("ClaimVault", &layouts.vault_fields(supply, revision))?,
            ),
            cell(
                layouts.reserve_lock.clone(),
                Some(asset.clone()),
                self.reserve.data("ReserveData", &layouts.reserve_fields(supply))?,
            ),
        ])
    }

    pub(super) fn ticket(&self, node: &Backend, layouts: &ClaimCells, holder: u8, amount: u128) -> Result<Cell> {
        Ok(cell(
            node.owner(holder),
            Some(layouts.claim_type.clone()),
            self.claims.data("ClaimData", &[("amount", amount.to_le_bytes().to_vec())])?,
        ))
    }

    pub(super) fn witness(&self, slots: &[(usize, u64, u64)]) -> Result<Vec<packed::WitnessArgs>> {
        let mut witnesses = vec![packed::WitnessArgs::default(); slots.iter().map(|(i, _, _)| i + 1).max().unwrap_or(0)];
        for &(index, input, output) in slots {
            witnesses[index] = self.claims.witness(&[U64(input), U64(output)])?;
        }
        Ok(witnesses)
    }

    fn open_cells(&self, node: &mut Backend, asset: &packed::Script, origin: &packed::OutPoint) -> Result<(ClaimCells, [Cell; 3])> {
        let layouts = self.deployment(node.network_domain).open(asset, origin, 0).context("claim deployment scope")?;
        let retained = node.refresh(origin)?;
        let [vault, backing] = self.vault_cells(&layouts, asset, 0, 0)?;
        Ok((layouts, [vault, backing, retained]))
    }

    pub(super) fn open_candidate(
        &self,
        node: &mut Backend,
        asset: &packed::Script,
        wallet: &mut Wallet,
        origin: packed::OutPoint,
    ) -> Result<(ClaimCells, TransactionView)> {
        let (layouts, cells) = self.open_cells(node, asset, &origin)?;
        let mut outputs = cells.to_vec();
        outputs.push(cell(node.owner(wallet.key), None, vec![]));
        let tx = node.build(&[origin, wallet.funding()?], outputs, 3, self.witness(&[(0, 0, 0)])?)?;
        Ok((layouts, tx))
    }

    fn deposit_cells(
        &self,
        node: &Backend,
        vault: &Position,
        holder: u8,
        funding: &packed::OutPoint,
        amount: u128,
    ) -> Result<(u128, [Cell; 4])> {
        let supply = vault.supply.checked_add(amount).context("deposit exceeds amount range")?;
        let change = value(node, funding)?.checked_sub(amount).context("deposit wallet funding")?;
        let [state, backing] = self.vault_cells(&vault.layout, &vault.asset, supply, vault.revision + 1)?;
        let ticket = self.ticket(node, &vault.layout, holder, amount)?;
        let retained = token_cell(self.asset, node, &vault.asset, holder, change)?;
        Ok((supply, [state, backing, ticket, retained]))
    }

    pub(super) fn deposit_candidate(
        &self,
        node: &Backend,
        vault: &Position,
        wallet: &mut Wallet,
        funding: packed::OutPoint,
        amount: u128,
    ) -> Result<(u128, TransactionView)> {
        let (supply, cells) = self.deposit_cells(node, vault, wallet.key, &funding, amount)?;
        let mut outputs = cells.to_vec();
        outputs.push(cell(node.owner(wallet.key), None, vec![]));
        let inputs = [vault.points[0].clone(), vault.points[1].clone(), funding, wallet.funding()?];
        let tx = node.build(&inputs, outputs, 4, self.witness(&[(0, 0, 0), (2, 0, 0)])?)?;
        Ok((supply, tx))
    }
}

pub(super) struct Position {
    pub(super) asset: packed::Script,
    pub(super) layout: ClaimCells,
    pub(super) points: [packed::OutPoint; 2],
    pub(super) supply: u128,
    pub(super) revision: u64,
}

impl Position {
    pub(super) fn continue_at(&mut self, points: &[packed::OutPoint], supply: u128) {
        self.points = [points[0].clone(), points[1].clone()];
        self.supply = supply;
        self.revision += 1;
    }

    fn release(
        &self,
        node: &Backend,
        programs: &Programs,
        holder: u8,
        recipient: u8,
        ticket: &packed::OutPoint,
        amount: u128,
    ) -> Result<[Cell; 4]> {
        let payment = token_cell(&programs.pool.asset, node, &self.asset, recipient, amount)?;
        let [state, reserve, change] = self.debit_claim(node, programs, holder, ticket, amount)?;
        Ok([state, reserve, payment, change])
    }

    fn debit_claim(
        &self,
        node: &Backend,
        programs: &Programs,
        holder: u8,
        ticket: &packed::OutPoint,
        amount: u128,
    ) -> Result<[Cell; 3]> {
        let supply = self.supply.checked_sub(amount).context("release exceeds the vault")?;
        let residual = value(node, ticket)?.checked_sub(amount).context("release exceeds the claim")?;
        let [state, reserve] = programs.vault_cells(&self.layout, &self.asset, supply, self.revision + 1)?;
        let change =
            if residual > 0 { programs.ticket(node, self, holder, residual)? } else { cell(node.owner(holder), None, vec![]) };
        Ok([state, reserve, change])
    }
}

pub fn run(node: &mut Backend, programs: &Programs) -> Result<()> {
    let keys = [node.key_labels[0], node.key_labels[1]];
    let [mut alice, mut bob] = deploy_and_fund(node, &programs.all(), keys.map(|key| (key, 20)))?;
    let (asset_a, issued_a) = issue_asset(&programs.pool.asset, node, alice.key, alice.key, alice.funding()?, "claims-issue-asset-a")?;
    let (asset_b, issued_b) = issue_asset(&programs.pool.asset, node, bob.key, bob.key, bob.funding()?, "claims-issue-asset-b")?;
    let (mut a, a_wallet) = open(node, programs, asset_a, &mut alice, issued_a)?;
    let (mut b, b_wallet) = open(node, programs, asset_b, &mut bob, issued_b)?;
    let minted_a = deposit(node, programs, &mut a, &mut alice, a_wallet, 600)?;
    let minted_b = deposit(node, programs, &mut b, &mut bob, b_wallet, 400)?;
    let split_outputs = [programs.ticket(node, &a, alice.key, 350)?, programs.ticket(node, &a, bob.key, 250)?];
    let split = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: ClaimOperation::Transfer, inputs: &[minted_a[2].clone()], outputs: &split_outputs }],
        &[alice.funding()?],
        cell(node.owner(alice.key), None, vec![]),
        "claims-transfer-part-of-a-holding",
    )?;

    let released_a = a.release(node, programs, alice.key, bob.key, &split[0], 50)?;
    let released_b = b.release(node, programs, bob.key, alice.key, &minted_b[2], 75)?;
    let redeem = ClaimOperation::Redeem(Backing::Token);
    let swapped = lifecycle::complete(
        node,
        programs,
        &[
            Leg { operation: redeem, inputs: &[a.points[0].clone(), a.points[1].clone(), split[0].clone()], outputs: &released_a },
            Leg { operation: redeem, inputs: &[b.points[0].clone(), b.points[1].clone(), minted_b[2].clone()], outputs: &released_b },
        ],
        &[alice.funding()?, bob.funding()?],
        cell(node.owner(alice.key), None, vec![]),
        "claims-exchange-two-assets-across-vaults",
    )?;
    a.continue_at(&swapped, a.supply - 50);
    b.continue_at(&swapped[4..], b.supply - 75);
    let outputs = a.release(node, programs, bob.key, bob.key, &split[1], 250)?;
    let inputs = [a.points[0].clone(), a.points[1].clone(), split[1].clone()];
    let redeemed = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: redeem, inputs: &inputs, outputs: &outputs }],
        &[bob.funding()?],
        cell(node.owner(bob.key), None, vec![]),
        "claims-redeem-and-refund-holder-capacity",
    )?;
    a.continue_at(&redeemed, a.supply - 250);

    let [alice_hash, bob_hash] = keys.map(|key| hash(&node.owner(key)));
    let [a_id, b_id] = [a.layout.identity(), b.layout.identity()];
    let wallet =
        |id: super::claim_accounting::ClaimId, owner, amount| WalletAsset { network: id.network, asset: id.asset, owner, amount };
    let opening = [wallet(a_id, alice_hash, STOCK), wallet(b_id, bob_hash, STOCK)];
    let books = [a_id, b_id].map(|claim| Vault { claim, balances: VaultBalances::default() });
    let operations = [
        Operation { claim: a_id, owner: alice_hash, amount: 600, action: Action::Deposit },
        Operation { claim: b_id, owner: bob_hash, amount: 400, action: Action::Deposit },
        Operation { claim: a_id, owner: alice_hash, amount: 250, action: Action::Transfer { recipient: bob_hash } },
        Operation { claim: a_id, owner: alice_hash, amount: 50, action: Action::RedeemTo { recipient: bob_hash } },
        Operation { claim: b_id, owner: bob_hash, amount: 75, action: Action::RedeemTo { recipient: alice_hash } },
        Operation { claim: a_id, owner: bob_hash, amount: 250, action: Action::Redeem },
    ];
    let expected = estimate(&books, &[], &opening, &operations).map_err(|error| anyhow::anyhow!("claim accounting: {error:?}"))?;
    let holdings = [(&swapped[3], a_id), (&swapped[7], b_id)].map(|(point, claim)| -> Result<Holding> {
        let owner = hash(&node.refresh(point)?.0.lock());
        Ok(Holding { claim, owner, amount: value(node, point)? })
    });
    let [a_hold, b_hold] = holdings;
    let [a_book, b_book] = [&a, &b].map(|vault| observe_vault(node, vault));
    let balances = [
        wallet(a_id, alice_hash, value(node, &minted_a[3])?),
        wallet(a_id, bob_hash, value(node, &swapped[2])? + value(node, &redeemed[2])?),
        wallet(b_id, alice_hash, value(node, &swapped[6])?),
        wallet(b_id, bob_hash, value(node, &minted_b[3])?),
    ];
    expected
        .reconcile(&[a_book?, b_book?], &[a_hold?, b_hold?], &balances)
        .map_err(|error| anyhow::anyhow!("confirmed claim reconciliation: {error:?}"))?;
    let (refund, data) = node.refresh(&redeemed[3])?;
    ensure!(refund.lock() == node.owner(bob.key) && refund.type_().is_none() && data.is_empty(), "claim storage refund differs");
    node.records.push(json!({"case":"claims-confirmed-vault-and-wallet-journal", "status":"matched",
        "supply":[a.supply,b.supply],"revisions":[a.revision,b.revision],"wallet_quantities":balances.map(|asset|asset.amount),
        "vault_points":[prefixed(a.points[0].as_slice()),prefixed(b.points[0].as_slice())],"claim_refund_shannons":u64::from(refund.capacity())}));
    let pool_funding = provide_b(node, programs, &alice, &mut bob, &minted_b[3])?;
    alice.a = minted_a[3].clone();
    alice.b = pool_funding;
    let assets = [a.asset.clone(), b.asset.clone()];
    let (mut pool, opening) = protocol::initialise(&programs.pool, node, &mut alice, assets, 30, 1, 100_000, 500_000)?;
    let candidate = compose(node, &programs.pool, &pool, PoolOperation::Initialise, opening)?;
    let created = submit_recipe(node, programs, &candidate, "claims-create-authentic-constant-product-pool")?;
    pool.points = created[..3].to_vec();
    swap_claim(node, programs, &mut pool, &mut a, &mut alice, &swapped[3], 123)?;
    swap_claim(node, programs, &mut pool, &mut b, &mut bob, &swapped[7], 325)?;
    let claim_a = deposit(node, programs, &mut a, &mut alice, created[3].clone(), 1_000)?;
    let claim_b = deposit(node, programs, &mut b, &mut alice, created[4].clone(), 10_000)?;
    fund_liquidity(node, programs, &pool, [&mut a, &mut b], &mut alice, [&claim_a[2], &claim_b[2]])?;
    native_claims::run(node, programs, &mut alice, &mut bob)?;
    Ok(())
}

fn provide_b(
    node: &mut Backend,
    programs: &Programs,
    provider: &Wallet,
    source: &mut Wallet,
    point: &packed::OutPoint,
) -> Result<packed::OutPoint> {
    let (output, _) = node.refresh(point)?;
    let asset = output.type_().to_opt().context("pool funding needs a typed asset")?;
    let capacity_funding = source.funding()?;
    let next = value(node, point)?.checked_sub(600_000).context("insufficient pool funding")?;
    let outputs = vec![
        token_cell(&programs.pool.asset, node, &asset, provider.key, 600_000)?,
        token_cell(&programs.pool.asset, node, &asset, source.key, next)?,
        cell(node.owner(source.key), None, vec![]),
    ];
    let tx = node.build(&[point.clone(), capacity_funding], outputs, 2, vec![])?;
    let points = node.commit(&node.sign(&tx)?, "transfer-backing-asset-to-pool-provider")?;
    Ok(points[0].clone())
}

fn swap_claim(
    node: &mut Backend,
    programs: &Programs,
    pool: &mut Pool,
    vault: &mut Position,
    holder: &mut Wallet,
    ticket: &packed::OutPoint,
    sold: u128,
) -> Result<()> {
    let (direction, bought) = if pool.assets[0] == vault.asset {
        (quote::Direction::AForB, &pool.assets[1])
    } else {
        ensure!(pool.assets[1] == vault.asset, "claim asset is absent from this pool");
        (quote::Direction::BForA, &pool.assets[0])
    };
    let quote = node.measure_quote("claim-funded-swap", || quote::swap_exact_in(pool.state, direction, sold, 1))?;
    let payment = token_cell(&programs.pool.asset, node, bought, holder.key, quote.amount_out)?;
    let [state, reserve, change] = vault.debit_claim(node, programs, holder.key, ticket, sold)?;
    let revision = pool.revision.checked_add(1).context("pool revision exhausted")?;
    let successor = pool_successor(node, programs, pool, quote.next, revision)?;
    let label = if direction == quote::Direction::AForB { "claim-funded-pool-a-for-b" } else { "claim-funded-pool-b-for-a" };
    let points = claim_pool::complete(
        node,
        programs,
        &[Leg {
            operation: ClaimOperation::SwapFunding(Backing::Token),
            inputs: &[vault.points[0].clone(), vault.points[1].clone(), ticket.clone()],
            outputs: &[state, reserve, payment, change],
        }],
        claim_pool::PoolCells { controller: &pool.controller, inputs: &pool.points, outputs: &successor },
        claim_pool::Mode::Swap {
            direction,
            amount: SwapAmount::ExactInput { gross: quote.amount_in, minimum_output: quote.amount_out },
        },
        claim_pool::Funding { owner: holder.key, inputs: &[holder.funding()?] },
        label,
    )?;
    vault.continue_at(&points, vault.supply - sold);
    observe_vault(node, vault)?;
    let (output, _) = node.refresh(&points[2])?;
    ensure!(output.lock() == node.owner(holder.key) && output.type_().to_opt().as_ref() == Some(bought), "live claim payout differs");
    ensure!(value(node, &points[2])? == quote.amount_out, "live claim payout amount differs");
    observe_pool_reserves(node, &points[4..7], quote.next)?;
    pool.points = points[4..7].to_vec();
    pool.state = quote.next;
    pool.revision = revision;
    Ok(())
}

fn pool_successor(node: &Backend, programs: &Programs, pool: &Pool, next: quote::PoolState, revision: u64) -> Result<[Cell; 3]> {
    Ok([
        cell(pool.controller.clone(), Some(pool.identity.clone()), protocol::pool_data(&programs.pool, node, pool, next, revision)?),
        protocol::reserve(&programs.pool, pool, 0, next.reserve_a)?,
        protocol::reserve(&programs.pool, pool, 1, next.reserve_b)?,
    ])
}

fn observe_pool_reserves(node: &mut Backend, points: &[packed::OutPoint], next: quote::PoolState) -> Result<()> {
    node.refresh(&points[1])?;
    node.refresh(&points[2])?;
    ensure!(value(node, &points[1])? == next.reserve_a && value(node, &points[2])? == next.reserve_b, "live pool reserves differ");
    Ok(())
}

fn fund_liquidity(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    [vault_a, vault_b]: [&mut Position; 2],
    holder: &mut Wallet,
    [ticket_a, ticket_b]: [&packed::OutPoint; 2],
) -> Result<()> {
    ensure!(vault_a.asset == pool.assets[0] && vault_b.asset == pool.assets[1], "claim assets differ from the pool pair");
    let a_max = value(node, ticket_a)?;
    let b_max = value(node, ticket_b)?;
    let quote = node.measure_quote("claim-funded-deposit", || quote::deposit(pool.state, a_max, b_max, 1))?;
    let revision = pool.revision.checked_add(1).context("pool revision exhausted")?;
    let successor = pool_successor(node, programs, pool, quote.next, revision)?;
    let shares = protocol::shares(&programs.pool, pool, node.owner(holder.key), quote.minted)?;
    let [a_outputs, b_outputs] = [
        vault_a.debit_claim(node, programs, holder.key, ticket_a, quote.used_a)?,
        vault_b.debit_claim(node, programs, holder.key, ticket_b, quote.used_b)?,
    ];
    let points = claim_pool::complete(
        node,
        programs,
        &[
            Leg {
                operation: ClaimOperation::LiquidityFunding,
                inputs: &[vault_a.points[0].clone(), vault_a.points[1].clone(), ticket_a.clone()],
                outputs: &a_outputs,
            },
            Leg {
                operation: ClaimOperation::LiquidityFunding,
                inputs: &[vault_b.points[0].clone(), vault_b.points[1].clone(), ticket_b.clone()],
                outputs: &b_outputs,
            },
        ],
        claim_pool::PoolCells { controller: &pool.controller, inputs: &pool.points, outputs: &successor },
        claim_pool::Mode::Deposit { offered: [a_max, b_max], minimum_shares: quote.minted, shares },
        claim_pool::Funding { owner: holder.key, inputs: &[holder.funding()?] },
        "claim-funded-constant-product-liquidity",
    )?;
    vault_a.continue_at(&points[4..], vault_a.supply - quote.used_a);
    vault_b.continue_at(&points[7..], vault_b.supply - quote.used_b);
    observe_vault(node, vault_a)?;
    observe_vault(node, vault_b)?;
    observe_pool_reserves(node, &points, quote.next)?;
    let (shares, _) = node.refresh(&points[3])?;
    ensure!(shares.lock() == node.owner(holder.key) && shares.type_().to_opt().as_ref() == Some(&pool.lp), "live LP output differs");
    ensure!(value(node, &points[3])? == quote.minted, "live LP quantity differs");
    node.records.push(json!({"case":"claim-funded-liquidity-confirmed-balances","status":"matched",
        "used":[quote.used_a,quote.used_b],"minted":quote.minted,"vault_supply":[vault_a.supply,vault_b.supply],
        "pool_reserves":[quote.next.reserve_a,quote.next.reserve_b],"pool_lp_supply":quote.next.total_lp}));
    Ok(())
}

fn open(
    node: &mut Backend,
    programs: &Programs,
    asset: packed::Script,
    wallet: &mut Wallet,
    origin: packed::OutPoint,
) -> Result<(Position, packed::OutPoint)> {
    let (layouts, outputs) = programs.custody().open_cells(node, &asset, &origin)?;
    let inputs = [origin, wallet.funding()?];
    let points = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: ClaimOperation::Open(Backing::Token), inputs: &inputs, outputs: &outputs }],
        &[],
        cell(node.owner(wallet.key), None, vec![]),
        "claims-open-empty-authentic-vault",
    )?;
    Ok((
        Position { asset, layout: layouts, points: [points[0].clone(), points[1].clone()], supply: 0, revision: 0 },
        points[2].clone(),
    ))
}

fn deposit(
    node: &mut Backend,
    programs: &Programs,
    vault: &mut Position,
    wallet: &mut Wallet,
    funding: packed::OutPoint,
    amount: u128,
) -> Result<Vec<packed::OutPoint>> {
    let (supply, outputs) = programs.custody().deposit_cells(node, vault, wallet.key, &funding, amount)?;
    let inputs = [vault.points[0].clone(), vault.points[1].clone(), funding];
    let points = lifecycle::complete(
        node,
        programs,
        &[Leg { operation: ClaimOperation::Mint(Backing::Token), inputs: &inputs, outputs: &outputs }],
        &[wallet.funding()?],
        cell(node.owner(wallet.key), None, vec![]),
        "claims-deposit-real-asset-and-mint",
    )?;
    vault.continue_at(&points, supply);
    Ok(points)
}

pub(super) fn observe_vault(node: &mut Backend, vault: &Position) -> Result<Vault> {
    let (_, data) = node.refresh(&vault.points[0])?;
    node.refresh(&vault.points[1])?;
    let supply = u128::from_le_bytes(data[64..80].try_into()?);
    let revision = u64::from_le_bytes(data[80..88].try_into()?);
    let assets = value(node, &vault.points[1])?;
    ensure!(revision == vault.revision && supply == vault.supply && supply == assets, "live claim vault diverges");
    Ok(Vault { claim: vault.layout.identity(), balances: VaultBalances { assets, claim_backing: supply, ..Default::default() } })
}

fn submit(node: &mut Backend, programs: &Programs, tx: &TransactionView, label: &str) -> Result<Vec<packed::OutPoint>> {
    let installed = programs.all();
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &installed, node, tx)?;
    let (signed, signing) = prepared.sign(&installed, node)?;
    submit_prepared(node, &prepared, &signed, &signing, label)
}

fn submit_recipe(
    node: &mut Backend,
    programs: &Programs,
    candidate: &ComparedCandidate,
    label: &str,
) -> Result<Vec<packed::OutPoint>> {
    let installed = programs.all();
    let prepared = candidate.prepare(node, &installed)?;
    let (signed, signing) = candidate.sign(node, &installed, &prepared)?;
    let points = submit_prepared(node, &prepared, &signed, &signing, label)?;
    candidate.record(node, &prepared)?;
    Ok(points)
}

fn submit_prepared(
    node: &mut Backend,
    prepared: &bundle::Prepared,
    signed: &TransactionView,
    signing: &cellscript_ckb_adapter::ProtocolBundleSignedTransactionEvidence,
    label: &str,
) -> Result<Vec<packed::OutPoint>> {
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    let dry = acceptance.dry_run_signed_protocol_bundle(signed, &prepared.materialization, signing)?;
    let pool = acceptance.test_signed_protocol_bundle(signed, &prepared.materialization, signing, &dry)?;
    BUDGET.check(signed, dry.aggregate_cycles.max(pool.tx_pool_cycles))?;
    let submission = acceptance.submit_signed_protocol_bundle(signed, signing, &pool)?;
    node.complete_submitted(
        signed,
        label,
        json!({"formal_bundle":prepared.report,"signing":signing,"signed_node_execution":dry,"tx_pool":pool,"submission":submission}),
    )
}
