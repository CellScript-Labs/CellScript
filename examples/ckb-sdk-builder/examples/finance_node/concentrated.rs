use super::{
    backend::{cell, copy_package, pin_environment, prefixed, Backend, Cell, Program},
    bundle,
    cell_index::{BlockRef, CellIndex, Filter},
    cell_index_rpc::sync_node_tip,
    concentrated_history::{read_concentrated_history, ConcentratedHistory, ConcentratedSample},
    concentrated_pool::{script_hash, PoolBalances, PoolKey, PositionOpening, SettlementDeployment, KEY_BYTES, STATE_BYTES},
    concentrated_position_fees::{PositionFeeCache, PositionFeeDeployment, PositionFeeQuote},
    concentrated_positions::{quote_donation, quote_principal, FeeAccount, FundingChange, TickRange, MAX_PRICE, MIN_PRICE},
    concentrated_range_settlement::{prepare_funding, PositionFunding},
    concentrated_swaps::{self as range, Amount, Direction, Request, Snapshot, Stop},
    concentrated_tick_history::{
        cache::{read_ticks_cached, CachedTickSnapshot},
        read_ticks, read_ticks_from_checkpoint, read_ticks_paginated, FundingReceiptContract, RangeReceiptContracts, ReplayLimits,
        TickCheckpoint, TickContracts, TickSnapshot,
    },
    concentrated_tick_index::{RangeLiquidityChange, Tick, TickIndex},
    pool_discovery::index_store,
    pool_history::{HistoryReplay, HistoryWindow, PoolHistoryError, PoolSource, MAX_REPLAY_BLOCKS},
    price_history::{HistoryError, MAX_OBSERVATIONS},
    price_history_cache::PriceHistoryRecovery,
    protocol::{deploy_and_fund, deploy_code, issue_asset, reserve_cell, token_cell, value, Wallet},
    CommitBudget,
};
use anyhow::{ensure, Context, Result};
use cellscript::{
    fixed_cell_builder::{fixed_cell_contracts, FixedCellContract},
    package::frozen_interface::EntrySelection,
    EntryWitnessArg as Arg,
};
use cellscript_ckb_adapter::{CkbSdkAcceptance, ProtocolBundleSignedTransactionEvidence};
use ckb_types::{bytes::Bytes, core::TransactionView, packed, prelude::*, H256};
use serde_json::{json, Value};
use std::{fs, path::Path, rc::Rc};

#[path = "mixed_pool_route.rs"]
mod mixed_pool_route;
#[path = "concentrated_multiple_positions.rs"]
mod multiple_positions;
pub(super) use mixed_pool_route::{run as run_mixed_pool_route, MixedRouteLane, ROUTE_CAMPAIGN_ORACLE};
#[path = "concentrated_position_migration.rs"]
mod position_migration;
pub(super) use position_migration::{run as run_position_migration, MigrationDispatch, MigrationLane, MIGRATION_CAMPAIGN_ORACLE};
#[path = "concentrated_funded_genesis.rs"]
mod funded_genesis;
#[path = "concentrated_position_intent.rs"]
mod position_intent;
#[path = "concentrated_price_observation.rs"]
mod price_observation;
#[path = "concentrated_range_recipe.rs"]
mod range_recipe;
#[path = "concentrated_range_settlement.rs"]
mod range_settlement;
pub(super) use funded_genesis::run as run_funded_genesis;
pub(super) use price_observation::run as run_price_observation;
#[path = "concentrated_extension.rs"]
mod extension;
#[path = "concentrated_extension_claims.rs"]
mod extension_claims;
#[path = "concentrated_fee_claims.rs"]
mod fee_claims;
#[path = "concentrated_fee_recipe.rs"]
mod fee_recipe;
#[path = "concentrated_fee_vault.rs"]
mod fee_vault;
#[path = "concentrated_governed_fees.rs"]
mod governed_fees;
pub(super) use governed_fees::{extension_campaign::ORACLE as EXTENSION_CAMPAIGN_ORACLE, run as run_governed_fees};
#[path = "concentrated_campaign.rs"]
mod campaign;
pub(super) use campaign::run as run_campaign;
#[path = "concentrated_claim_batch.rs"]
mod claim_batch;
#[path = "concentrated_multi_batch.rs"]
mod multi_batch;
#[path = "concentrated_ordered_batch.rs"]
mod ordered_batch;
#[path = "concentrated_swap_batch.rs"]
mod swap_batch;
#[path = "concentrated_swap_transcript.rs"]
mod swap_transcript;
#[path = "concentrated_two_owner.rs"]
mod two_owner;
#[path = "concentrated_wallet_recipe.rs"]
mod wallet_recipe;
pub(super) use claim_batch::run as run_claim_batch;
pub(super) use multi_batch::run as run_multi_batch;
pub(super) use ordered_batch::run as run_ordered_batch;
pub(super) use position_intent::run as run_position_intent;

const COLD_REPLAY: ReplayLimits = ReplayLimits { window_blocks: 4, max_windows: 128 };

enum TickRead<'a> {
    Cold,
    Checkpoint(&'a Path),
    Historical,
}

pub struct Programs {
    asset: Rc<Program>,
    reserve: Rc<Program>,
    state_lock: Rc<Program>,
    pool: Program,
    position: Program,
    swap: Rc<Program>,
    funding: Option<Rc<Program>>,
    claims: Option<Program>,
    fee_policy: Option<Program>,
    fee_vault: Option<Program>,
    extension: Option<extension::Deployment>,
}

#[derive(Default)]
struct DeploymentSelection<'a> {
    action: Option<&'a str>,
    fee_claims: bool,
    extension_child: bool,
    funded_genesis: bool,
}

impl Programs {
    pub fn compile(node: &Backend, root: &Path, cellc: &Path, unified: bool) -> Result<Self> {
        Self::compile_with_swap_entry(node, root, cellc, unified, None, false, false)
    }

    pub fn compile_with_swap_entry(
        node: &Backend,
        root: &Path,
        cellc: &Path,
        unified: bool,
        swap_entry: Option<&str>,
        fee_claims: bool,
        extension_child: bool,
    ) -> Result<Self> {
        Self::compile_profile(
            node,
            root,
            cellc,
            unified,
            DeploymentSelection { action: swap_entry, fee_claims, extension_child, funded_genesis: false },
        )
    }

    pub(super) fn compile_funded_genesis(node: &Backend, root: &Path, cellc: &Path) -> Result<Self> {
        Self::compile_profile(node, root, cellc, false, DeploymentSelection { funded_genesis: true, ..Default::default() })
    }

    fn compile_profile(node: &Backend, root: &Path, cellc: &Path, unified: bool, selection: DeploymentSelection<'_>) -> Result<Self> {
        let packages = node.run_dir.join("packages");
        let finance = packages.join("finance");
        copy_package(&root.join("examples/finance"), &finance)?;
        copy_package(&root.join("examples/finance_math"), &packages.join("finance_math"))?;
        Self::compile_deployment_with_swap(node, &finance, cellc, unified, None, None, selection)
    }

    fn compile_deployment(
        node: &Backend,
        finance: &Path,
        cellc: &Path,
        unified: bool,
        migration_entry: Option<(&str, MigrationDispatch)>,
        shared: Option<&Self>,
    ) -> Result<Self> {
        Self::compile_deployment_with_swap(node, finance, cellc, unified, migration_entry, shared, DeploymentSelection::default())
    }

