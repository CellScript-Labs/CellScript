//! A funded two-asset claim lifecycle on the disposable pinned node.

use super::{
    backend::{cell, copy_package, prefixed, Backend, Cell, Program},
    bundle,
    claim_accounting::{estimate, Action, Holding, Operation, Vault, VaultBalances, WalletAsset},
    claim_cells::{hash, ClaimCells, ClaimDeployment},
    protocol::{deploy_and_fund, issue_asset, token_cell, value, Wallet},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::EntryWitnessArg::U64;
use cellscript_ckb_adapter::CkbSdkAcceptance;
use ckb_types::{core::TransactionView, packed, prelude::*};
use serde_json::json;
use std::{fs, path::Path};

pub struct Programs {
    asset: Program,
    reserve: Program,
    lock: Program,
    claims: Program,
}

const STOCK: u128 = 1_000_000;
const BUDGET: CommitBudget = CommitBudget { cycles: 7_000_000, transaction_bytes: 8192, witness_bytes: 1024 };

impl Programs {
    pub fn compile(node: &Backend, root: &Path, cellc: &Path) -> Result<Self> {
        let finance = node.run_dir.join("packages/finance");
        for name in ["asset", "reserve", "concentrated-state-lock", "layouts", "claim-deployment", "claims"] {
            copy_package(&root.join("examples/finance").join(name), &finance.join(name))?;
        }
        let artifacts = node.run_dir.join("artifacts");
        let compile =
            |name, action| Program::compile(&finance.join(name), name, action, cellc, &node.chain, &node.genesis, &artifacts);
        let asset = compile("asset", true)?;
        let reserve = compile("reserve", false)?;
        let lock = compile("concentrated-state-lock", false)?;
        let mut bindings = String::from("module finance_claim_deployment;\n");
        for (name, digest) in [
            ("asset_code_hash", ckb_hash::blake2b_256(asset.code())),
            ("reserve_code_hash", ckb_hash::blake2b_256(reserve.code())),
            ("state_lock_code_hash", ckb_hash::blake2b_256(lock.code())),
            ("swap_pool_code_hash", [0; 32]),
            ("network_domain", node.network_domain),
        ] {
            let literal = digest.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            bindings.push_str(&format!("public fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
        }
        fs::write(finance.join("claim-deployment/src/lib.cell"), bindings)?;
        let claims = compile("claims", true)?;
        Ok(Self { asset, reserve, lock, claims })
    }

    pub fn all(&self) -> [&Program; 4] {
        [&self.asset, &self.reserve, &self.lock, &self.claims]
    }

    fn deployment(&self, network: [u8; 32]) -> ClaimDeployment {
        ClaimDeployment {
            network,
            claims: self.claims.script(&[]).code_hash(),
            asset: self.asset.script(&[]).code_hash(),
            reserve_lock: self.reserve.script(&[]).code_hash(),
            state_lock: self.lock.script(&[]).code_hash(),
        }
    }

    fn vault_cells(&self, layouts: &ClaimCells, asset: &packed::Script, supply: u128, revision: u64) -> Result<[Cell; 2]> {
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

    fn ticket(&self, node: &Backend, vault: &Position, holder: u8, amount: u128) -> Result<Cell> {
        Ok(cell(
            node.owner(holder),
            Some(vault.layout.claim_type.clone()),
            self.claims.data("ClaimData", &[("amount", amount.to_le_bytes().to_vec())])?,
        ))
    }

    fn witness(&self, slots: &[(usize, u64, u64)]) -> Result<Vec<packed::WitnessArgs>> {
        let mut witnesses = vec![packed::WitnessArgs::default(); slots.iter().map(|(i, _, _)| i + 1).max().unwrap_or(0)];
        for &(index, input, output) in slots {
            witnesses[index] = self.claims.witness(&[U64(input), U64(output)])?;
        }
        Ok(witnesses)
    }
}

struct Position {
    asset: packed::Script,
    layout: ClaimCells,
    points: [packed::OutPoint; 2],
    supply: u128,
    revision: u64,
}

impl Position {
    fn continue_at(&mut self, points: &[packed::OutPoint], supply: u128) {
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
        let supply = self.supply.checked_sub(amount).context("release exceeds the vault")?;
        let residual = value(node, ticket)?.checked_sub(amount).context("release exceeds the claim")?;
        let [state, reserve] = programs.vault_cells(&self.layout, &self.asset, supply, self.revision + 1)?;
        let payment = token_cell(&programs.asset, node, &self.asset, recipient, amount)?;
        let change =
            if residual > 0 { programs.ticket(node, self, holder, residual)? } else { cell(node.owner(holder), None, vec![]) };
        Ok([state, reserve, payment, change])
    }
}

pub fn run(node: &mut Backend, programs: &Programs) -> Result<()> {
    let keys = [node.key_labels[0], node.key_labels[1]];
    let [mut alice, mut bob] = deploy_and_fund(node, &programs.all(), keys.map(|key| (key, 9)))?;
    let (asset_a, issued_a) = issue_asset(&programs.asset, node, alice.key, alice.key, alice.funding()?, "claims-issue-asset-a")?;
    let (asset_b, issued_b) = issue_asset(&programs.asset, node, bob.key, bob.key, bob.funding()?, "claims-issue-asset-b")?;
    let (mut a, a_wallet) = open(node, programs, asset_a, &mut alice, issued_a)?;
    let (mut b, b_wallet) = open(node, programs, asset_b, &mut bob, issued_b)?;
    let minted_a = deposit(node, programs, &mut a, &mut alice, a_wallet, 600)?;
    let minted_b = deposit(node, programs, &mut b, &mut bob, b_wallet, 400)?;
    let split = node.build(
        &[minted_a[2].clone(), alice.funding()?],
        vec![
            programs.ticket(node, &a, alice.key, 350)?,
            programs.ticket(node, &a, bob.key, 250)?,
            cell(node.owner(alice.key), None, vec![]),
        ],
        2,
        programs.witness(&[(0, 0, 0)])?,
    )?;
    let split = node.commit_with_budget(&node.sign(&split)?, "claims-transfer-part-of-a-holding", Some(&BUDGET))?;

    let mut outputs = a.release(node, programs, alice.key, bob.key, &split[0], 50)?.to_vec();
    outputs.extend(b.release(node, programs, bob.key, alice.key, &minted_b[2], 75)?);
    outputs.push(cell(node.owner(alice.key), None, vec![]));
    let inputs = [&a.points[..], &split[..1], &b.points[..], &minted_b[2..3], &[alice.funding()?, bob.funding()?]].concat();
    let exchange = node.build(&inputs, outputs, 8, programs.witness(&[(0, 0, 0), (2, 0, 0), (3, 3, 4), (5, 3, 4)])?)?;
    let swapped = submit(node, programs, &exchange, "claims-exchange-two-assets-across-vaults")?;
    a.continue_at(&swapped, a.supply - 50);
    b.continue_at(&swapped[4..], b.supply - 75);
    let mut outputs = a.release(node, programs, bob.key, bob.key, &split[1], 250)?.to_vec();
    outputs.push(cell(node.owner(bob.key), None, vec![]));
    let inputs = [a.points[0].clone(), a.points[1].clone(), split[1].clone(), bob.funding()?];
    let redeem = node.build(&inputs, outputs, 4, programs.witness(&[(0, 0, 0), (2, 0, 0)])?)?;
    let redeemed = submit(node, programs, &redeem, "claims-redeem-and-refund-holder-capacity")?;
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
    Ok(())
}

fn open(
    node: &mut Backend,
    programs: &Programs,
    asset: packed::Script,
    wallet: &mut Wallet,
    origin: packed::OutPoint,
) -> Result<(Position, packed::OutPoint)> {
    let layouts = programs.deployment(node.network_domain).open(&asset, &origin, 0).context("claim deployment scope")?;
    let retained = node.refresh(&origin)?;
    let outputs = programs
        .vault_cells(&layouts, &asset, 0, 0)?
        .into_iter()
        .chain([retained, cell(node.owner(wallet.key), None, vec![])])
        .collect();
    let tx = node.build(&[origin, wallet.funding()?], outputs, 3, programs.witness(&[(0, 0, 0)])?)?;
    let points = submit(node, programs, &tx, "claims-open-empty-authentic-vault")?;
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
    let supply = vault.supply.checked_add(amount).context("deposit exceeds amount range")?;
    let change = value(node, &funding)?.checked_sub(amount).context("deposit wallet funding")?;
    let mut outputs = programs.vault_cells(&vault.layout, &vault.asset, supply, vault.revision + 1)?.to_vec();
    outputs.extend([
        programs.ticket(node, vault, wallet.key, amount)?,
        token_cell(&programs.asset, node, &vault.asset, wallet.key, change)?,
        cell(node.owner(wallet.key), None, vec![]),
    ]);
    let inputs = [vault.points[0].clone(), vault.points[1].clone(), funding, wallet.funding()?];
    let tx = node.build(&inputs, outputs, 4, programs.witness(&[(0, 0, 0), (2, 0, 0)])?)?;
    let points = submit(node, programs, &tx, "claims-deposit-real-asset-and-mint")?;
    vault.continue_at(&points, supply);
    Ok(points)
}

fn observe_vault(node: &mut Backend, vault: &Position) -> Result<Vault> {
    let (_, data) = node.refresh(&vault.points[0])?;
    node.refresh(&vault.points[1])?;
    let supply = u128::from_le_bytes(data[64..80].try_into()?);
    let revision = u64::from_le_bytes(data[80..88].try_into()?);
    let assets = value(node, &vault.points[1])?;
    ensure!(revision == vault.revision && supply == vault.supply && supply == assets, "live claim vault diverges");
    Ok(Vault { claim: vault.layout.identity(), balances: VaultBalances { assets, claim_backing: supply, ..Default::default() } })
}

fn submit(node: &mut Backend, programs: &Programs, tx: &TransactionView, label: &str) -> Result<Vec<packed::OutPoint>> {
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, tx)?;
    let (signed, signing) = prepared.sign(&programs.all(), node)?;
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
    let pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
    BUDGET.check(&signed, dry.aggregate_cycles.max(pool.tx_pool_cycles))?;
    let submission = acceptance.submit_signed_protocol_bundle(&signed, &signing, &pool)?;
    node.complete_submitted(
        &signed,
        label,
        json!({"formal_bundle":prepared.report,"signing":signing,"signed_node_execution":dry,"tx_pool":pool,"submission":submission}),
    )
}