    fn compile_deployment_with_swap(
        node: &Backend,
        finance: &Path,
        cellc: &Path,
        unified: bool,
        migration_entry: Option<(&str, MigrationDispatch)>,
        shared: Option<&Self>,
        selection: DeploymentSelection<'_>,
    ) -> Result<Self> {
        let swap_entry = selection.action;
        let ordered_positions = matches!(swap_entry, Some("verify_multi_position_batch" | "verify_multi_position_batch_replay"));
        let artifacts = node.run_dir.join("artifacts");
        let position_package = if migration_entry.is_some() { "concentrated-migration-position" } else { "concentrated-position" };
        // A package compiled as an entry can also be a dependency of
        // another entry. Fix all entry manifests before locking either.
        for name in ["asset", "reserve", "concentrated-state-lock", position_package, "concentrated-swap", "concentrated-pool"] {
            pin_environment(&finance.join(name), &node.chain, &node.genesis)?;
        }
        let compile = |name, action| Program::compile(&finance.join(name), name, action, cellc, node, &artifacts);
        let mut claims = None;
        let mut fee_vault = None;
        let mut extension = None;
        let fee_policy = if let Some(
            entry @ ("verify_governed"
            | "verify_treasury"
            | "verify_treasury_claims"
            | "verify_external_treasury"
            | "verify_treasury_extension"
            | "verify_claim_extension"
            | "verify_extension_pair"
            | "verify_mixed_extension_pair"),
        ) = swap_entry
        {
            let policy_entry = if entry == "verify_governed" { "verify" } else { "verify_treasury" };
            Some(Program::compile_entry(
                &finance.join("concentrated-fee-policy"),
                "concentrated-fee-policy",
                EntrySelection::Action(policy_entry.into()),
                cellc,
                node,
                &artifacts,
            )?)
        } else {
            None
        };
        let (asset, reserve, state_lock, swap, funding) = if let Some(shared) = shared {
            (shared.asset.clone(), shared.reserve.clone(), shared.state_lock.clone(), shared.swap.clone(), shared.funding.clone())
        } else {
            let asset = Rc::new(compile("asset", true)?);
            let reserve = Rc::new(compile("reserve", false)?);
            let state_lock = Rc::new(compile("concentrated-state-lock", false)?);
            let swap_entry = swap_entry.unwrap_or(if unified { "verify_unified" } else { "verify" });
            let claim_extension = matches!(swap_entry, "verify_claim_extension" | "verify_mixed_extension_pair");
            let extension_shape = match swap_entry {
                "verify_mixed_extension_pair" => extension::SettlementShape::MixedPair,
                "verify_extension_pair" => extension::SettlementShape::WalletPair,
                _ => extension::SettlementShape::Single,
            };
            let pin_policy = |fee_claim: Option<&Program>| -> Result<()> {
                if let Some(policy) = &fee_policy {
                    let mut bindings = String::from("module finance_concentrated_fee_deployment;\n");
                    for (name, program) in [("fee_policy_code_hash", Some(policy)), ("fee_claim_code_hash", fee_claim)] {
                        let digest = program.map_or([0; 32], |program| ckb_hash::blake2b_256(program.code()));
                        let literal = digest.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
                        bindings.push_str(&format!("public fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
                    }
                    fs::write(finance.join("concentrated-fee-deployment/src/lib.cell"), bindings)?;
                }
                Ok(())
            };
            if claim_extension {
                pin_policy(None)?;
                extension = Some(extension::Deployment::compile(node, finance, cellc, selection.extension_child, extension_shape)?);
            }
            let multi_claim =
                ordered_positions || matches!(swap_entry, "verify_multi_claim_batch" | "verify_multi_claim_batch_replay");
            if swap_entry == "verify_claim_funding" || selection.fee_claims || claim_extension || multi_claim {
                super::backed_claims::pin_claim_deployment(finance, node, &asset, &reserve, &state_lock, None)?;
                let claim = Program::compile_entry(
                    &finance.join("claims"),
                    "claims",
                    EntrySelection::Action(
                        if selection.fee_claims {
                            "verify_reserve_deposit"
                        } else if multi_claim {
                            "verify_range_batch"
                        } else if swap_entry == "verify_mixed_extension_pair" {
                            "verify_range_extension_pair"
                        } else if claim_extension {
                            "verify_range_extension"
                        } else {
                            "verify_range"
                        }
                        .into(),
                    ),
                    cellc,
                    node,
                    &artifacts,
                )?;
                let hash = ckb_hash::blake2b_256(claim.code());
                let literal = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
                fs::write(finance.join("concentrated-claim-deployment/src/lib.cell"),
                    format!("module finance_concentrated_claim_deployment;\npublic fn range_claim_code_hash() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"))?;
                claims = Some(claim);
            }
            if !claim_extension {
                pin_policy(claims.as_ref())?;
            }
            if swap_entry == "verify_external_treasury" {
                let vault_entry = if selection.fee_claims { "verify_with_claims" } else { "verify" };
                let vault = Program::compile_entry(
                    &finance.join("concentrated-fee-vault"),
                    "concentrated-fee-vault",
                    EntrySelection::Action(vault_entry.into()),
                    cellc,
                    node,
                    &artifacts,
                )?;
                let literal = ckb_hash::blake2b_256(vault.code()).iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
                fs::write(
                    finance.join("concentrated-vault-deployment/src/lib.cell"),
                    format!("module finance_concentrated_vault_deployment;\npublic fn protocol_vault_code_hash() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"),
                )?;
                fee_vault = Some(vault);
            }
            if matches!(swap_entry, "verify_treasury_extension" | "verify_extension_pair") {
                extension = Some(extension::Deployment::compile(node, finance, cellc, selection.extension_child, extension_shape)?);
            }
            let swap = Rc::new(Program::compile_entry(
                &finance.join("concentrated-swap"),
                "concentrated-swap",
                EntrySelection::Action(swap_entry.into()),
                cellc,
                node,
                &artifacts,
            )?);
            let funding = (!unified && fee_policy.is_none())
                .then(|| {
                    Program::compile_entry(
                        &finance.join("concentrated-swap"),
                        "concentrated-range-funding",
                        EntrySelection::Action("verify_funding".into()),
                        cellc,
                        node,
                        &artifacts,
                    )
                    .map(Rc::new)
                })
                .transpose()?;
            (asset, reserve, state_lock, swap, funding)
        };
        let position = match migration_entry {
            Some((entry, dispatch)) => Program::compile_entry(
                &finance.join(position_package),
                &format!("concentrated-migration-{entry}-position"),
                dispatch.selection(entry),
                cellc,
                node,
                &artifacts,
            )?,
            None if selection.funded_genesis => Program::compile_entry(
                &finance.join(position_package),
                "concentrated-position",
                EntrySelection::Action("verify_with_funded_genesis".into()),
                cellc,
                node,
                &artifacts,
            )?,
            None if ordered_positions => Program::compile_entry(
                &finance.join(position_package),
                "concentrated-position",
                EntrySelection::Action("verify_ordered".into()),
                cellc,
                node,
                &artifacts,
            )?,
            None => compile(position_package, true)?,
        };
        let position_bytes = if migration_entry.is_some() {
            160 * 1024
        } else if ordered_positions || selection.funded_genesis {
            108 * 1024
        } else {
            104 * 1024
        };
        ensure!(position.code().len() <= position_bytes, "concentrated position exceeds its ELF budget");
        let mut bindings = String::from("module finance_concentrated_deployment;\n");
        for (name, hash) in [
            ("asset_code_hash", ckb_hash::blake2b_256(asset.code())),
            ("reserve_code_hash", ckb_hash::blake2b_256(reserve.code())),
            ("state_lock_code_hash", ckb_hash::blake2b_256(state_lock.code())),
            ("position_code_hash", ckb_hash::blake2b_256(position.code())),
            ("swap_code_hash", ckb_hash::blake2b_256(swap.code())),
            ("funding_code_hash", ckb_hash::blake2b_256(funding.as_ref().unwrap_or(&swap).code())),
            ("network_domain", node.network_domain),
        ] {
            let literal = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
            bindings.push_str(&format!("public fn {name}() -> Hash {{ return Hash::from_bytes(b\"{literal}\"); }}\n"));
        }
        fs::write(finance.join("concentrated-deployment/src/lib.cell"), bindings)?;
        let pool_name =
            migration_entry.map_or_else(|| "concentrated-pool".into(), |(entry, _)| format!("concentrated-migration-{entry}-pool"));
        let pool_entry = match swap_entry {
            Some("verify_treasury_claims") => "verify_treasury",
            Some("verify_claim_extension" | "verify_extension_pair" | "verify_mixed_extension_pair") => "verify_treasury_extension",
            Some(entry) if fee_policy.is_some() => entry,
            _ if selection.funded_genesis => "verify_with_funded_genesis",
            _ => "verify",
        };
        let pool = Program::compile_entry(
            &finance.join("concentrated-pool"),
            &pool_name,
            EntrySelection::Action(pool_entry.into()),
            cellc,
            node,
            &artifacts,
        )?;
        let pool_bytes = if selection.funded_genesis { 140 * 1024 } else { 128 * 1024 };
        ensure!(pool.code().len() <= pool_bytes, "concentrated pool exceeds its ELF budget");
        Ok(Self { asset, reserve, state_lock, pool, position, swap, funding, claims, fee_policy, fee_vault, extension })
    }

    pub fn all(&self) -> Vec<&Program> {
        let extension = self.extension.as_ref();
        extension
            .and_then(|deployment| deployment.child.as_ref())
            .into_iter()
            .chain([
                self.asset.as_ref(),
                self.reserve.as_ref(),
                self.state_lock.as_ref(),
                &self.pool,
                &self.position,
                self.swap.as_ref(),
            ])
            .chain(self.funding.as_deref())
            .chain(self.claims.as_ref())
            .chain(self.fee_policy.as_ref())
            .chain(self.fee_vault.as_ref())
            .chain(extension.map(|deployment| &deployment.vault))
            .collect()
    }

    fn settlement(&self) -> SettlementDeployment {
        SettlementDeployment::new(self.deployment_codes())
    }

    fn deployment_codes(&self) -> [[u8; 32]; 6] {
        [
            self.asset.code(),
            self.reserve.code(),
            self.state_lock.code(),
            self.position.code(),
            self.funding.as_ref().unwrap_or(&self.swap).code(),
            self.swap.code(),
        ]
        .map(ckb_hash::blake2b_256)
    }

    fn outputs(&self, key: &PoolKey, identity: &packed::Script, revision: u64, surplus: [u128; 2]) -> Result<Vec<Cell>> {
        let lock = self.state_lock.script(identity.calc_script_hash().as_slice());
        let data = self.pool.data("PoolState", &key.idle_state_fields(revision, surplus))?;
        ensure!(data.len() == STATE_BYTES && data[..KEY_BYTES] == key.bytes(), "pool key differs from generated state encoding");
        Ok(vec![
            cell(lock.clone(), Some(identity.clone()), data),
            reserve_cell(&self.reserve, &key.assets[0], identity, &lock, surplus[0])?,
            reserve_cell(&self.reserve, &key.assets[1], identity, &lock, surplus[1])?,
        ])
    }
}

struct Pool {
    key: PoolKey,
    identity: packed::Script,
    state: packed::OutPoint,
    creation_block: BlockRef,
    assets: [packed::OutPoint; 2],
}

pub fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let funding = [29, 7, 4, 2];
    let keys: [u8; 4] = node.key_labels.as_slice().try_into().context("expected four fixture issuers")?;
    let [mut first, mut first_issuer, mut second, mut second_issuer] =
        deploy_and_fund(node, &programs.all()[..6], std::array::from_fn(|index| (keys[index], funding[index])))?;
    if let Some(funding) = &programs.funding {
        deploy_code(node, &[funding], "concentrated-range-funding-code-deployment")?;
    }

    let first_pool = genesis(node, programs, &mut first, &mut first_issuer, 0, 30, 60)?;
    let second_pool = genesis(node, programs, &mut second, &mut second_issuer, 1, 9, 10)?;
    ensure!(
        first_pool.identity != second_pool.identity && first_pool.identity.code_hash() == second_pool.identity.code_hash(),
        "pool identities must differ while sharing the deployed code"
    );
    ensure!(
        first_pool.key.assets.iter().all(|asset| !second_pool.key.assets.contains(asset)),
        "the pools must use distinct asset pairs"
    );
    let first_donation = donation(node, programs, &first_pool, &mut first, [50, 20])?;
    let second_donation = donation(node, programs, &second_pool, &mut second, [51, 20])?;
    ensure!(
        !first_donation.input_pts_iter().any(|point| second_donation.input_pts_iter().any(|other| point == other)),
        "donations unexpectedly share an input"
    );
    let state_contract = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing PoolState layout")?;
    let donations = [submit(node, programs, &first_donation)?, submit(node, programs, &second_donation)?];
    let ([first_outputs, second_outputs], histories) =
        observe_donations(node, programs, [&first_pool, &second_pool], &state_contract, donations)?;

    let filters = [&first_pool, &second_pool].map(|pool| Filter::TypeHash(script_hash(&pool.identity)));
    let mut index = CellIndex::new(node.network_domain, filters.to_vec(), 64).map_err(|error| anyhow::anyhow!("{error:?}"))?;
    let tip = sync_node_tip(&mut index, &node.rpc, 4096).map_err(|error| anyhow::anyhow!("{error:?}"))?;
    ensure!(index.cells().count() == 2, "index should track two live states");
    let mut pools = Vec::new();
    for (pool, outputs, reserves) in [(&first_pool, &first_outputs, [50, 20]), (&second_pool, &second_outputs, [51, 20])] {
        let indexed = index.get(&outputs[0]).context("pool successor missing from block index")?;
        ensure!(index.get(&pool.state).is_none(), "spent pool predecessor still appears live");
        let (state, data) = node.refresh(&outputs[0])?;
        ensure!(indexed.output == state && indexed.data == data, "indexed state differs from the live Cell RPC");
        let observed = pool
            .key
            .inspect_candidate(node.network_domain, &pool.identity, &programs.state_lock.script(&[]).code_hash(), &state, &data)
            .context("live pool state does not match the canonical profile")?;
        ensure!(
            observed.revision == 1 && observed.occupied_shannons == 64_200_000_000 && observed.fee_growth_q64 == [0; 2],
            "unexpected pool revision, capacity or fee growth"
        );
        let fields = state_contract.decode_fields(&data)?;
        let root = (*fields.get("tick_root").context("missing tick root")?).try_into()?;
        let pivot = u64::from_le_bytes((*fields.get("tick_index").context("missing tick index")?).try_into()?);
        let wide = |name| -> Result<u128> {
            let bytes = *fields.get(name).with_context(|| format!("missing pool state field {name}"))?;
            Ok(u128::from_le_bytes(bytes.try_into()?))
        };
        let price = wide("sqrt_price")?;
        let liquidity = wide("active_liquidity")?;
        let principal = [wide("principal_a")?, wide("principal_b")?];
        let fee_inventory = [wide("position_fees_a")?, wide("position_fees_b")?];
        let growth = [wide("fee_growth_a")?, wide("fee_growth_b")?];
        ensure!(growth == observed.fee_growth_q64, "fee-growth codec differs from the committed envelope");
        let type_hash = script_hash(&pool.identity);
        ensure!(
            liquidity == 0 && principal == [0; 2] && fee_inventory == [0; 2] && range::price_at_tick(pivot) == Some(price),
            "unexpected admitted idle pool price, liquidity or balances"
        );
        let ticks = TickIndex::reconstruct(type_hash, root, []).map_err(|error| anyhow::anyhow!("live tick root: {error:?}"))?;
        let snapshot = Snapshot { price, liquidity: liquidity.try_into()?, principal, fee_inventory, growth };
        let observation = inspect_idle_ticks(&ticks, pivot, snapshot, observed.fee_bps)?;
        for (asset_index, amount) in reserves.into_iter().enumerate() {
            let point = &outputs[asset_index + 1];
            let actual = node.refresh(point)?;
            let expected = reserve_cell(&programs.reserve, &pool.key.assets[asset_index], &pool.identity, &state.lock(), amount)?;
            ensure!(actual == expected, "continuing reserve differs from the canonical output");
            ensure!(value(node, &outputs[asset_index + 3])? + amount == 1_000_000, "asset balance changed");
        }
        pools.push(json!({"type_hash":prefixed(&type_hash), "state_out_point":prefixed(outputs[0].as_slice()),
            "asset_type_hashes":pool.key.assets.each_ref().map(|asset| prefixed(&script_hash(asset))),
            "block_hash":prefixed(&indexed.created_in.hash), "block_height":indexed.created_in.height,
            "fee_bps":observed.fee_bps,"tick_spacing":observed.tick_spacing,"revision":observed.revision,
            "occupied_state_shannons":observed.occupied_shannons,"idle_reserves":reserves,
            "tick_root":prefixed(&root),"tick_index":pivot,"sqrt_price_q32":price,"active_liquidity":liquidity,
            "fee_growth_q64":growth.map(|value| value.to_string()),
            "tick_observation":observation}));
    }
    let (opening, active) =
        open_and_donate(node, programs, &first_pool, &mut first, &mut first_issuer, &first_outputs, &state_contract)?;
    let batch_key = PoolKey { fee: 90, ..first_pool.key.clone() };
    let batch_pool = genesis_from_assets(
        node,
        programs,
        &mut first,
        0,
        batch_key,
        active.funding_cells.clone(),
        "concentrated-batch-second-pool-genesis",
    )?;
    let batch_seed = [
        batch_pool.state.clone(),
        packed::OutPoint::new(batch_pool.state.tx_hash(), 1),
        packed::OutPoint::new(batch_pool.state.tx_hash(), 2),
        batch_pool.assets[0].clone(),
        batch_pool.assets[1].clone(),
    ];
    let other = open_position(
        node,
        programs,
        &batch_pool,
        &mut first,
        &batch_seed,
        &state_contract,
        "concentrated-batch-second-pool-funding",
    )?;
    let batch = swap_batch::run(
        node,
        programs,
        [&mut first, &mut second, &mut first_issuer],
        [(&first_pool, &active), (&batch_pool, &other)],
    )?;
    let active_history = observe_active_prices(node, programs, &batch_pool, &state_contract)?;
    Ok(json!({"pools":pools,"shared_pool_elf_bytes":programs.pool.code().len(),"index_tip_hash":prefixed(&tip.hash),
        "donation_inputs_disjoint":true,"both_donations_submitted_before_mining":true,
        "price_history":histories,"active_price_history":active_history,"first_position":opening,"swap_batch":batch}))
}

fn pool_cells(programs: &Programs, pool: &Pool, balances: PoolBalances) -> Result<Vec<Cell>> {
    pool_state_cells(programs, &pool.key, &pool.identity, balances)
}

fn pool_state_cells(programs: &Programs, key: &PoolKey, identity: &packed::Script, balances: PoolBalances) -> Result<Vec<Cell>> {
    let lock = programs.state_lock.script(identity.calc_script_hash().as_slice());
    let mut outputs = vec![cell(lock.clone(), Some(identity.clone()), programs.pool.data("PoolState", &key.state_fields(balances))?)];
    for index in 0..2 {
        let amount = balances.reserve_amount(index).context("concentrated reserve balance overflow")?;
        outputs.push(reserve_cell(&programs.reserve, &key.assets[index], identity, &lock, amount)?);
    }
    Ok(outputs)
}

fn open_position(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &mut Wallet,
    idle: &[packed::OutPoint],
    layout: &FixedCellContract,
    label: &str,
) -> Result<LivePosition> {
    let (_, idle_data) = node.refresh(&idle[0])?;
    let fields = layout.decode_fields(&idle_data)?;
    let wide = |field| -> Result<u128> {
        let value = *fields.get(field).with_context(|| format!("missing pool state field {field}"))?;
        Ok(u128::from_le_bytes(value.try_into()?))
    };
    let root: [u8; 32] = (*fields.get("tick_root").context("missing idle tick root")?).try_into()?;
    let tick = u64::from_le_bytes((*fields.get("tick_index").context("missing current tick")?).try_into()?);
    let revision = u64::from_le_bytes((*fields.get("revision").context("missing pool revision")?).try_into()?);
    let price = wide("sqrt_price")?;
    let full_pool = script_hash(&pool.identity);
    let boundaries = [tick - pool.key.spacing, tick + pool.key.spacing];
    let range = TickRange::new(boundaries[0], boundaries[1], pool.key.spacing).context("invalid first range")?;
    let liquidity = 7_000;
    let change = TickIndex::reconstruct(full_pool, root, [])
        .map_err(|error| anyhow::anyhow!("opening predecessor root: {error:?}"))?
        .range_liquidity_update(RangeLiquidityChange {
            range,
            current: tick,
            amount: liquidity,
            funding: FundingChange::Add,
            active_before: 0,
            growth: [0; 2],
        })
        .context("could not derive both funded tick leaves")?;
    let principal = quote_principal(
        [
            range::price_at_tick(boundaries[0]).context("lower tick price")?,
            range::price_at_tick(boundaries[1]).context("upper tick price")?,
        ],
        price,
        liquidity,
        FundingChange::Add,
    )
    .context("could not quote first range funding")?
    .map(u128::from);
    let prior_growth = [wide("fee_growth_a")?, wide("fee_growth_b")?];
    let balances = PoolBalances {
        price,
        tick,
        liquidity,
        root: change.next_root,
        principal,
        position_fees: [0; 2],
        protocol_fees: [0; 2],
        growth: prior_growth,
        surplus: [wide("idle_surplus_a")?, wide("idle_surplus_b")?],
        revision: revision + 1,
    };
    let owner = node.owner(wallet.key);
    let position = PositionOpening { pool: full_pool, owner: script_hash(&owner), boundaries, liquidity };
    let position_type = position.script(programs.position.script(&[]).code_hash(), &idle[0]);
    let position_data = programs.position.data("PositionState", &position.fields())?;
    let mut outputs = pool_cells(programs, pool, balances)?;
    outputs.push(cell(owner.clone(), Some(position_type.clone()), position_data.clone()));
    for index in 0..2 {
        let remaining = value(node, &idle[index + 3])?.checked_sub(principal[index]).context("wallet cannot fund its first range")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[index], wallet.key, remaining)?);
    }
    outputs.push(cell(owner.clone(), None, vec![]));
    let mut inputs = idle[..5].to_vec();
    inputs.push(wallet.funding()?);
    let coords = [Arg::U64(0), Arg::U64(0)];
    let ordinary_opening = matches!(programs.position.entry.as_str(), "verify" | "verify_ordered" | "verify_with_funded_genesis");
    let open = node.build(
        &inputs,
        outputs,
        6,
        vec![
            programs.pool.witness(&coords)?,
            packed::WitnessArgs::default(),
            packed::WitnessArgs::default(),
            if ordinary_opening {
                programs.position.witness(&coords)?
            } else {
                position_migration::position_witness(&programs.position, &position_type, None)?
            },
        ],
    )?;
    let (open, admission) =
        if ordinary_opening { submit(node, programs, &open)? } else { submit_with_limits(node, programs, &open, 4096, 1024)? };
    let opened = node.complete_submitted(&open, label, admission)?;
    let (issued, issued_data) = node.refresh(&opened[3])?;
    ensure!(
        issued.type_().to_opt().as_ref() == Some(&position_type)
            && issued.lock() == owner
            && issued_data.as_ref() == position_data.as_slice(),
        "position differs from the signed opening"
    );

    Ok(LivePosition {
        position,
        script: position_type,
        account: FeeAccount::default(),
        balances,
        ticks: [change.lower.after, change.upper.after],
        cells: opened[..4].to_vec(),
        funding_cells: [opened[4].clone(), opened[5].clone()],
    })
}

fn open_and_donate(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &mut Wallet,
    peer: &mut Wallet,
    idle: &[packed::OutPoint],
    layout: &FixedCellContract,
) -> Result<(Value, LivePosition)> {
    let LivePosition { position, script: position_type, balances, ticks, cells: opened, funding_cells, .. } =
        open_position(node, programs, pool, wallet, idle, layout, "concentrated-first-funded-position")?;
    let (issued, issued_data) = node.refresh(&opened[3])?;
    let owner = node.owner(wallet.key);
    let boundaries = position.boundaries;
    let full_pool = position.pool;
    let liquidity = position.liquidity;
    let prior_growth = balances.growth;
    let principal = balances.principal;
    let tick = balances.tick;
    let range = TickRange::new(boundaries[0], boundaries[1], pool.key.spacing).context("invalid first range")?;
    let coords = [Arg::U64(0), Arg::U64(0)];

    let amounts = [61, 31];
    let quote = quote_donation(prior_growth, liquidity, amounts).context("could not quote the active donation")?;
    let donated = PoolBalances {
        position_fees: quote.position_inventory.map(u128::from),
        growth: quote.growth,
        revision: balances.revision + 1,
        ..balances
    };
    let mut outputs = pool_cells(programs, pool, donated)?;
    for index in 0..2 {
        let remaining =
            value(node, &funding_cells[index])?.checked_sub(u128::from(amounts[index])).context("wallet cannot fund donation")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[index], wallet.key, remaining)?);
    }
    outputs.push(cell(owner.clone(), None, vec![]));
    let inputs = [
        opened[0].clone(),
        opened[1].clone(),
        opened[2].clone(),
        funding_cells[0].clone(),
        funding_cells[1].clone(),
        wallet.funding()?,
    ];
    let donation = node.build(&inputs, outputs, 5, vec![programs.pool.witness(&coords)?])?;
    let (donation, admission) = submit(node, programs, &donation)?;
    let successor = node.complete_submitted(&donation, "concentrated-active-donation-after-opening", admission)?;
    let (output, data) = node.refresh(&successor[0])?;
    let observed = pool
        .key
        .inspect_candidate(node.network_domain, &pool.identity, &programs.state_lock.script(&[]).code_hash(), &output, &data)
        .context("active successor differs from the canonical profile")?;
    ensure!(observed.fee_growth_q64 == quote.growth && observed.revision == donated.revision, "wrong live growth or revision");
    let expected = pool_cells(programs, pool, donated)?;
    for (point, cell) in successor.iter().zip(expected) {
        ensure!(node.refresh(point)? == cell, "active state or custody reserve differs from the funded successor");
    }
    let (unchanged, archived_data) = node.refresh(&opened[3])?;
    ensure!(unchanged == issued && archived_data == issued_data, "donation changed the position");
    let index = TickIndex::reconstruct(full_pool, donated.root, [(boundaries[0], ticks[0]), (boundaries[1], ticks[1])])
        .map_err(|error| anyhow::anyhow!("settlement predecessor root: {error:?}"))?;
    let proof = index.position_fee_proof(range);
    let inside = range
        .inside_growth(tick, donated.growth, ticks[0].growth_outside, ticks[1].growth_outside)
        .context("could not calculate authenticated inside growth")?;
    let (payout, fee_account) =
        FeeAccount::default().accrue(liquidity, inside, donated.growth).context("could not accrue position fees")?.quote_collection();
    let settled = PoolBalances {
        position_fees: [donated.position_fees[0] - payout[0], donated.position_fees[1] - payout[1]],
        revision: donated.revision + 1,
        ..donated
    };
    let mut outputs = pool_cells(programs, pool, settled)?;
    let position_data = programs.position.data("PositionState", &position.fields_with_fees(fee_account))?;
    outputs.push(cell(owner.clone(), Some(position_type.clone()), position_data));
    for (asset, amount) in payout.into_iter().enumerate() {
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, amount)?);
    }
    let expected = outputs.clone();
    outputs.push(cell(owner, None, vec![]));
    let inputs = [successor[0].clone(), successor[1].clone(), successor[2].clone(), opened[3].clone(), wallet.funding()?];
    let witness = programs.pool.witness(&coords)?.as_builder().output_type(Some(Bytes::copy_from_slice(&proof)).pack()).build();
    let collect = node.build(
        &inputs,
        outputs,
        expected.len(),
        vec![witness, packed::WitnessArgs::default(), packed::WitnessArgs::default(), programs.position.witness(&coords)?],
    )?;
    let (collect, admission) = submit_with_limits(node, programs, &collect, 4352, 1280)?;
    let collected = node.complete_submitted(&collect, "concentrated-position-fee-collection", admission)?;
    for (point, expected) in collected.iter().zip(expected) {
        ensure!(node.refresh(point)? == expected, "settlement output differs from the signed claim");
    }
    let mut live = LivePosition {
        position,
        script: position_type.clone(),
        account: fee_account,
        balances: settled,
        ticks,
        cells: collected[..4].to_vec(),
        funding_cells: [successor[3].clone(), successor[4].clone()],
    };
    let mut funding_results = Vec::new();
    for (label, direction, delta) in [
        ("concentrated-position-increase", FundingChange::Add, 2_000),
        ("concentrated-position-decrease", FundingChange::Remove, 3_000),
        ("concentrated-position-full-withdrawal", FundingChange::Remove, 6_000),
        ("concentrated-position-reopen", FundingChange::Add, 4_000),
    ] {
        funding_results.push(live.fund(node, programs, pool, wallet, (direction, delta), label)?);
    }
    let shared = multiple_positions::observe(node, programs, pool, &mut live, wallet, peer)?;
    Ok((
        json!({
            "position_type":prefixed(&script_hash(&position_type)),
            "position_out_point":prefixed(opened[3].as_slice()),
            "pool_after_open":prefixed(opened[0].as_slice()),
            "pool_after_donation":prefixed(successor[0].as_slice()),
            "liquidity":liquidity, "ticks":boundaries, "tick_root":prefixed(&donated.root),
            "principal":principal, "donated":amounts, "fee_growth_q64":quote.growth.map(|value| value.to_string()),
            "collection":{"pool_out_point":prefixed(collected[0].as_slice()), "position_out_point":prefixed(collected[3].as_slice()),
                "amounts":payout, "remaining_position_inventory":settled.position_fees, "fractional_q64":fee_account.fraction,
                "proof_bytes":proof.len()},
            "funding":funding_results,
            "shared_range":shared,
        }),
        live,
    ))
}

struct LivePosition {
    position: PositionOpening,
    script: packed::Script,
    account: FeeAccount,
    balances: PoolBalances,
    ticks: [Tick; 2],
    cells: Vec<packed::OutPoint>,
    funding_cells: [packed::OutPoint; 2],
}

impl LivePosition {
    fn fund(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        pool: &Pool,
        wallet: &mut Wallet,
        (direction, delta): (FundingChange, u64),
        label: &str,
    ) -> Result<Value> {
        let adding = direction == FundingChange::Add;
        let balances = self.balances;
        let index = TickIndex::reconstruct(
            self.position.pool,
            balances.root,
            self.position.boundaries.into_iter().zip(self.ticks).filter(|(_, tick)| tick.gross != 0),
        )
        .map_err(|error| anyhow::anyhow!("funding predecessor root: {error:?}"))?;
        let opening = PositionFunding { opening: self.position, account: self.account };
        let funding = prepare_funding(pool.key.spacing, balances, &index, opening, direction, delta)
            .context("position funding quote does not match the authenticated pool state")?;
        let update = funding.update;
        let next_ticks = [update.lower.after, update.upper.after];
        let principal = funding.principal;
        let next = PoolBalances { revision: balances.revision.checked_add(1).context("revision overflow")?, ..funding.balances };
        let PositionFunding { opening: position, account } = funding.position;
        let liquidity = position.liquidity;
        let mut inputs = self.cells.clone();
        if adding {
            inputs.extend(self.funding_cells.iter().cloned());
        }
        inputs.push(wallet.funding()?);
        let owner = node.owner(wallet.key);
        let mut outputs = pool_cells(programs, pool, next)?;
        let position_data = programs.position.data("PositionState", &position.fields_with_fees(account))?;
        outputs.push(cell(owner.clone(), Some(self.script.clone()), position_data));
        for (asset, funded) in principal.into_iter().enumerate() {
            let amount = if adding {
                value(node, &self.funding_cells[asset])?.checked_sub(funded).context("wallet principal funding")?
            } else {
                funded
            };
            outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], wallet.key, amount)?);
        }
        let expected = outputs.clone();
        outputs.push(cell(owner, None, vec![]));
        let proof = update.position_funding_proof();
        let coordinates = [Arg::U64(0), Arg::U64(0)];
        let witness =
            programs.pool.witness(&coordinates)?.as_builder().output_type(Some(Bytes::copy_from_slice(&proof)).pack()).build();
        let transaction = node.build(
            &inputs,
            outputs,
            expected.len(),
            vec![witness, packed::WitnessArgs::default(), packed::WitnessArgs::default(), programs.position.witness(&coordinates)?],
        )?;
        let (signed, admission) = submit_with_limits(node, programs, &transaction, 4608, 1536)?;
        let next_cells = node.complete_submitted(&signed, label, admission)?;
        for (point, expected) in next_cells.iter().zip(expected) {
            ensure!(node.refresh(point)? == expected, "funding output differs from the SDK result");
        }
        if adding {
            self.funding_cells = [next_cells[4].clone(), next_cells[5].clone()];
        }
        self.cells = next_cells[..4].to_vec();
        self.balances = next;
        self.position = position;
        self.account = account;
        self.ticks = next_ticks;
        Ok(json!({"case":label, "liquidity":liquidity, "principal_delta":principal, "reserve_principal":next.principal,
            "root":prefixed(&next.root), "pool_out_point":prefixed(self.cells[0].as_slice()),
            "position_out_point":prefixed(self.cells[3].as_slice()), "proof_bytes":proof.len()}))
    }
}

fn observe_donations(
    node: &mut Backend,
    programs: &Programs,
    pools: [&Pool; 2],
    layout: &FixedCellContract,
    donations: [(TransactionView, Value); 2],
) -> Result<([Vec<packed::OutPoint>; 2], Value)> {
    let sources = pools.map(|pool| PoolSource {
        network: node.network_domain,
        pool_type: pool.identity.clone(),
        state_lock: programs.state_lock.script(&script_hash(&pool.identity)),
        creation: pool.state.clone(),
        creation_block: pool.creation_block,
    });
    let observe = |node: &Backend, tip| -> Result<[(ConcentratedHistory, PriceHistoryRecovery); 2]> {
        let store = crate::history_observation::price_store(node)?;
        let request = HistoryReplay { tip, retention: MAX_OBSERVATIONS, fetch_limit: MAX_REPLAY_BLOCKS as u64 };
        let histories = sources
            .each_ref()
            .into_iter()
            .zip(pools)
            .map(|(source, pool)| store.read_concentrated(source, &pool.key, layout, request, &node.rpc))
            .collect::<Result<Vec<_>, _>>()?;
        histories.try_into().map_err(|_| anyhow::anyhow!("expected two pool histories"))
    };
    let rollback_to = current_tip(node)?;
    let seeded = observe(node, rollback_to)?;
    let live_before = node.live.clone();
    let [(first_signed, first_admission), (second_signed, second_admission)] = donations;
    let first_outputs = node.complete_submitted(&first_signed, "concentrated-first-idle-donation", first_admission)?;
    let second_outputs = node.complete_submitted(&second_signed, "concentrated-second-idle-donation", second_admission)?;
    let initial_tip = current_tip(node)?;
    let initial = observe(node, initial_tip)?;
    node.node.rpc("truncate", vec![json!(prefixed(&rollback_to.hash))])?;
    let rewound_tip = current_tip(node)?;
    ensure!(rewound_tip == rollback_to, "node restored a different tip");
    ensure!(node.rpc.get_block_median_time(H256::from(initial_tip.hash))?.is_none(), "replaced tip still has a canonical node median");
    let rewound = observe(node, rewound_tip)?;
    node.live = live_before;
    node.node.rpc("generate_block", vec![])?;
    node.node.wait_tx_pool_tip("concentrated donation reinclusion")?;
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    acceptance.send_transaction(&first_signed)?;
    acceptance.send_transaction(&second_signed)?;
    let again = json!({"test_driver_action":"rebroadcast identical signed bytes after a test-chain reorganization"});
    let first_replacement = node.complete_submitted(&first_signed, "concentrated-first-donation-reincluded", again.clone())?;
    let second_replacement = node.complete_submitted(&second_signed, "concentrated-second-donation-reincluded", again)?;
    ensure!(first_outputs == first_replacement && second_outputs == second_replacement, "signed successor identities changed");
    let replacement_tip = current_tip(node)?;
    let replacement = observe(node, replacement_tip)?;
    let mut evidence = Vec::new();
    for index in 0..2 {
        let (first_history, first_recovery) = &initial[index];
        let (rollback_history, rollback_recovery) = &rewound[index];
        let (replacement_history, replacement_recovery) = &replacement[index];
        let (seed, seed_recovery) = &seeded[index];
        let clean =
            read_concentrated_history(&sources[index], &pools[index].key, layout, replacement_tip, MAX_OBSERVATIONS, &node.rpc)?;
        ensure!(
            seed_recovery.resumed_from.is_none()
                && seed_recovery.checkpoint_written
                && first_recovery.resumed_from == Some(rollback_to)
                && rollback_recovery.resumed_from == Some(rollback_to)
                && rollback_recovery.future_checkpoints == 1
                && replacement_recovery.resumed_from == Some(rollback_to)
                && replacement_recovery.replaced_checkpoints == 1
                && seed.samples() == rollback_history.samples()
                && replacement_history.samples() == clean.samples()
                && replacement_history.covered_millis() == clean.covered_millis(),
            "restarted concentrated price history differs from clean recovery"
        );
        let before = first_history.samples();
        let rollback = rollback_history.samples();
        let after = replacement_history.samples();
        ensure!(before.len() == 2 && rollback.len() == 1 && after.len() == 2, "unexpected pool revision counts");
        ensure!(
            before[0] == rollback[0]
                && after[0] == rollback[0]
                && before[1].point == after[1].point
                && before[1].block != after[1].block,
            "rollback or reinclusion changed the sampled pool lineage"
        );
        let expected = [&first_replacement[0], &second_replacement[0]][index];
        ensure!(after[1].point == *expected, "last sample is not the re-included successor");
        for sample in before.iter().chain(after) {
            ensure!(
                sample.observation.tick == 0
                    && sample.observation.active_liquidity == 0
                    && sample.observation.price_q32 == 1 << 32
                    && sample.tick_root == [0; 32],
                "admitted idle state was decoded as priced liquidity"
            );
        }
        let initial_window = idle_window(first_history)?;
        let replacement_window = idle_window(replacement_history)?;
        for (history, tip, window) in
            [(first_history, initial_tip, initial_window), (replacement_history, replacement_tip, replacement_window)]
        {
            ensure!(
                matches!(history.quote(tip, window), Err(PoolHistoryError::History(HistoryError::NoLiquidity { .. }))),
                "zero-liquidity window returned a price"
            );
        }
        ensure!(
            first_history.quote(replacement_tip, initial_window) == Err(PoolHistoryError::SnapshotChanged),
            "pre-rollback history was accepted for the replacement branch"
        );
        evidence.push(json!({"original": sample_json(&before[1]), "rollback":sample_json(&rollback[0]),
            "replacement":sample_json(&after[1]), "first_window_ms":[initial_window.start_millis, initial_window.end_millis],
            "replacement_window_ms":[replacement_window.start_millis,replacement_window.end_millis],
            "quote_error":"NoLiquidity","original_history_reused_on_replacement":false,
            "checkpoint_recovery":{"seed":seed_recovery,"first":first_recovery,"rollback":rollback_recovery,
                "replacement":replacement_recovery,"clean_samples_match":true}}));
    }
    Ok((
        [first_replacement, second_replacement],
        json!({"pools":evidence,
        "rollback_height":rewound_tip.height, "original_tip":prefixed(&initial_tip.hash), "replacement_tip":prefixed(&replacement_tip.hash)}),
    ))
}

fn current_tip(node: &Backend) -> Result<BlockRef> {
    let tip = node.rpc.get_tip_header()?;
    Ok(BlockRef { hash: tip.hash.into(), height: tip.inner.number.value() })
}

fn observe_active_prices(node: &mut Backend, programs: &Programs, pool: &Pool, layout: &FixedCellContract) -> Result<Value> {
    let source = PoolSource {
        network: node.network_domain,
        pool_type: pool.identity.clone(),
        state_lock: programs.state_lock.script(&script_hash(&pool.identity)),
        creation: pool.state.clone(),
        creation_block: pool.creation_block,
    };
    let tip = current_tip(node)?;
    let history = read_concentrated_history(&source, &pool.key, layout, tip, MAX_OBSERVATIONS, &node.rpc)?;
    let samples = history.samples();
    let active_start = samples.iter().rposition(|sample| sample.observation.active_liquidity == 0).map_or(0, |index| index + 1);
    let latest = samples.back().context("missing active pool history")?;
    let start_millis = samples.get(active_start).context("missing funded price observation")?.observation.time;
    let end_millis = history.covered_millis();
    let window =
        HistoryWindow { start_millis, end_millis, now_millis: end_millis, max_tip_lag_millis: 0, max_sample_gap_millis: None };
    let quote = history.quote(tip, window).map_err(|error| anyhow::anyhow!("active price window: {error:?}"))?;
    let (output, data) = node.refresh(&latest.point)?;
    ensure!(
        output.type_().to_opt().as_ref() == Some(&pool.identity) && output.lock() == source.state_lock,
        "active price history did not reach the live pool"
    );
    let fields = layout.decode_fields(&data)?;
    ensure!(fields.get("tick_root") == Some(&latest.tick_root.as_slice()), "active price history has a different live tick root");

    let mut price = 0;
    let mut tick = 0;
    let mut liquidity = 0;
    let mut coverage = 0;
    let mut segments = Vec::new();
    for (index, sample) in samples.iter().enumerate().skip(active_start) {
        let following = samples.get(index + 1).map_or(end_millis, |next| next.observation.time);
        let millis = following - sample.observation.time;
        if millis > 0 {
            let price_q32 = sample.sqrt_price_q32.pow(2) / (1 << 32);
            price += price_q32 * u128::from(millis);
            tick += i128::from(sample.observation.tick) * i128::from(millis);
            liquidity += u128::from(sample.observation.active_liquidity) * u128::from(millis);
            coverage += millis;
            segments.push(json!({"sample":sample_json(sample),"duration_millis":millis}));
        }
    }
    ensure!(segments.len() > 1 && coverage == end_millis - start_millis, "active window needs multiple priced intervals");
    let average = quote.average;
    ensure!(
        (u128::from(average.price_q32), i128::from(average.tick), u128::from(average.active_liquidity), average.segments)
            == (price / u128::from(coverage), tick.div_euclid(i128::from(coverage)), liquidity / u128::from(coverage), segments.len()),
        "active node quote differs from the time integral"
    );
    let stale = HistoryWindow { now_millis: end_millis.checked_add(1).context("stale fixture time overflow")?, ..window };
    ensure!(
        history.quote(tip, stale) == Err(PoolHistoryError::History(HistoryError::Stale)),
        "price history accepted a quote after its freshness bound"
    );
    Ok(json!({"tip":prefixed(&tip.hash),"tip_height":tip.height,"latest":sample_json(latest),
        "window_millis":[start_millis,end_millis],"segments":segments,"stale_rejected":true,
        "price_b_per_a_q32":average.price_q32,"mean_signed_tick":average.tick,"mean_active_liquidity":average.active_liquidity}))
}

fn idle_window(history: &ConcentratedHistory) -> Result<HistoryWindow> {
    let start_millis = history.samples().front().context("missing concentrated creation")?.observation.time;
    let end_millis = history.covered_millis();
    ensure!(start_millis < end_millis, "node median created an empty price window");
    Ok(HistoryWindow { start_millis, end_millis, now_millis: end_millis, max_tip_lag_millis: 0, max_sample_gap_millis: None })
}

fn sample_json(sample: &ConcentratedSample) -> Value {
    json!({"point":prefixed(sample.point.as_slice()),"block_hash":prefixed(&sample.block.hash),"height":sample.block.height,
        "revision":sample.observation.sequence,"median_millis":sample.observation.time,
        "price_b_per_a_q32":sample.observation.price_q32,"sqrt_price_q32":sample.sqrt_price_q32,
        "active_liquidity":sample.observation.active_liquidity,"signed_tick":sample.observation.tick,"tick_root":prefixed(&sample.tick_root),
        "fee_growth_q64":sample.fee_growth_q64.map(|value| value.to_string())})
}

fn inspect_idle_ticks(ticks: &TickIndex, pivot: u64, state: Snapshot, fee_bps: u64) -> Result<Value> {
    let mut paths = Vec::new();
    for (direction, limit, increasing) in [(Direction::AToB, MIN_PRICE, false), (Direction::BToA, MAX_PRICE, true)] {
        let proof = ticks.boundary(pivot, increasing).map_err(|error| anyhow::anyhow!("idle boundary: {error:?}"))?;
        ensure!(proof.next.is_none() && proof.pivot.tick == Tick::default(), "idle pool contains a tick");
        for amount in [Amount::ExactInput { gross: 100, minimum_output: 1 }, Amount::ExactOutput { output: 100, maximum_input: 1_000 }]
        {
            let request = Request { direction, amount, price_limit: limit, fee_bps, step_limit: 4 };
            let quote = range::quote_swap(state, ticks.swap_ticks(), request).context("idle pool quote failed")?;
            ensure!(
                quote.stop == Stop::NoActiveLiquidity
                    && !quote.meets_amount(amount)
                    && quote.state == state
                    && quote.gross_input == 0
                    && quote.output == 0
                    && quote.crossings.is_empty()
                    && quote.steps.is_empty(),
                "idle pool unexpectedly provided a trade"
            );
        }
        paths.push(json!({"increasing":increasing,"pivot":proof.pivot.index,
            "siblings":prefixed(proof.pivot.siblings.as_flattened())}));
    }
    Ok(json!({"exhaustion_proofs":paths,"quotes_without_active_liquidity":4}))
}

fn genesis(
    node: &mut Backend,
    programs: &Programs,
    wallet: &mut Wallet,
    second_issuer: &mut Wallet,
    state_index: usize,
    fee: u64,
    spacing: u64,
) -> Result<Pool> {
    let a = issue_asset(&programs.asset, node, wallet.key, wallet.key, wallet.funding()?, "concentrated-asset-a-issuance")?;
    let b =
        issue_asset(&programs.asset, node, second_issuer.key, wallet.key, second_issuer.funding()?, "concentrated-asset-b-issuance")?;
    let mut assets = [a, b];
    assets.sort_by_key(|(asset, _)| script_hash(asset));
    let [(a, a_point), (b, b_point)] = assets;
    let deployment = programs.settlement().committed;
    let key = PoolKey { assets: [a, b], network: node.network_domain, deployment, fee, fee_policy: None, spacing };

    genesis_from_assets(
        node,
        programs,
        wallet,
        state_index,
        key,
        [a_point, b_point],
        &format!("concentrated-genesis-at-output-{state_index}"),
    )
}

fn genesis_from_assets(
    node: &mut Backend,
    programs: &Programs,
    wallet: &mut Wallet,
    state_index: usize,
    key: PoolKey,
    assets: [packed::OutPoint; 2],
    label: &str,
) -> Result<Pool> {
    genesis_from_assets_with_policy(node, programs, wallet, state_index, (key, GenesisFee::default()), assets, label)
}

#[derive(Default)]
struct GenesisFee {
    policy: Option<packed::CellDep>,
    extension_authority: Option<u8>,
}

fn genesis_from_assets_with_policy(
    node: &mut Backend,
    programs: &Programs,
    wallet: &mut Wallet,
    state_index: usize,
    (key, GenesisFee { policy, extension_authority }): (PoolKey, GenesisFee),
    assets: [packed::OutPoint; 2],
    label: &str,
) -> Result<Pool> {
    let funding = wallet.funding()?;
    let origin = packed::CellInput::new_builder().previous_output(funding.clone()).build();
    let identity = key.genesis_script(programs.pool.script(&[]).code_hash(), &origin, state_index as u64);
    let mut outputs = vec![cell(node.owner(wallet.key), None, vec![]); state_index];
    outputs.extend(programs.outputs(&key, &identity, 0, [0, 0])?);
    for point in &assets {
        outputs.push(node.refresh(point)?);
    }
    let mut witnesses = vec![packed::WitnessArgs::default(); state_index];
    witnesses.push(programs.pool.witness(&[Arg::U64(0), Arg::U64(state_index as u64)])?);
    if let Some(vault_program) = &programs.fee_vault {
        let fresh =
            fee_vault::origin(node, programs, &key, &identity, policy.as_ref().context("missing treasury policy dependency")?)?;
        let vault_index = outputs.len() as u64;
        outputs.extend(fresh.outputs(programs, 0, [0; 2])?);
        witnesses.resize(vault_index as usize, packed::WitnessArgs::default());
        witnesses.push(fee_vault::witness(vault_program, 0, vault_index, 0, state_index as u64, [0; 2])?);
    }
    if let Some(owner) = extension_authority {
        ensure!(state_index == 0 && programs.fee_vault.is_none(), "unexpected extension genesis layout");
        outputs.extend(extension::opening(node, programs, &key, &identity, owner)?);
        witnesses.resize(5, packed::WitnessArgs::default());
        witnesses.push(extension::witness(programs, 0, 5)?);
    }
    let change = outputs.len();
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let [a, b] = assets;
    let tx = node.build(&[funding, a, b], outputs, change, witnesses)?;
    let inactive_claim = programs.claims.as_ref().filter(|program| program.entry == "verify_reserve_deposit");
    let inactive_claim_point = inactive_claim
        .map(|program| node.code_points.get(&program.name).cloned().context("missing deployed fee Claim code"))
        .transpose()?;
    let tx = if let Some(point) = &inactive_claim_point {
        // The vault pins Claim code for a later collection. Genesis executes
        // no Claim group and needs only the pool, asset and fee deployments.
        let deps = tx.cell_deps().into_iter().filter(|dep| dep.out_point() != *point).collect::<Vec<_>>();
        tx.as_advanced_builder().set_cell_deps(deps).build()
    } else {
        tx
    };
    let points = if let Some(policy) = policy {
        let tx = tx.as_advanced_builder().cell_dep(policy.clone()).build();
        let custody =
            if extension_authority.is_some() { Some(extension::vault_program(programs)?) } else { programs.fee_vault.as_ref() };
        let candidate = fee_recipe::genesis(node, programs, custody, policy, inactive_claim_point, tx)?;
        let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 4096, witness_bytes: 512 };
        fee_recipe::commit(node, programs, candidate, label, &budget)?
    } else {
        let (signed, admission) = submit(node, programs, &tx)?;
        node.complete_submitted(&signed, label, admission)?
    };
    let (state, data) = node.refresh(&points[state_index])?;
    let observed = key
        .inspect_candidate(node.network_domain, &identity, &programs.state_lock.script(&[]).code_hash(), &state, &data)
        .context("live genesis state differs from the canonical profile")?;
    ensure!(observed.revision == 0, "unexpected pool genesis revision");
    Ok(Pool {
        key,
        identity,
        state: points[state_index].clone(),
        creation_block: current_tip(node)?,
        assets: [points[state_index + 3].clone(), points[state_index + 4].clone()],
    })
}

fn donation(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    wallet: &mut Wallet,
    reserves: [u128; 2],
) -> Result<TransactionView> {
    let inputs = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), u32::from(pool.state.index()) + 1),
        packed::OutPoint::new(pool.state.tx_hash(), u32::from(pool.state.index()) + 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
        wallet.funding()?,
    ];
    for point in &inputs {
        node.refresh(point)?;
    }
    let mut outputs = programs.outputs(&pool.key, &pool.identity, 1, reserves)?;
    for (index, amount) in reserves.into_iter().enumerate() {
        let change = value(node, &pool.assets[index])?.checked_sub(amount).context("wallet cannot fund idle donation")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[index], wallet.key, change)?);
    }
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    node.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?])
}

fn submit(node: &Backend, programs: &Programs, tx: &TransactionView) -> Result<(TransactionView, Value)> {
    submit_with_limits(node, programs, tx, 4096, 512)
}

fn submit_with_limits(
    node: &Backend,
    programs: &Programs,
    tx: &TransactionView,
    transaction_limit: usize,
    witness_limit: usize,
) -> Result<(TransactionView, Value)> {
    submit_with_budget(
        node,
        programs,
        tx,
        CommitBudget { cycles: 5_000_000, transaction_bytes: transaction_limit, witness_bytes: witness_limit },
    )
}

fn submit_with_budget(
    node: &Backend,
    programs: &Programs,
    tx: &TransactionView,
    budget: CommitBudget,
) -> Result<(TransactionView, Value)> {
    submit_programs(node, &programs.all(), tx, &budget)
}

fn submit_programs(
    node: &Backend,
    programs: &[&Program],
    tx: &TransactionView,
    budget: &CommitBudget,
) -> Result<(TransactionView, Value)> {
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), programs, node, tx)?;
    let (signed, signing) = prepared.sign(programs, node)?;
    submit_signed(node, prepared, signed, signing, budget)
}

fn submit_signed(
    node: &Backend,
    prepared: bundle::Prepared,
    signed: TransactionView,
    signing: ProtocolBundleSignedTransactionEvidence,
    budget: &CommitBudget,
) -> Result<(TransactionView, Value)> {
    let acceptance = CkbSdkAcceptance::new(&node.rpc);
    let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
    let pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
    budget.check(&signed, dry.aggregate_cycles.max(pool.tx_pool_cycles))?;
    let submission = acceptance.submit_signed_protocol_bundle(&signed, &signing, &pool)?;
    Ok((
        signed,
        json!({"formal_bundle":prepared.report,"signing":signing,"signed_node_execution":dry,"tx_pool":pool,"submission":submission}),
    ))
}

fn observe_ticks(node: &Backend, programs: &Programs, pool: &Pool, tip: BlockRef, mode: TickRead<'_>) -> Result<TickSnapshot> {
    with_tick_contracts(node, programs, pool, |source, contracts| match mode {
        TickRead::Cold => Ok(read_ticks_paginated(source, &pool.key, contracts, tip, COLD_REPLAY, &node.rpc)?),
        TickRead::Checkpoint(path) => {
            Ok(read_ticks_from_checkpoint(source, &pool.key, contracts, tip, TickCheckpoint::load(path)?, &node.rpc)?)
        }
        TickRead::Historical => Ok(read_ticks(source, &pool.key, contracts, tip, &node.rpc)?),
    })
}

fn observe_cached_ticks(node: &Backend, programs: &Programs, pool: &Pool, tip: BlockRef) -> Result<CachedTickSnapshot> {
    with_tick_contracts(node, programs, pool, |source, contracts| {
        Ok(read_ticks_cached(source, &pool.key, contracts, tip, COLD_REPLAY, &tick_cache_root(node), &node.rpc)?)
    })
}

fn quote_position_fees(node: &Backend, programs: &Programs, pool: &Pool, position: &packed::Script) -> Result<PositionFeeQuote> {
    let reserve_layout =
        fixed_cell_contracts(&programs.reserve.metadata)?.remove("ReserveData").context("missing Position fee reserve layout")?;
    let cells = index_store(&node.run_dir)?;
    let tick_directory = node.run_dir.join("position-fee-ticks");
    let cache = PositionFeeCache {
        cells: &cells,
        tick_directory: &tick_directory,
        rollback_depth: 64,
        cell_fetch_limit: 4096,
        tick_replay: COLD_REPLAY,
    };
    with_tick_contracts(node, programs, pool, |source, contracts| {
        PositionFeeDeployment {
            pool: source,
            key: &pool.key,
            ticks: contracts,
            position_metadata: &programs.position.metadata,
            reserve_layout: &reserve_layout,
        }
        .discover(&node.rpc, &cache, position)
    })
}

fn tick_cache_root(node: &Backend) -> std::path::PathBuf {
    node.run_dir.join("tick-checkpoints")
}

fn with_tick_contracts<T>(
    node: &Backend,
    programs: &Programs,
    pool: &Pool,
    read: impl FnOnce(&PoolSource, &TickContracts<'_>) -> Result<T>,
) -> Result<T> {
    let source = PoolSource {
        network: node.network_domain,
        pool_type: pool.identity.clone(),
        state_lock: programs.state_lock.script(&script_hash(&pool.identity)),
        creation: pool.state.clone(),
        creation_block: pool.creation_block,
    };
    with_deployed_tick_contracts(programs, |contracts| read(&source, contracts))
}

fn with_deployed_tick_contracts<T>(programs: &Programs, read: impl FnOnce(&TickContracts<'_>) -> Result<T>) -> Result<T> {
    let layout = |program: &Program, name| {
        fixed_cell_contracts(&program.metadata)?.remove(name).with_context(|| format!("missing {name} layout"))
    };
    let funding_layout = programs.funding.as_ref().map(|program| layout(program, "RangeFundingReceipt")).transpose()?;
    let range_swap_layout = fixed_cell_contracts(&programs.swap.metadata)?.remove("RangeSwapReceipt");
    let contracts = TickContracts {
        pool: &layout(&programs.pool, "PoolState")?,
        position: &layout(&programs.position, "PositionState")?,
        receipt: &layout(&programs.swap, "SwapReceipt")?,
        reserve_code: programs.reserve.script(&[]).code_hash(),
        position_code: programs.position.script(&[]).code_hash(),
        receipt_code: programs.swap.script(&[]).code_hash(),
        fee_claim_code: programs
            .claims
            .as_ref()
            .filter(|program| program.entry == "verify_reserve_deposit")
            .map(|program| program.script(&[]).code_hash()),
        range_claim_code: programs
            .claims
            .as_ref()
            .filter(|program| program.entry == "verify_range_extension_pair")
            .map(|program| program.script(&[]).code_hash()),
        extension_code: programs.extension.as_ref().map(|deployment| deployment.vault.script(&[]).code_hash()),
        range_receipts: Some(RangeReceiptContracts {
            swap: range_swap_layout.as_ref(),
            funding: programs
                .funding
                .as_ref()
                .zip(funding_layout.as_ref())
                .map(|(program, layout)| FundingReceiptContract { layout, code: program.script(&[]).code_hash() }),
        }),
    };
    read(&contracts)
}
