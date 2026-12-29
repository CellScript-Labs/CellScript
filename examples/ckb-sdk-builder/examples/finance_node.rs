//! Disposable pinned-node application example. Financial authority remains in
//! ordinary compiled CellScript and upstream secp256k1 Scripts.

#[path = "finance_node/allocation.rs"]
mod allocation;
#[path = "finance_node/backed_claims.rs"]
mod backed_claims;
#[path = "finance_node/backend.rs"]
mod backend;
#[path = "finance_node/bundle.rs"]
mod bundle;
#[path = "../../finance_client/cell_index.rs"]
#[allow(dead_code)]
mod cell_index;
#[path = "../../finance_client/cell_index_checkpoint.rs"]
mod cell_index_checkpoint;
#[path = "../../finance_client/cell_index_recovery.rs"]
mod cell_index_recovery;
#[path = "../../finance_client/cell_index_rpc.rs"]
mod cell_index_rpc;
#[path = "../../finance_client/claim_accounting.rs"]
#[allow(dead_code)]
mod claim_accounting;
#[path = "../../finance_client/claim_cells.rs"]
mod claim_cells;
#[path = "../../finance_client/claim_swap_plan.rs"]
mod claim_swap_plan;
#[path = "finance_node/concentrated.rs"]
mod concentrated;
#[path = "../../finance_client/concentrated_campaign.rs"]
mod concentrated_campaign;
#[path = "../../finance_client/concentrated_extension_pair.rs"]
mod concentrated_extension_pair;
#[path = "../../finance_client/concentrated_extension_quotes.rs"]
mod concentrated_extension_quotes;
#[path = "../../finance_client/concentrated_fee_quotes.rs"]
mod concentrated_fee_quotes;
#[path = "../../finance_client/concentrated_history.rs"]
mod concentrated_history;
#[path = "../../finance_client/concentrated_multi_batch.rs"]
mod concentrated_multi_batch;
#[path = "../../finance_client/concentrated_multi_batch_quotes.rs"]
mod concentrated_multi_batch_quotes;
#[path = "../../finance_client/concentrated_ordered_batch.rs"]
mod concentrated_ordered_batch;
#[path = "../../finance_client/concentrated_pair_quotes.rs"]
mod concentrated_pair_quotes;
#[path = "../../finance_client/concentrated_pool.rs"]
mod concentrated_pool;
#[path = "../../finance_client/concentrated_pool_catalog.rs"]
mod concentrated_pool_catalog;
#[path = "../../finance_client/concentrated_position_fees.rs"]
mod concentrated_position_fees;
#[path = "../../finance_client/concentrated_position_migration.rs"]
#[allow(dead_code)]
mod concentrated_position_migration;
#[path = "../../finance_client/concentrated_position_watch.rs"]
mod concentrated_position_watch;
#[path = "../../finance_client/concentrated_positions.rs"]
#[allow(dead_code)]
mod concentrated_positions;
#[path = "../../finance_client/concentrated_range_settlement.rs"]
pub mod concentrated_range_settlement;
#[path = "../../finance_client/concentrated_settlement.rs"]
mod concentrated_settlement;
#[path = "../../finance_client/concentrated_swaps.rs"]
#[allow(dead_code)]
mod concentrated_swaps;
#[path = "../../finance_client/concentrated_tick_history.rs"]
mod concentrated_tick_history;
#[path = "../../finance_client/concentrated_tick_index.rs"]
#[allow(dead_code)]
mod concentrated_tick_index;
#[path = "../../finance_client/fee_claims.rs"]
mod fee_claims;
#[path = "../../finance_client/fee_deployment.rs"]
mod fee_deployment;
#[path = "finance_node/fee_tiers.rs"]
mod fee_tiers;
#[path = "finance_node/fee_treasury.rs"]
mod fee_treasury;
#[path = "finance_node/fiber_inventory.rs"]
mod fiber_inventory;
#[path = "support/frozen_artifact.rs"]
mod frozen_artifact;
#[path = "finance_node/history_observation.rs"]
mod history_observation;
#[path = "finance_node/hook_lifecycle.rs"]
mod hook_lifecycle;
#[path = "../../finance_client/hook_lifecycle_deployment.rs"]
mod hook_lifecycle_deployment;
#[path = "finance_node/index_observation.rs"]
mod index_observation;
#[path = "../../finance_client/signed_intent.rs"]
mod intent_signing;
#[path = "finance_node/inventory.rs"]
mod inventory;
#[path = "../../finance_client/inventory_curve.rs"]
mod inventory_curve;
#[path = "../../finance_client/inventory_deployment.rs"]
mod inventory_deployment;
#[path = "../../finance_client/liquidity_migration.rs"]
#[allow(dead_code)]
mod liquidity_migration;
#[path = "../../finance_client/live_settlement_cells.rs"]
mod live_settlement_cells;
#[path = "finance_node/migration.rs"]
mod migration;
#[path = "../../finance_client/native_capacity.rs"]
#[allow(dead_code)]
mod native_capacity;
#[path = "../../finance_client/native_claim_campaign.rs"]
mod native_claim_plan;
#[path = "finance_node/native_pool.rs"]
mod native_pool;
#[path = "../../finance_client/native_pool.rs"]
mod native_pool_cells;
#[path = "finance_node/native_settlement.rs"]
mod native_settlement;
#[path = "../../finance_client/observation_quote.rs"]
mod observation_quote;
#[path = "finance_node/operations.rs"]
mod operations;
#[path = "finance_node/operations_limits.rs"]
mod operations_limits;
#[path = "finance_node/order.rs"]
mod order;
#[path = "finance_node/order_composition_recipe.rs"]
mod order_composition_recipe;
#[path = "finance_node/order_recipe.rs"]
mod order_recipe;
#[path = "finance_node/packing.rs"]
mod packing;
#[path = "finance_node/pool_discovery.rs"]
mod pool_discovery;
#[path = "../../finance_client/pool_history.rs"]
mod pool_history;
#[path = "finance_node/pool_operation_recipe.rs"]
mod pool_operation_recipe;
#[path = "finance_node/portfolio.rs"]
mod portfolio;
#[path = "../../finance_client/price_consumer.rs"]
mod price_consumer;
#[path = "../../finance_client/price_history.rs"]
mod price_history;
#[path = "../../finance_client/price_history_cache.rs"]
mod price_history_cache;
#[path = "finance_node/protocol.rs"]
mod protocol;
#[path = "../../finance_client/quote.rs"]
#[allow(dead_code)]
mod quote;
#[path = "finance_node/recipe_builder.rs"]
mod recipe_builder;
#[path = "finance_node/recipe_draft.rs"]
mod recipe_draft;
#[path = "../../finance_client/recovery.rs"]
#[allow(dead_code)]
mod recovery;
#[path = "finance_node/resource_limits.rs"]
mod resource_limits;
#[path = "finance_node/route.rs"]
mod route;
#[path = "finance_node/route_guard.rs"]
mod route_guard;
#[path = "../../finance_client/route_hook.rs"]
mod route_hook;
#[path = "../../finance_client/route_quote_rpc.rs"]
mod route_quote_rpc;
#[path = "../../finance_client/route_search.rs"]
#[allow(dead_code)]
mod route_search;
#[path = "finance_node/settlement.rs"]
mod settlement;
#[path = "../../finance_client/settlement_batch.rs"]
#[allow(dead_code)]
mod settlement_batch;
#[path = "finance_node/share_holdings_recipe.rs"]
mod share_holdings_recipe;
#[path = "../../finance_client/share_portfolio.rs"]
#[allow(dead_code)]
mod share_portfolio;
#[path = "finance_node/signed_intent.rs"]
mod signed_intent;
#[path = "finance_node/signed_intent_recipe.rs"]
mod signed_intent_recipe;
#[path = "finance_node/split_route.rs"]
mod split_route;
#[path = "../../finance_client/swap_fees.rs"]
#[allow(dead_code)] // The node uses the constant-product split from the shared quote module.
mod swap_fees;
#[path = "finance_node/temporal.rs"]
mod temporal;
#[path = "../../finance_client/time_observation.rs"]
mod time_observation;
#[path = "finance_node/wallet_deadlines.rs"]
mod wallet_deadlines;
#[path = "../../finance_client/wallet_sweep.rs"]
mod wallet_sweep;
#[path = "finance_node/work_order_recipe.rs"]
mod work_order_recipe;

use anyhow::{bail, ensure, Context, Result};
use ckb_types::prelude::*;
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy)]
enum ClaimSwapBatch {
    ClaimsOnly,
    Mixed,
    NativeMixed(backed_claims::NativeMixedProfile),
}

impl ClaimSwapBatch {
    fn lane(self) -> &'static str {
        match self {
            Self::ClaimsOnly => "claim-swap-batch",
            Self::Mixed => "mixed-claim-swap",
            Self::NativeMixed(profile) => profile.lane(),
        }
    }
}

#[derive(Clone, Copy)]
enum ConcentratedWalletSettlement {
    DelegatedPayment,
    CreditForfeiture,
    OrderedBatch,
    MultiBatch,
    MultiBatchReplay,
    MultiClaimBatch,
    MultiClaimBatchReplay,
    MultiPositionBatch,
    MultiPositionBatchReplay,
    ClaimFunding,
    GovernedFees,
    ProtocolTreasury,
    IndependentTreasury,
    ProtocolTreasuryClaims,
    IndependentTreasuryClaims,
    ExtensionType,
    ExtensionChild,
    ClaimExtensionType,
    ClaimExtensionChild,
    ExtensionPairType,
    ExtensionPairChild,
    MixedExtensionPairType,
    MixedExtensionPairChild,
}

impl ConcentratedWalletSettlement {
    fn lane(self) -> &'static str {
        match self {
            Self::DelegatedPayment => "concentrated-delegated-payment",
            Self::CreditForfeiture => "concentrated-credit-forfeiture",
            Self::OrderedBatch => "concentrated-ordered-batch",
            Self::MultiBatch => "concentrated-multi-batch",
            Self::MultiBatchReplay => "concentrated-multi-batch-replay",
            Self::MultiClaimBatch => "concentrated-multi-claim-batch",
            Self::MultiClaimBatchReplay => "concentrated-multi-claim-batch-replay",
            Self::MultiPositionBatch => "concentrated-multi-position-batch",
            Self::MultiPositionBatchReplay => "concentrated-multi-position-batch-replay",
            Self::ClaimFunding => "concentrated-claim-batch",
            Self::GovernedFees => "concentrated-governed-fees",
            Self::ProtocolTreasury => "concentrated-protocol-treasury",
            Self::IndependentTreasury => "concentrated-independent-treasury",
            Self::ProtocolTreasuryClaims => "concentrated-protocol-claims",
            Self::IndependentTreasuryClaims => "concentrated-independent-claims",
            Self::ExtensionType => "concentrated-extension-type",
            Self::ExtensionChild => "concentrated-extension-child",
            Self::ClaimExtensionType => "concentrated-claim-extension-type",
            Self::ClaimExtensionChild => "concentrated-claim-extension-child",
            Self::ExtensionPairType => "concentrated-extension-pair-type",
            Self::ExtensionPairChild => "concentrated-extension-pair-child",
            Self::MixedExtensionPairType => "concentrated-mixed-extension-type",
            Self::MixedExtensionPairChild => "concentrated-mixed-extension-child",
        }
    }

    fn entry(self) -> &'static str {
        match self {
            Self::DelegatedPayment => "verify_delegated",
            Self::CreditForfeiture => "verify_forfeiture",
            Self::OrderedBatch => "verify_ordered_batch",
            Self::MultiBatch => "verify_multi_batch",
            Self::MultiBatchReplay => "verify_multi_batch_replay",
            Self::MultiClaimBatch => "verify_multi_claim_batch",
            Self::MultiClaimBatchReplay => "verify_multi_claim_batch_replay",
            Self::MultiPositionBatch => "verify_multi_position_batch",
            Self::MultiPositionBatchReplay => "verify_multi_position_batch_replay",
            Self::ClaimFunding => "verify_claim_funding",
            Self::GovernedFees => "verify_governed",
            Self::ProtocolTreasury => "verify_treasury",
            Self::ProtocolTreasuryClaims => "verify_treasury_claims",
            Self::IndependentTreasury | Self::IndependentTreasuryClaims => "verify_external_treasury",
            Self::ExtensionType | Self::ExtensionChild => "verify_treasury_extension",
            Self::ClaimExtensionType | Self::ClaimExtensionChild => "verify_claim_extension",
            Self::ExtensionPairType | Self::ExtensionPairChild => "verify_extension_pair",
            Self::MixedExtensionPairType | Self::MixedExtensionPairChild => "verify_mixed_extension_pair",
        }
    }

    fn collects_claims(self) -> bool {
        matches!(self, Self::ProtocolTreasuryClaims | Self::IndependentTreasuryClaims)
    }
}

struct Options {
    root: PathBuf,
    run: PathBuf,
    ckb_repo: PathBuf,
    ckb_bin: PathBuf,
    cellc: PathBuf,
    cellc_origin: PathBuf,
    cellc_snapshot_hash: String,
    artifact_assurance: cellscript::ArtifactAssurance,
    fee: u64,
    nonce: u64,
    a: u128,
    b: u128,
    second: bool,
    include_orders: bool,
    operations: bool,
    observe_index: bool,
    observe_history: bool,
    concentrated: bool,
    funded_position_genesis: bool,
    concentrated_wallet_settlement: Option<ConcentratedWalletSettlement>,
    unified_range_receipt: bool,
    price_observation: bool,
    concentrated_migration: Option<concentrated::MigrationLane>,
    migration_position_dispatch: Option<concentrated::MigrationDispatch>,
    migration_campaign_seed: Option<u64>,
    mixed_pool_route: Option<concentrated::MixedRouteLane>,
    route_campaign_seed: Option<u64>,
    split_route: bool,
    route_hook: Option<route_hook::Delivery>,
    fee_tiers: bool,
    fee_treasury: Option<fee_treasury::Lane>,
    hook_lifecycle: Option<hook_lifecycle::Route>,
    inventory: bool,
    inventory_liquidity: bool,
    inventory_return_deltas: bool,
    inventory_deferred_rebates: bool,
    inventory_permission_updates: bool,
    inventory_shares: bool,
    native_settlement: bool,
    native_pool: bool,
    fiber_rfq_rebalance: bool,
    fiber_runtime: Option<PathBuf>,
    native_claim_campaign: bool,
    range_campaign: bool,
    range_campaign_seed: Option<u64>,
    extension_campaign: bool,
    extension_campaign_seed: Option<u64>,
    native_campaign_seed: Option<u64>,
    native_pool_retirement: Option<native_pool::retirement::Design>,
    native_pool_storage: bool,
    backed_claims: bool,
    claim_swap_batch: Option<ClaimSwapBatch>,
    migration: bool,
    policy_migration: bool,
    temporal: bool,
    wallet_deadlines: bool,
    work_order_recipe: bool,
    signed_intent: bool,
    batch_intent: bool,
    signed_claim_intent: bool,
    native_claim_intent: bool,
    signed_position_intent: bool,
    bip340_elf: Option<PathBuf>,
    lp_portfolio: bool,
    c4: bool,
    resource_limits: Option<PathBuf>,
    operations_limits: Option<PathBuf>,
}
impl Options {
    fn parse() -> Result<Self> {
        let root = fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;
        let mut value = Self {
            run: root.join(format!(
                "target/finance-node/{}-{}",
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
                std::process::id()
            )),
            ckb_repo: root.join("target/source-contract-acceptance/ckb-pinned"),
            ckb_bin: root.join("target/ckb-cellscript-acceptance/1793922591-production-726194/ckb-runtime/ckb"),
            cellc: root.join("target/debug/cellc"),
            cellc_origin: root.join("target/debug/cellc"),
            cellc_snapshot_hash: String::new(),
            artifact_assurance: cellscript::ArtifactAssurance::Compiled,
            root,
            fee: 30,
            nonce: 1,
            a: 100_000,
            b: 500_000,
            second: false,
            include_orders: true,
            operations: false,
            observe_index: false,
            observe_history: false,
            concentrated: false,
            funded_position_genesis: false,
            concentrated_wallet_settlement: None,
            unified_range_receipt: false,
            price_observation: false,
            concentrated_migration: None,
            migration_position_dispatch: None,
            migration_campaign_seed: None,
            mixed_pool_route: None,
            route_campaign_seed: None,
            split_route: false,
            route_hook: None,
            fee_tiers: false,
            fee_treasury: None,
            hook_lifecycle: None,
            inventory: false,
            inventory_liquidity: false,
            inventory_return_deltas: false,
            inventory_deferred_rebates: false,
            inventory_permission_updates: false,
            inventory_shares: false,
            native_settlement: false,
            native_pool: false,
            fiber_rfq_rebalance: false,
            fiber_runtime: None,
            native_claim_campaign: false,
            range_campaign: false,
            range_campaign_seed: None,
            extension_campaign: false,
            extension_campaign_seed: None,
            native_campaign_seed: None,
            native_pool_retirement: None,
            native_pool_storage: false,
            backed_claims: false,
            claim_swap_batch: None,
            migration: false,
            policy_migration: false,
            temporal: false,
            wallet_deadlines: false,
            work_order_recipe: false,
            signed_intent: false,
            batch_intent: false,
            signed_claim_intent: false,
            native_claim_intent: false,
            signed_position_intent: false,
            bip340_elf: None,
            lp_portfolio: false,
            c4: false,
            resource_limits: None,
            operations_limits: None,
        };
        let mut args = std::env::args().skip(1);
        while let Some(argument) = args.next() {
            let next = args.next().context("arguments require explicit values")?;
            match argument.as_str() {
                "--run-dir" => value.run = next.into(),
                "--ckb-repo" => value.ckb_repo = next.into(),
                "--ckb-bin" => value.ckb_bin = next.into(),
                "--fiber-runtime" => value.fiber_runtime = Some(next.into()),
                "--cellc" => value.cellc = next.into(),
                "--artifact-assurance" => {
                    value.artifact_assurance = match next.as_str() {
                        "compiled" => cellscript::ArtifactAssurance::Compiled,
                        "independent" => cellscript::ArtifactAssurance::Independent,
                        _ => bail!("--artifact-assurance expects compiled or independent"),
                    }
                }
                "--extension-campaign-seed" => value.extension_campaign_seed = Some(next.parse()?),
                "--route-campaign-seed" => value.route_campaign_seed = Some(next.parse()?),
                "--migration-campaign-seed" => value.migration_campaign_seed = Some(next.parse()?),
                "--migration-position-dispatch" => {
                    value.migration_position_dispatch = Some(match next.as_str() {
                        "single" => concentrated::MigrationDispatch::Single,
                        "tagged" => concentrated::MigrationDispatch::Tagged,
                        _ => bail!("--migration-position-dispatch expects single or tagged"),
                    });
                }
                "--range-campaign-seed" => value.range_campaign_seed = Some(next.parse()?),
                "--native-campaign-seed" => value.native_campaign_seed = Some(next.parse()?),
                "--bip340-elf" => value.bip340_elf = Some(next.into()),
                "--fee-bps" => value.fee = next.parse()?,
                "--pool-nonce" => value.nonce = next.parse()?,
                "--reserve-a" => value.a = next.parse()?,
                "--reserve-b" => value.b = next.parse()?,
                "--resource-limits" => value.resource_limits = Some(next.into()),
                "--operations-limits" | "--whole-operation-limits" => value.operations_limits = Some(next.into()),
                "--observe-index" => value.observe_index = next.parse().context("--observe-index expects true or false")?,
                "--observe-history" => value.observe_history = next.parse().context("--observe-history expects true or false")?,
                "--lane" => {
                    value.operations = next == "operations";
                    value.price_observation =
                        matches!(next.as_str(), "concentrated-observation-split" | "concentrated-observation-unified");
                    value.extension_campaign = matches!(next.as_str(), "extension-campaign-type" | "extension-campaign-child");
                    value.concentrated_wallet_settlement = match next.as_str() {
                        "concentrated-delegated-payment" => Some(ConcentratedWalletSettlement::DelegatedPayment),
                        "concentrated-credit-forfeiture" => Some(ConcentratedWalletSettlement::CreditForfeiture),
                        "concentrated-ordered-batch" => Some(ConcentratedWalletSettlement::OrderedBatch),
                        "concentrated-multi-batch" => Some(ConcentratedWalletSettlement::MultiBatch),
                        "concentrated-multi-batch-replay" => Some(ConcentratedWalletSettlement::MultiBatchReplay),
                        "concentrated-multi-claim-batch" => Some(ConcentratedWalletSettlement::MultiClaimBatch),
                        "concentrated-multi-claim-batch-replay" => Some(ConcentratedWalletSettlement::MultiClaimBatchReplay),
                        "concentrated-multi-position-batch" => Some(ConcentratedWalletSettlement::MultiPositionBatch),
                        "concentrated-multi-position-batch-replay" => Some(ConcentratedWalletSettlement::MultiPositionBatchReplay),
                        "concentrated-claim-batch" => Some(ConcentratedWalletSettlement::ClaimFunding),
                        "concentrated-governed-fees" => Some(ConcentratedWalletSettlement::GovernedFees),
                        "concentrated-protocol-treasury" => Some(ConcentratedWalletSettlement::ProtocolTreasury),
                        "concentrated-independent-treasury" => Some(ConcentratedWalletSettlement::IndependentTreasury),
                        "concentrated-protocol-claims" => Some(ConcentratedWalletSettlement::ProtocolTreasuryClaims),
                        "concentrated-independent-claims" => Some(ConcentratedWalletSettlement::IndependentTreasuryClaims),
                        "concentrated-extension-type" => Some(ConcentratedWalletSettlement::ExtensionType),
                        "concentrated-extension-child" => Some(ConcentratedWalletSettlement::ExtensionChild),
                        "concentrated-claim-extension-type" => Some(ConcentratedWalletSettlement::ClaimExtensionType),
                        "concentrated-claim-extension-child" => Some(ConcentratedWalletSettlement::ClaimExtensionChild),
                        "concentrated-extension-pair-type" => Some(ConcentratedWalletSettlement::ExtensionPairType),
                        "concentrated-extension-pair-child" => Some(ConcentratedWalletSettlement::ExtensionPairChild),
                        "concentrated-mixed-extension-type" | "extension-campaign-type" => {
                            Some(ConcentratedWalletSettlement::MixedExtensionPairType)
                        }
                        "concentrated-mixed-extension-child" | "extension-campaign-child" => {
                            Some(ConcentratedWalletSettlement::MixedExtensionPairChild)
                        }
                        _ => None,
                    };
                    value.range_campaign = matches!(next.as_str(), "range-campaign-split" | "range-campaign-unified");
                    value.funded_position_genesis = next == "concentrated-funded-genesis";
                    value.concentrated = value.range_campaign
                        || value.funded_position_genesis
                        || value.price_observation
                        || value.concentrated_wallet_settlement.is_some()
                        || matches!(next.as_str(), "concentrated-pool" | "concentrated-unified");
                    value.unified_range_receipt = matches!(
                        next.as_str(),
                        "concentrated-unified" | "concentrated-observation-unified" | "range-campaign-unified"
                    );
                    value.concentrated_migration = match next.as_str() {
                        "concentrated-position-migration" => Some(concentrated::MigrationLane::Skip),
                        "concentrated-position-migration-split" => Some(concentrated::MigrationLane::Split),
                        "concentrated-position-migration-unified" => Some(concentrated::MigrationLane::Unified),
                        "migration-campaign-split" => Some(concentrated::MigrationLane::CampaignSplit),
                        "migration-campaign-unified" => Some(concentrated::MigrationLane::CampaignUnified),
                        _ => None,
                    };
                    value.split_route = next == "split-route";
                    value.route_hook = route_hook::Delivery::from_lane(&next);
                    value.mixed_pool_route = concentrated::MixedRouteLane::from_name(&next);
                    value.fee_tiers = next == "fee-tiers";
                    value.fee_treasury = match next.as_str() {
                        "fee-treasury" => Some(fee_treasury::Lane::Protocol),
                        "fee-extension" => Some(fee_treasury::Lane::Extension),
                        _ => None,
                    };
                    value.hook_lifecycle = match next.as_str() {
                        "hook-lifecycle-child" => Some(hook_lifecycle::Route::Child),
                        "hook-lifecycle-type" => Some(hook_lifecycle::Route::Receipt),
                        _ => None,
                    };
                    value.inventory_liquidity = next == "inventory-liquidity";
                    value.inventory_return_deltas = next == "inventory-return-deltas";
                    value.inventory_deferred_rebates = next == "inventory-deferred-rebates";
                    value.inventory_permission_updates = next == "inventory-permission-updates";
                    value.inventory_shares = next == "inventory-shares";
                    value.inventory = next == "inventory-settlement"
                        || value.inventory_liquidity
                        || value.inventory_return_deltas
                        || value.inventory_deferred_rebates
                        || value.inventory_permission_updates
                        || value.inventory_shares;
                    value.native_settlement = next == "native-settlement";
                    value.native_pool = next == "native-pool";
                    value.fiber_rfq_rebalance = next == "fiber-rfq-rebalance";
                    value.native_claim_campaign = next == "native-claim-campaign";
                    value.native_pool_retirement = match next.as_str() {
                        "native-pool-retirement" => Some(native_pool::retirement::Design::Staged),
                        "native-pool-atomic-retirement" => Some(native_pool::retirement::Design::Atomic),
                        _ => None,
                    };
                    value.native_pool_storage = next == "native-pool-storage";
                    value.claim_swap_batch = match next.as_str() {
                        "claim-swap-batch" => Some(ClaimSwapBatch::ClaimsOnly),
                        "mixed-claim-swap" => Some(ClaimSwapBatch::Mixed),
                        "claim-native-route" => Some(ClaimSwapBatch::NativeMixed(backed_claims::NativeMixedProfile::Route)),
                        "native-mixed-claim-swap" => Some(ClaimSwapBatch::NativeMixed(backed_claims::NativeMixedProfile::Swap)),
                        "native-mixed-claim-sweep" => Some(ClaimSwapBatch::NativeMixed(backed_claims::NativeMixedProfile::Sweep)),
                        "native-mixed-sweep-recovery" => {
                            Some(ClaimSwapBatch::NativeMixed(backed_claims::NativeMixedProfile::RecoverSweep))
                        }
                        _ => None,
                    };
                    value.backed_claims = next == "backed-claims" || value.claim_swap_batch.is_some();
                    value.migration = next == "liquidity-migration";
                    value.policy_migration = next == "authorized-pool-migration";
                    value.temporal = next == "temporal";
                    value.wallet_deadlines = next == "wallet-deadlines";
                    value.work_order_recipe = next == "work-order-recipe";
                    value.batch_intent = next == "signed-batch-intent";
                    value.signed_intent = next == "signed-intent" || value.batch_intent || value.wallet_deadlines;
                    value.native_claim_intent = next == "signed-native-claim-intent";
                    value.signed_claim_intent = next == "signed-claim-intent" || value.native_claim_intent;
                    value.signed_position_intent = next == "signed-position-intent";
                    value.lp_portfolio = next == "lp-portfolio";
                    value.c4 = next == "complete-c4";
                    value.include_orders = match next.as_str() {
                        "complete" | "complete-c4" | "operations" | "wallet-deadlines" => true,
                        "concentrated-funded-genesis" | "fiber-rfq-rebalance" | "work-order-recipe" => false,
                        "pool-route" | "concentrated-pool" | "concentrated-unified" | "concentrated-position-migration" | "concentrated-position-migration-split" | "concentrated-position-migration-unified" | "split-route" | "route-hook-child" | "route-hook-receipt" | "fee-tiers" | "fee-treasury" | "fee-extension" | "hook-lifecycle-child" | "hook-lifecycle-type" | "inventory-settlement" | "inventory-liquidity" | "inventory-return-deltas" | "inventory-deferred-rebates" | "inventory-permission-updates" | "inventory-shares" | "native-settlement" | "native-pool" | "backed-claims" | "liquidity-migration" | "authorized-pool-migration" | "temporal" | "lp-portfolio" | "signed-intent" | "signed-batch-intent" | "signed-claim-intent" | "signed-native-claim-intent" | "signed-position-intent" => false,
                        _ if value.concentrated_migration.is_some() || value.mixed_pool_route.is_some() || value.price_observation || value.native_claim_campaign || value.range_campaign || value.native_pool_storage || value.native_pool_retirement.is_some() || value.concentrated_wallet_settlement.is_some() || value.claim_swap_batch.is_some() => false,
                        _ => bail!("lane must be complete, complete-c4, pool-route, operations, concentrated-pool, concentrated-funded-genesis, concentrated-unified, concentrated-delegated-payment, concentrated-credit-forfeiture, concentrated-observation-split, concentrated-observation-unified, range-campaign-split, range-campaign-unified, extension-campaign-child, extension-campaign-type, concentrated-position-migration, concentrated-position-migration-split, concentrated-position-migration-unified, split-route, route-hook-child, route-hook-receipt, mixed-pool-route, mixed-pool-route-unified, mixed-pool-split-route, mixed-pool-split-route-unified, fee-tiers, fee-treasury, fee-extension, hook-lifecycle-child, hook-lifecycle-type, inventory-settlement, inventory-liquidity, inventory-return-deltas, inventory-deferred-rebates, inventory-permission-updates, inventory-shares, native-settlement, native-pool, fiber-rfq-rebalance, native-claim-campaign, native-pool-retirement, native-pool-atomic-retirement, native-pool-storage, backed-claims, claim-swap-batch, mixed-claim-swap, claim-native-route, native-mixed-claim-swap, native-mixed-claim-sweep, native-mixed-sweep-recovery, concentrated-claim-batch, concentrated-governed-fees, concentrated-protocol-treasury, concentrated-independent-treasury, concentrated-protocol-claims, concentrated-independent-claims, liquidity-migration, authorized-pool-migration, temporal, wallet-deadlines, lp-portfolio, signed-intent, signed-batch-intent, signed-claim-intent, signed-native-claim-intent, signed-position-intent or work-order-recipe"),
                    }
                }
                "--profile" => {
                    value.second = match next.as_str() {
                        "reference" => false,
                        "second" => true,
                        _ => bail!("profile must be reference or second"),
                    }
                }
                _ => bail!("unknown option {argument}"),
            }
        }
        if value.observe_index && !value.operations {
            bail!("--observe-index requires the operations reorg fixture");
        }
        if value.extension_campaign_seed.is_some() && !value.extension_campaign {
            bail!("--extension-campaign-seed requires an extension-campaign lane");
        }
        if value.route_campaign_seed.is_some() && !value.mixed_pool_route.is_some_and(concentrated::MixedRouteLane::campaign) {
            bail!("--route-campaign-seed requires a route-campaign lane");
        }
        if value.migration_campaign_seed.is_some() && !value.concentrated_migration.is_some_and(concentrated::MigrationLane::campaign)
        {
            bail!("--migration-campaign-seed requires a migration-campaign lane");
        }
        if value.migration_position_dispatch.is_some() && value.concentrated_migration.is_none() {
            bail!("--migration-position-dispatch requires a Position migration lane");
        }
        if value.range_campaign_seed.is_some() && !value.range_campaign {
            bail!("--range-campaign-seed requires a range-campaign lane");
        }
        if value.native_campaign_seed.is_some() && !value.native_claim_campaign {
            bail!("--native-campaign-seed requires --lane native-claim-campaign");
        }
        if value.observe_history && !value.operations {
            bail!("--observe-history requires the operations reorg fixture");
        }
        if (value.operations
            || value.concentrated
            || value.concentrated_migration.is_some()
            || value.split_route
            || value.mixed_pool_route.is_some()
            || value.fee_tiers
            || value.fee_treasury.is_some()
            || value.inventory
            || value.native_settlement
            || value.native_pool
            || value.native_claim_campaign
            || value.native_pool_retirement.is_some()
            || value.native_pool_storage
            || value.backed_claims
            || value.policy_migration
            || value.migration
            || value.temporal
            || value.lp_portfolio
            || value.signed_intent
            || value.signed_claim_intent
            || value.signed_position_intent)
            && (value.second || value.fee != 30 || value.nonce != 1 || value.a != 100_000 || value.b != 500_000)
        {
            bail!("{} uses fixed fixture profiles", value.lane());
        }
        if (value.signed_intent || value.signed_claim_intent || value.signed_position_intent) != value.bip340_elf.is_some() {
            bail!("Use --bip340-elf with a signed-intent, signed-batch-intent, wallet-deadlines, signed-claim-intent, signed-native-claim-intent or signed-position-intent lane");
        }
        value.bip340_elf = value.bip340_elf.map(fs::canonicalize).transpose()?;
        ensure!(value.fiber_rfq_rebalance == value.fiber_runtime.is_some(), "use --fiber-runtime with --lane fiber-rfq-rebalance");
        value.fiber_runtime = value.fiber_runtime.map(fs::canonicalize).transpose()?;
        value.ckb_repo = fs::canonicalize(value.ckb_repo)?;
        value.ckb_bin = fs::canonicalize(value.ckb_bin)?;
        value.cellc = fs::canonicalize(value.cellc)?;
        fs::create_dir_all(&value.run)?;
        value.run = fs::canonicalize(value.run)?;
        value.cellc_origin = value.cellc.clone();
        let toolchain = value.run.join("toolchain");
        fs::create_dir_all(&toolchain)?;
        let snapshot = toolchain.join("cellc");
        // Hold the source inode open while copying: another Cargo process may
        // replace the active target path, but cannot change this opened input.
        let mut source = fs::File::open(&value.cellc_origin)?;
        let mut destination = fs::OpenOptions::new().write(true).create_new(true).open(&snapshot)?;
        std::io::copy(&mut source, &mut destination)?;
        destination.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&snapshot, fs::Permissions::from_mode(0o500))?;
        }
        #[cfg(not(unix))]
        fs::set_permissions(&snapshot, source.metadata()?.permissions())?;
        fs::File::open(&toolchain)?.sync_all()?;
        value.cellc = snapshot;
        value.cellc_snapshot_hash = file_hash(&value.cellc)?;
        let pin: Value = serde_json::from_slice(&fs::read(value.root.join("scripts/ckb_acceptance_pin.json"))?)?;
        let (revision, version) = if value.fiber_rfq_rebalance {
            (fiber_inventory::CKB_REVISION, "0.210.0")
        } else {
            (
                pin["revision"].as_str().context("CKB revision pin missing")?,
                pin["version"].as_str().context("CKB version pin missing")?,
            )
        };
        let head = Command::new("git").arg("-C").arg(&value.ckb_repo).args(["rev-parse", "HEAD"]).output()?;
        ensure!(
            head.status.success() && String::from_utf8(head.stdout)?.trim() == revision,
            "CKB checkout does not match the tracked acceptance pin"
        );
        let binary = Command::new(&value.ckb_bin).arg("--version").output()?;
        let binary_version = String::from_utf8(binary.stdout)?;
        let expected = format!("ckb {version} ({} ", &revision[..7]);
        if !binary.status.success() || !binary_version.starts_with(&expected) {
            bail!("CKB binary --version does not match the tracked acceptance pin");
        }
        Ok(value)
    }

    fn lane(&self) -> &'static str {
        if self.work_order_recipe {
            "work-order-recipe"
        } else if self.fiber_rfq_rebalance {
            "fiber-rfq-rebalance"
        } else if self.funded_position_genesis {
            "concentrated-funded-genesis"
        } else if self.extension_campaign {
            if matches!(self.concentrated_wallet_settlement, Some(ConcentratedWalletSettlement::MixedExtensionPairChild)) {
                "extension-campaign-child"
            } else {
                "extension-campaign-type"
            }
        } else if self.range_campaign {
            if self.unified_range_receipt {
                "range-campaign-unified"
            } else {
                "range-campaign-split"
            }
        } else if self.price_observation {
            if self.unified_range_receipt {
                "concentrated-observation-unified"
            } else {
                "concentrated-observation-split"
            }
        } else if let Some(settlement) = self.concentrated_wallet_settlement {
            settlement.lane()
        } else if self.concentrated && self.unified_range_receipt {
            "concentrated-unified"
        } else if let Some(lane) = self.concentrated_migration {
            lane.name()
        } else if self.concentrated {
            "concentrated-pool"
        } else if self.native_settlement {
            "native-settlement"
        } else if self.native_claim_campaign {
            "native-claim-campaign"
        } else if self.native_pool {
            "native-pool"
        } else if let Some(design) = self.native_pool_retirement {
            design.lane()
        } else if self.native_pool_storage {
            "native-pool-storage"
        } else if let Some(batch) = self.claim_swap_batch {
            batch.lane()
        } else if self.backed_claims {
            "backed-claims"
        } else if self.policy_migration {
            "authorized-pool-migration"
        } else if self.migration {
            "liquidity-migration"
        } else if self.signed_position_intent {
            "signed-position-intent"
        } else if self.native_claim_intent {
            "signed-native-claim-intent"
        } else if self.signed_claim_intent {
            "signed-claim-intent"
        } else if self.batch_intent {
            "signed-batch-intent"
        } else if self.wallet_deadlines {
            "wallet-deadlines"
        } else if self.signed_intent {
            "signed-intent"
        } else if self.temporal {
            "temporal"
        } else if self.lp_portfolio {
            "lp-portfolio"
        } else if self.split_route {
            "split-route"
        } else if let Some(delivery) = self.route_hook {
            delivery.lane()
        } else if let Some(lane) = self.mixed_pool_route {
            lane.name()
        } else if self.fee_tiers {
            "fee-tiers"
        } else if let Some(lane) = self.fee_treasury {
            lane.name()
        } else if let Some(route) = self.hook_lifecycle {
            route.name()
        } else if self.inventory_shares {
            "inventory-shares"
        } else if self.inventory_return_deltas {
            "inventory-return-deltas"
        } else if self.inventory_deferred_rebates {
            "inventory-deferred-rebates"
        } else if self.inventory_permission_updates {
            "inventory-permission-updates"
        } else if self.inventory_liquidity {
            "inventory-liquidity"
        } else if self.inventory {
            "inventory-settlement"
        } else if self.operations {
            "operations"
        } else if self.c4 {
            "complete-c4"
        } else if self.include_orders {
            "complete"
        } else {
            "pool-route"
        }
    }
}
fn file_hash(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hash = ckb_hash::new_blake2b();
    let mut buffer = [0u8; 65536];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    let mut digest = [0u8; 32];
    hash.finalize(&mut digest);
    Ok(backend::prefixed(&digest))
}

fn running_application_hash() -> Result<String> {
    // The target/debug path may be replaced by another Cargo build while this
    // process runs. Linux exposes the actual running executable inode here.
    #[cfg(target_os = "linux")]
    {
        file_hash(Path::new("/proc/self/exe"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        file_hash(&std::env::current_exe()?)
    }
}

fn application_source_hashes() -> Value {
    // Compile-time inputs identify the actual application used by this binary,
    // including its reused quote/recovery modules, even in a dirty checkout.
    let sources = [
        ("finance_node/packing.rs", include_str!("finance_node/packing.rs")),
        ("finance_node/backed_claims.rs", include_str!("finance_node/backed_claims.rs")),
        ("finance_node/wallet_deadlines.rs", include_str!("finance_node/wallet_deadlines.rs")),
        ("finance_node/work_order_recipe.rs", include_str!("finance_node/work_order_recipe.rs")),
        ("examples/recipe-work-order/Cell.toml", include_str!("../../recipe-work-order/Cell.toml")),
        ("examples/recipe-work-order/src/main.cell", include_str!("../../recipe-work-order/src/main.cell")),
        ("finance_node/claim_swap_batch.rs", include_str!("finance_node/claim_swap_batch.rs")),
        ("finance_node/claim_swap_recipe.rs", include_str!("finance_node/claim_swap_recipe.rs")),
        ("finance_node/recipe_builder.rs", include_str!("finance_node/recipe_builder.rs")),
        ("finance_node/recipe_draft.rs", include_str!("finance_node/recipe_draft.rs")),
        ("protocol_bundle/recipe.rs", include_str!("../../../src/protocol_bundle/recipe.rs")),
        ("protocol_bundle/recipe/results.rs", include_str!("../../../src/protocol_bundle/recipe/results.rs")),
        ("finance_node/mixed_claim_swap.rs", include_str!("finance_node/mixed_claim_swap.rs")),
        ("finance_client/claim_swap_plan.rs", include_str!("../../finance_client/claim_swap_plan.rs")),
        ("finance_node/claim_pool_recipe.rs", include_str!("finance_node/claim_pool_recipe.rs")),
        ("finance_node/claim_lifecycle_recipe.rs", include_str!("finance_node/claim_lifecycle_recipe.rs")),
        ("finance_node/native_claims.rs", include_str!("finance_node/native_claims.rs")),
        ("finance_node/native_pool_recipe.rs", include_str!("finance_node/native_pool_recipe.rs")),
        ("finance_node/native_pool_swaps.rs", include_str!("finance_node/native_pool_swaps.rs")),
        ("finance_client/claim_accounting.rs", include_str!("../../finance_client/claim_accounting.rs")),
        ("finance_client/claim_cells.rs", include_str!("../../finance_client/claim_cells.rs")),
        ("finance_node.rs", include_str!("finance_node.rs")),
        ("finance_node/backend.rs", include_str!("finance_node/backend.rs")),
        ("finance_node/fiber_inventory.rs", include_str!("finance_node/fiber_inventory.rs")),
        ("fiber-adapter/examples/finance_rfq.rs", include_str!("../../../crates/cellscript-fiber-adapter/examples/finance_rfq.rs")),
        ("support/frozen_artifact.rs", include_str!("support/frozen_artifact.rs")),
        ("finance_node/bundle.rs", include_str!("finance_node/bundle.rs")),
        ("finance_node/concentrated.rs", include_str!("finance_node/concentrated.rs")),
        ("finance_node/concentrated_funded_genesis.rs", include_str!("finance_node/concentrated_funded_genesis.rs")),
        ("finance_node/concentrated_price_observation.rs", include_str!("finance_node/concentrated_price_observation.rs")),
        ("finance_node/concentrated_price_escrow.rs", include_str!("finance_node/concentrated_price_escrow.rs")),
        ("finance_node/concentrated_extension_campaign.rs", include_str!("finance_node/concentrated_extension_campaign.rs")),
        ("tests/support/finance_extension_campaign.mjs", concentrated::EXTENSION_CAMPAIGN_ORACLE),
        ("finance_node/concentrated_campaign.rs", include_str!("finance_node/concentrated_campaign.rs")),
        ("finance_client/concentrated_campaign.rs", include_str!("../../finance_client/concentrated_campaign.rs")),
        ("tests/support/finance_concentrated_campaign.mjs", concentrated_campaign::ORACLE),
        ("tests/support/finance_concentrated_reference_math.mjs", concentrated_campaign::REFERENCE_MATH),
        ("tests/support/finance_mixed_route_campaign.mjs", concentrated::ROUTE_CAMPAIGN_ORACLE),
        ("tests/support/finance_position_migration_campaign.mjs", concentrated::MIGRATION_CAMPAIGN_ORACLE),
        ("finance_node/concentrated_multiple_positions.rs", include_str!("finance_node/concentrated_multiple_positions.rs")),
        ("finance_node/fee_tiers.rs", include_str!("finance_node/fee_tiers.rs")),
        ("finance_node/fee_treasury.rs", include_str!("finance_node/fee_treasury.rs")),
        ("finance_node/hook_lifecycle.rs", include_str!("finance_node/hook_lifecycle.rs")),
        ("finance_node/hook_lifecycle_recipe.rs", include_str!("finance_node/hook_lifecycle_recipe.rs")),
        ("finance_client/hook_lifecycle_deployment.rs", include_str!("../../finance_client/hook_lifecycle_deployment.rs")),
        ("finance_node/fee_treasury/extension.rs", include_str!("finance_node/fee_treasury/extension.rs")),
        ("finance_node/fee_treasury/recipe.rs", include_str!("finance_node/fee_treasury/recipe.rs")),
        ("finance_client/fee_claims.rs", include_str!("../../finance_client/fee_claims.rs")),
        ("finance_client/fee_deployment.rs", include_str!("../../finance_client/fee_deployment.rs")),
        ("finance_client/swap_fees.rs", include_str!("../../finance_client/swap_fees.rs")),
        ("finance_node/history_observation.rs", include_str!("finance_node/history_observation.rs")),
        ("finance_node/index_observation.rs", include_str!("finance_node/index_observation.rs")),
        ("finance_node/inventory.rs", include_str!("finance_node/inventory.rs")),
        ("finance_node/inventory_liquidity.rs", include_str!("finance_node/inventory_liquidity.rs")),
        ("finance_node/inventory_returns.rs", include_str!("finance_node/inventory_returns.rs")),
        ("finance_node/inventory_recipe.rs", include_str!("finance_node/inventory_recipe.rs")),
        ("finance_node/inventory_deferred.rs", include_str!("finance_node/inventory_deferred.rs")),
        ("finance_node/inventory_governed.rs", include_str!("finance_node/inventory_governed.rs")),
        ("finance_node/inventory_shares.rs", include_str!("finance_node/inventory_shares.rs")),
        ("finance_client/inventory_curve.rs", include_str!("../../finance_client/inventory_curve.rs")),
        ("finance_client/inventory_route.rs", include_str!("../../finance_client/inventory_route.rs")),
        ("finance_client/inventory_deployment.rs", include_str!("../../finance_client/inventory_deployment.rs")),
        ("finance_client/deferred_rebate.rs", include_str!("../../finance_client/deferred_rebate.rs")),
        ("finance_client/inventory_permissions.rs", include_str!("../../finance_client/inventory_permissions.rs")),
        (
            "finance/inventory-settlement/controller-template.cell",
            include_str!("../../finance/inventory-settlement/controller-template.cell"),
        ),
        ("finance_node/migration.rs", include_str!("finance_node/migration.rs")),
        ("finance_node/migration_recipe.rs", include_str!("finance_node/migration_recipe.rs")),
        ("finance_node/migration_policy.rs", include_str!("finance_node/migration_policy.rs")),
        ("finance_node/native_settlement.rs", include_str!("finance_node/native_settlement.rs")),
        ("finance_node/native_pool.rs", include_str!("finance_node/native_pool.rs")),
        ("finance_node/native_mixed_swap.rs", include_str!("finance_node/native_mixed_swap.rs")),
        ("finance_node/native_mixed_recipe.rs", include_str!("finance_node/native_mixed_recipe.rs")),
        ("finance_node/native_mixed_recovery.rs", include_str!("finance_node/native_mixed_recovery.rs")),
        ("finance_client/wallet_sweep.rs", include_str!("../../finance_client/wallet_sweep.rs")),
        ("finance_node/native_pool_retirement.rs", include_str!("finance_node/native_pool_retirement.rs")),
        ("finance_node/native_pool_retirement_recipe.rs", include_str!("finance_node/native_pool_retirement_recipe.rs")),
        ("finance_node/native_pool_storage.rs", include_str!("finance_node/native_pool_storage.rs")),
        ("finance_node/native_pool_storage_recipe.rs", include_str!("finance_node/native_pool_storage_recipe.rs")),
        ("finance_node/native_claim_campaign.rs", include_str!("finance_node/native_claim_campaign.rs")),
        ("finance_client/native_claim_campaign.rs", include_str!("../../finance_client/native_claim_campaign.rs")),
        ("tests/support/finance_model.mjs", native_claim_plan::ORACLE),
        ("finance_client/native_pool.rs", include_str!("../../finance_client/native_pool.rs")),
        ("finance_client/native_pool_storage.rs", include_str!("../../finance_client/native_pool_storage.rs")),
        ("finance_node/protocol.rs", include_str!("finance_node/protocol.rs")),
        ("finance_node/pool_operation_recipe.rs", include_str!("finance_node/pool_operation_recipe.rs")),
        ("finance_node/order.rs", include_str!("finance_node/order.rs")),
        ("finance_node/order_composition_recipe.rs", include_str!("finance_node/order_composition_recipe.rs")),
        ("finance_node/order_recipe.rs", include_str!("finance_node/order_recipe.rs")),
        ("finance_node/operations.rs", include_str!("finance_node/operations.rs")),
        ("finance_node/operations_limits.rs", include_str!("finance_node/operations_limits.rs")),
        ("finance_node/pool_discovery.rs", include_str!("finance_node/pool_discovery.rs")),
        ("finance_node/route.rs", include_str!("finance_node/route.rs")),
        ("finance_node/funded_route_recipe.rs", include_str!("finance_node/funded_route_recipe.rs")),
        ("finance_node/split_route.rs", include_str!("finance_node/split_route.rs")),
        ("finance_node/route_guard.rs", include_str!("finance_node/route_guard.rs")),
        ("finance_client/route_hook.rs", include_str!("../../finance_client/route_hook.rs")),
        ("finance_node/signed_intent.rs", include_str!("finance_node/signed_intent.rs")),
        ("finance_node/signed_intent_recipe.rs", include_str!("finance_node/signed_intent_recipe.rs")),
        ("finance_node/signed_batch.rs", include_str!("finance_node/signed_batch.rs")),
        ("finance_node/signed_claim.rs", include_str!("finance_node/signed_claim.rs")),
        ("finance_node/signed_native_claim.rs", include_str!("finance_node/signed_native_claim.rs")),
        ("finance_client/signed_claim_intent.rs", include_str!("../../finance_client/signed_claim_intent.rs")),
        ("finance_node/concentrated_position_intent.rs", include_str!("finance_node/concentrated_position_intent.rs")),
        ("finance_node/concentrated_position_migration.rs", include_str!("finance_node/concentrated_position_migration.rs")),
        ("finance_node/concentrated_migration_recipe.rs", include_str!("finance_node/concentrated_migration_recipe.rs")),
        ("finance_node/concentrated_migration_campaign.rs", include_str!("finance_node/concentrated_migration_campaign.rs")),
        ("finance_node/mixed_pool_route.rs", include_str!("finance_node/mixed_pool_route.rs")),
        ("finance_node/mixed_route_transaction.rs", include_str!("finance_node/mixed_route_transaction.rs")),
        ("finance_node/mixed_route_recipe.rs", include_str!("finance_node/mixed_route_recipe.rs")),
        ("finance_node/mixed_route_campaign.rs", include_str!("finance_node/mixed_route_campaign.rs")),
        ("finance_client/concentrated_position_migration.rs", include_str!("../../finance_client/concentrated_position_migration.rs")),
        ("finance_client/signed_position_intent.rs", include_str!("../../finance_client/signed_position_intent.rs")),
        ("finance_client/signed_intent.rs", include_str!("../../finance_client/signed_intent.rs")),
        ("finance_node/temporal.rs", include_str!("finance_node/temporal.rs")),
        ("finance_node/portfolio.rs", include_str!("finance_node/portfolio.rs")),
        ("finance_node/share_holdings_recipe.rs", include_str!("finance_node/share_holdings_recipe.rs")),
        ("finance_node/settlement.rs", include_str!("finance_node/settlement.rs")),
        ("finance_node/allocation.rs", include_str!("finance_node/allocation.rs")),
        ("finance_node/resource_limits.rs", include_str!("finance_node/resource_limits.rs")),
        ("finance_client/quote.rs", include_str!("../../finance_client/quote.rs")),
        ("finance_client/recovery.rs", include_str!("../../finance_client/recovery.rs")),
        ("finance_client/journal.rs", include_str!("../../finance_client/journal.rs")),
        ("finance_client/cell_index.rs", include_str!("../../finance_client/cell_index.rs")),
        ("finance_client/cell_index_checkpoint.rs", include_str!("../../finance_client/cell_index_checkpoint.rs")),
        ("finance_client/cell_index_rpc.rs", include_str!("../../finance_client/cell_index_rpc.rs")),
        ("finance_client/cell_index_recovery.rs", include_str!("../../finance_client/cell_index_recovery.rs")),
        ("finance_client/concentrated_pool.rs", include_str!("../../finance_client/concentrated_pool.rs")),
        ("finance_client/concentrated_pool_catalog.rs", include_str!("../../finance_client/concentrated_pool_catalog.rs")),
        ("finance_client/concentrated_extension_quotes.rs", include_str!("../../finance_client/concentrated_extension_quotes.rs")),
        ("finance_client/concentrated_fee_quotes.rs", include_str!("../../finance_client/concentrated_fee_quotes.rs")),
        ("finance_client/concentrated_pair_quotes.rs", include_str!("../../finance_client/concentrated_pair_quotes.rs")),
        ("finance_client/live_settlement_cells.rs", include_str!("../../finance_client/live_settlement_cells.rs")),
        ("finance_client/concentrated_position_fees.rs", include_str!("../../finance_client/concentrated_position_fees.rs")),
        ("finance_client/concentrated_extension_pair.rs", include_str!("../../finance_client/concentrated_extension_pair.rs")),
        ("finance_client/concentrated_ordered_batch.rs", include_str!("../../finance_client/concentrated_ordered_batch.rs")),
        ("finance_client/concentrated_multi_batch.rs", include_str!("../../finance_client/concentrated_multi_batch.rs")),
        ("finance_client/concentrated_multi_batch_quotes.rs", include_str!("../../finance_client/concentrated_multi_batch_quotes.rs")),
        ("finance_client/concentrated_history.rs", include_str!("../../finance_client/concentrated_history.rs")),
        ("finance_client/pool_history.rs", include_str!("../../finance_client/pool_history.rs")),
        ("finance_client/price_consumer.rs", include_str!("../../finance_client/price_consumer.rs")),
        ("finance_client/observation_quote.rs", include_str!("../../finance_client/observation_quote.rs")),
        ("finance_client/price_history.rs", include_str!("../../finance_client/price_history.rs")),
        ("finance_client/price_history_cache.rs", include_str!("../../finance_client/price_history_cache.rs")),
        ("finance_client/native_capacity.rs", include_str!("../../finance_client/native_capacity.rs")),
        ("finance_client/liquidity_migration.rs", include_str!("../../finance_client/liquidity_migration.rs")),
        ("finance_node/migration_repeated.rs", include_str!("finance_node/migration_repeated.rs")),
        ("finance_node/migration_target.rs", include_str!("finance_node/migration_target.rs")),
        ("finance_client/settlement_batch.rs", include_str!("../../finance_client/settlement_batch.rs")),
        ("finance_client/time_observation.rs", include_str!("../../finance_client/time_observation.rs")),
        ("finance_client/share_portfolio.rs", include_str!("../../finance_client/share_portfolio.rs")),
        ("finance_client/route_search.rs", include_str!("../../finance_client/route_search.rs")),
        ("finance_client/governed_route.rs", include_str!("../../finance_client/governed_route.rs")),
        ("finance_client/route_quote_rpc.rs", include_str!("../../finance_client/route_quote_rpc.rs")),
        ("finance_client/concentrated_positions.rs", include_str!("../../finance_client/concentrated_positions.rs")),
        ("finance_client/concentrated_range_settlement.rs", include_str!("../../finance_client/concentrated_range_settlement.rs")),
        ("finance_node/concentrated_range_recipe.rs", include_str!("finance_node/concentrated_range_recipe.rs")),
        ("finance_node/concentrated_range_settlement.rs", include_str!("finance_node/concentrated_range_settlement.rs")),
        ("finance_node/concentrated_swap_settlement.rs", include_str!("finance_node/concentrated_swap_settlement.rs")),
        ("finance_node/concentrated_two_owner.rs", include_str!("finance_node/concentrated_two_owner.rs")),
        ("finance_node/concentrated_wallet_recipe.rs", include_str!("finance_node/concentrated_wallet_recipe.rs")),
        ("finance_node/concentrated_ordered_batch.rs", include_str!("finance_node/concentrated_ordered_batch.rs")),
        ("finance_node/concentrated_multi_batch.rs", include_str!("finance_node/concentrated_multi_batch.rs")),
        ("finance_node/concentrated_multi_recipe.rs", include_str!("finance_node/concentrated_multi_recipe.rs")),
        ("finance_node/concentrated_claim_batch.rs", include_str!("finance_node/concentrated_claim_batch.rs")),
        ("finance_node/concentrated_claim_recipe.rs", include_str!("finance_node/concentrated_claim_recipe.rs")),
        ("finance_node/concentrated_extension_claims.rs", include_str!("finance_node/concentrated_extension_claims.rs")),
        ("finance_node/concentrated_extension_pair.rs", include_str!("finance_node/concentrated_extension_pair.rs")),
        ("finance_node/concentrated_governed_fees.rs", include_str!("finance_node/concentrated_governed_fees.rs")),
        ("finance_node/concentrated_extension.rs", include_str!("finance_node/concentrated_extension.rs")),
        ("finance_node/concentrated_fee_claims.rs", include_str!("finance_node/concentrated_fee_claims.rs")),
        ("finance_node/concentrated_fee_recipe.rs", include_str!("finance_node/concentrated_fee_recipe.rs")),
        ("finance_node/concentrated_fee_vault.rs", include_str!("finance_node/concentrated_fee_vault.rs")),
        ("finance_client/concentrated_swaps.rs", include_str!("../../finance_client/concentrated_swaps.rs")),
        ("finance_client/concentrated_tick_index.rs", include_str!("../../finance_client/concentrated_tick_index.rs")),
        ("finance_client/concentrated_tick_history.rs", include_str!("../../finance_client/concentrated_tick_history.rs")),
        ("finance_client/concentrated_tick_checkpoint.rs", include_str!("../../finance_client/concentrated_tick_checkpoint.rs")),
        ("finance_client/concentrated_tick_cache.rs", include_str!("../../finance_client/concentrated_tick_cache.rs")),
    ];
    sources
        .into_iter()
        .map(|(name, source)| (name.to_owned(), json!(backend::prefixed(&ckb_hash::blake2b_256(source.as_bytes())))))
        .collect()
}

fn original_observation(value: &Value) -> Result<cellscript_ckb_adapter::recovery::RecoveryObservation> {
    use cellscript_ckb_adapter::recovery::{RecoveryInclusion, RecoveryObservation, RecoveryRejectionStage};
    let status = &value["tx_status"];
    let hash = |value: &Value| -> Result<ckb_types::H256> {
        Ok(ckb_types::H256::from_slice(&hex::decode(value.as_str().context("missing observation hash")?.trim_start_matches("0x"))?)?)
    };
    let integer = |value: &Value| -> Result<u64> {
        Ok(u64::from_str_radix(value.as_str().context("missing observation quantity")?.trim_start_matches("0x"), 16)?)
    };
    Ok(match status["status"].as_str() {
        Some("pending" | "proposed") => RecoveryObservation::Pending,
        Some("committed") => RecoveryObservation::Included(RecoveryInclusion {
            block_hash: hash(&status["block_hash"])?,
            block_number: integer(&status["block_number"])?,
            transaction_index: u32::try_from(integer(&status["tx_index"])?)?,
        }),
        Some("rejected") => RecoveryObservation::Rejected {
            stage: RecoveryRejectionStage::TransactionStatus,
            reason: status["reason"].as_str().unwrap_or("node rejected without a reason").into(),
        },
        Some("unknown") | None => RecoveryObservation::Unknown,
        Some(other) => bail!("unsupported actual node transaction status {other}"),
    })
}

struct OriginalOutcome {
    points: Vec<ckb_types::packed::OutPoint>,
    hash: ckb_types::H256,
    preflight: Value,
}

fn unknown_original(
    node: &mut backend::Backend,
    programs: &protocol::Programs,
    candidate: &recipe_builder::ComparedCandidate,
    pool: &protocol::Pool,
    wallet: &protocol::Wallet,
    minimum_received: u128,
) -> Result<OriginalOutcome> {
    use cellscript_ckb_adapter::recovery::{RecoveryPolicy, RecoveryState, RecoverySubject};
    use recovery::{
        AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters, FinanceJournal, FinanceRecovery,
        FinanceRecoverySession,
    };
    let owner = node.owner(wallet.key);
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: ckb_types::H256::from(ckb_hash::blake2b_256(
            [b"finance-node-original-swap-v1".as_slice(), pool.identity.calc_script_hash().as_slice()].concat(),
        )),
        operation: "swap-a-for-b".into(),
        owner: owner.clone(),
        recipient: owner,
        debits: vec![
            AssetAmountBound { asset: pool.assets[0].clone(), encoding: AmountEncoding::U128Le, amount: 1000 },
            AssetAmountBound { asset: pool.assets[1].clone(), encoding: AmountEncoding::U128Le, amount: 0 },
        ],
        credits: vec![AssetAmountBound { asset: pool.assets[1].clone(), encoding: AmountEncoding::U128Le, amount: minimum_received }],
        subjects: vec![RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())],
        maximum_fee_shannons: backend::FEE,
        maximum_capacity_debit_shannons: backend::FEE,
        maximum_occupied_capacity_shannons: 100 * backend::CELL_CAPACITY,
    })?;
    let genesis = ckb_types::H256::from(node.network_domain);
    let policy = RecoveryPolicy { maximum_rebuilds: 1, maximum_observations: 8, required_confirmations: 2 };
    let journal = FinanceJournal::new(node.run_dir.join("journal"))?;
    let mut client = match FinanceRecovery::start_or_resume(intent.clone(), node.chain.clone(), genesis.clone(), policy, &journal)? {
        FinanceRecoverySession::Fresh(client) => client,
        FinanceRecoverySession::ObservationOnly(_) => bail!("new node exercise unexpectedly reused a recorded operation"),
    };
    let prepared = candidate.prepare(node, &programs.all())?;
    client.prepare(prepared.candidate(), &prepared.observed_inputs)?;
    let (signed, signing) = candidate.sign(node, &programs.all(), &prepared)?;
    client.bind_signed(&signed, &signing)?;
    let acceptance = cellscript_ckb_adapter::CkbSdkAcceptance::new(&node.rpc);
    let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
    let tx_pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
    let preflight = serde_json::to_value(&tx_pool)?;
    let durable = client.begin_submission(&tx_pool, &journal)?;
    let started = Instant::now();
    let actual_ack = acceptance.submit_signed_protocol_bundle(&signed, &signing, &tx_pool)?;
    let send_ms = started.elapsed().as_secs_f64() * 1000.0;
    // Deliberate caller fault injection after a REAL accepted send. This is
    // not presented as an organically observed network RPC timeout.
    client.submission_unknown()?;
    drop(client);
    let mut observer = match FinanceRecovery::start_or_resume(intent, node.chain.clone(), genesis.clone(), policy, &journal)? {
        FinanceRecoverySession::ObservationOnly(observer) => observer,
        FinanceRecoverySession::Fresh(_) => bail!("journal restart regained economic execution rights"),
    };
    let hash = observer.original_transaction_hash().clone();
    let before = node.node.rpc("get_transaction", vec![json!(backend::prefixed(hash.as_bytes()))])?;
    observer.observe_transaction(&node.chain, &genesis, &hash, serde_json::from_value(before.clone())?)?;
    let points=node.complete_submitted(&signed,"builder-a-swap-after-discarded-send-ack",json!({"formal_bundle":prepared.report,"signing":signing,"signed_node_execution":dry,"tx_pool":tx_pool,"actual_successful_send_ack":actual_ack,"send_ms":send_ms}))?;
    candidate.record(node, &prepared)?;
    let after = node.node.rpc("get_transaction", vec![json!(backend::prefixed(hash.as_bytes()))])?;
    observer.observe_transaction(&node.chain, &genesis, &hash, serde_json::from_value(after.clone())?)?;
    node.node.rpc("generate_block", vec![])?;
    let tip = node.node.rpc("get_tip_header", vec![])?;
    let tip_number = u64::from_str_radix(tip["number"].as_str().context("tip number missing")?.trim_start_matches("0x"), 16)?;
    let tip_hash =
        ckb_types::H256::from_slice(&hex::decode(tip["hash"].as_str().context("tip hash missing")?.trim_start_matches("0x"))?)?;
    let refreshed = node.node.rpc("get_transaction", vec![json!(backend::prefixed(hash.as_bytes()))])?;
    let observed =
        observer.observe_confirmation(&node.chain, &genesis, &hash, serde_json::from_value(refreshed)?, tip_hash, tip_number)?;
    if observer.state() != RecoveryState::Confirmed {
        bail!("original transaction required depth not observed");
    }
    node.records.push(json!({"case":"durable-unknown-submission-follows-original-actual-node-transaction","status":"original-committed-depth-observed",
        "fault_injection":"discarded-successful-send-acknowledgement; not an observed RPC timeout","journal":durable,"before_mining":before,"after_commit":after,
        "original_transaction_hash":backend::prefixed(hash.as_bytes()),"confirmation_count":observed.confirmation_count,"required_confirmations":observed.required_confirmation_count,
        "observations":observer.observations(),"new_economic_operation_executed":false,"signer_called_after_restart":false,"finality_claim":"bounded-observation-not-absolute-finality"}));
    Ok(OriginalOutcome { points, hash, preflight })
}

fn checked_operation(
    node: &mut backend::Backend,
    programs: &protocol::Programs,
    prepared: &bundle::Prepared,
    intent: recovery::FinanceIntent,
    name: &str,
) -> Result<Vec<ckb_types::packed::OutPoint>> {
    checked_operation_with_budget(node, programs, prepared, intent, name, None)
}

struct CommitBudget {
    cycles: u64,
    transaction_bytes: usize,
    witness_bytes: usize,
}

impl CommitBudget {
    fn check(&self, transaction: &ckb_types::core::TransactionView, cycles: u64) -> Result<()> {
        let witness_bytes = transaction.witnesses().into_iter().map(|witness| witness.raw_data().len()).sum::<usize>();
        let bytes = transaction.data().as_slice().len();
        anyhow::ensure!(
            cycles <= self.cycles && bytes <= self.transaction_bytes && witness_bytes <= self.witness_bytes,
            "signed transaction exceeds budget (cycles {cycles}/{}, bytes {bytes}/{}, witness bytes {witness_bytes}/{})",
            self.cycles,
            self.transaction_bytes,
            self.witness_bytes
        );
        Ok(())
    }
}

fn checked_operation_with_budget(
    node: &mut backend::Backend,
    programs: &protocol::Programs,
    prepared: &bundle::Prepared,
    intent: recovery::FinanceIntent,
    name: &str,
    budget: Option<CommitBudget>,
) -> Result<Vec<ckb_types::packed::OutPoint>> {
    checked_operation_for_programs(node, &programs.all(), prepared, intent, name, budget, None)
}

fn checked_operation_for_programs(
    node: &mut backend::Backend,
    programs: &[&backend::Program],
    prepared: &bundle::Prepared,
    intent: recovery::FinanceIntent,
    name: &str,
    budget: Option<CommitBudget>,
    reference: Option<&ckb_types::core::TransactionView>,
) -> Result<Vec<ckb_types::packed::OutPoint>> {
    let operation_started = Instant::now();
    let journal = recovery::FinanceJournal::new(node.run_dir.join("journal"))?;
    let policy =
        cellscript_ckb_adapter::recovery::RecoveryPolicy { maximum_rebuilds: 1, maximum_observations: 8, required_confirmations: 1 };
    let mut client = match recovery::FinanceRecovery::start_or_resume(
        intent,
        node.chain.clone(),
        ckb_types::H256::from(node.network_domain),
        policy,
        &journal,
    )? {
        recovery::FinanceRecoverySession::Fresh(client) => client,
        recovery::FinanceRecoverySession::ObservationOnly(_) => bail!("existing operation must be observed rather than re-executed"),
    };
    client.prepare(prepared.candidate(), &prepared.observed_inputs)?;
    let recovery_prepare_ms = operation_started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let (signed, signing) = match reference {
        Some(reference) => recipe_builder::Candidate::sign_compared(node, programs, prepared, reference)?,
        None => prepared.sign(programs, node)?,
    };
    client.bind_signed(&signed, &signing)?;
    let sign_ms = started.elapsed().as_secs_f64() * 1000.0;
    let acceptance = cellscript_ckb_adapter::CkbSdkAcceptance::new(&node.rpc);
    let started = Instant::now();
    let dry = acceptance.dry_run_signed_protocol_bundle(&signed, &prepared.materialization, &signing)?;
    if let Some(limit) = &budget {
        limit.check(&signed, dry.aggregate_cycles)?;
    }
    let execution_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let pool = acceptance.test_signed_protocol_bundle(&signed, &prepared.materialization, &signing, &dry)?;
    if budget.is_some_and(|limit| pool.tx_pool_cycles > limit.cycles) {
        bail!("pool admission cycles are outside the quoted budget");
    }
    let tx_pool_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let durable = client.begin_submission(&pool, &journal)?;
    let journal_ms = started.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let submission = acceptance.submit_signed_protocol_bundle(&signed, &signing, &pool)?;
    client.submitted(&submission)?;
    let send_ms = started.elapsed().as_secs_f64() * 1000.0;
    let points=node.complete_submitted(&signed,name,json!({"formal_bundle":prepared.report,"signing":signing,"signed_node_execution":dry,"tx_pool":pool,"submission":submission,"journal":durable}))?;
    let started = Instant::now();
    let confirmed = cellscript_ckb_adapter::CkbSdkAcceptance::new(&node.rpc).wait_for_protocol_bundle_confirmation(
        &submission,
        &prepared.materialization,
        1,
        8,
        50,
    )?;
    client.confirmed(&confirmed)?;
    node.records.last_mut().context("missing committed case")?["checked_confirmation"] = serde_json::to_value(confirmed)?;
    node.records.last_mut().context("missing committed case")?["client_timings_ms"] = json!({"intent_recovery_prepare":recovery_prepare_ms,
        "sdk_sign_and_receipt":sign_ms,"signed_execution_rpc_and_receipt":execution_ms,"tx_pool_rpc_and_receipt":tx_pool_ms,
        "durable_journal":journal_ms,"submission_rpc_and_receipt":send_ms,"canonical_confirmation_rpc":started.elapsed().as_secs_f64()*1000.0,
        "operation_after_materialization":operation_started.elapsed().as_secs_f64()*1000.0,
        "measurement_scope":"one-real-run-per-case-including-explicit-example-mining; not-a-latency-percentile"});
    Ok(points)
}

fn operation_id(label: &str, pool: &protocol::Pool) -> ckb_types::H256 {
    ckb_types::H256::from(ckb_hash::blake2b_256(
        [label.as_bytes(), pool.identity.calc_script_hash().as_slice(), &pool.revision.to_le_bytes()].concat(),
    ))
}

fn consolidate_wallet(
    programs: &protocol::Programs,
    node: &mut backend::Backend,
    wallet: &mut protocol::Wallet,
    assets: &[ckb_types::packed::Script; 2],
) -> Result<()> {
    use recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters};
    let owner = node.owner(wallet.key);
    let mut inputs = vec![wallet.funding()?];
    let mut amounts = [0u128; 2];
    let mut witnesses = vec![ckb_types::packed::WitnessArgs::default()];
    for (index, asset) in assets.iter().enumerate() {
        let mut points = node
            .live
            .iter()
            .filter(|(_, (output, _))| output.lock() == owner && output.type_().to_opt().as_ref() == Some(asset))
            .map(|(point, _)| point.clone())
            .collect::<Vec<_>>();
        points.sort_by(|a, b| a.as_slice().cmp(b.as_slice()));
        if points.is_empty() {
            bail!("asset consolidation has no actual owner Cells");
        }
        for (position, point) in points.into_iter().enumerate() {
            let bytes = &node.live[&point].1;
            let amount = u128::from_le_bytes(bytes.as_ref().try_into().context("owner asset is not exact sixteen-byte amount")?);
            amounts[index] = amounts[index].checked_add(amount).context("consolidated asset overflow")?;
            inputs.push(point);
            witnesses.push(if position == 0 { programs.asset.witness(&[])? } else { ckb_types::packed::WitnessArgs::default() });
        }
    }
    let unsigned = node.build(
        &inputs,
        vec![
            protocol::token(programs, node, &assets[0], wallet.key, amounts[0])?,
            protocol::token(programs, node, &assets[1], wallet.key, amounts[1])?,
            backend::cell(owner.clone(), None, vec![]),
        ],
        2,
        witnesses,
    )?;
    let bound =
        |asset: &ckb_types::packed::Script| AssetAmountBound { asset: asset.clone(), encoding: AmountEncoding::U128Le, amount: 0 };
    let intent = FinanceIntent::new(FinanceIntentParameters {
        operation_id: ckb_types::H256::from(ckb_hash::blake2b_256(
            [b"consolidate-actual-owner-assets".as_slice(), unsigned.hash().as_slice()].concat(),
        )),
        operation: "consolidate-actual-owner-assets".into(),
        owner: owner.clone(),
        recipient: owner,
        debits: assets.iter().map(bound).collect(),
        credits: assets.iter().map(bound).collect(),
        subjects: assets.iter().cloned().map(cellscript_ckb_adapter::recovery::RecoverySubject::Type).collect(),
        maximum_fee_shannons: backend::FEE,
        maximum_capacity_debit_shannons: backend::FEE,
        maximum_occupied_capacity_shannons: 100 * backend::CELL_CAPACITY,
    })?;
    let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &unsigned)?;
    let points =
        checked_operation(node, programs, &prepared, intent, "actual-owner-consolidates-all-asset-cells-with-zero-net-spend")?;
    wallet.a = points[0].clone();
    wallet.b = points[1].clone();
    Ok(())
}

fn execute(options: &Options) -> Result<()> {
    let started = Instant::now();
    let (fee, a, b) = if options.inventory {
        (u64::from(inventory::RATE), 65, 90)
    } else if options.extension_campaign {
        (900, 0, 0)
    } else if options.range_campaign {
        (30, 0, 0)
    } else if options.native_claim_campaign {
        (30, native_claim_plan::OPENING[0], native_claim_plan::OPENING[1])
    } else {
        (options.fee, options.a, options.b)
    };
    let profile = resource_limits::Profile {
        name: if options.second { "second" } else { "reference" }.into(),
        lane: options.lane().into(),
        fee_bps: fee,
        pool_nonce: options.nonce,
        reserve_a: a.to_string(),
        reserve_b: b.to_string(),
    };
    let limits = options.resource_limits.as_ref().map(|path| resource_limits::Limits::load(path, &profile)).transpose()?;
    let operations_limits = options.operations_limits.as_ref().map(|path| operations_limits::Limits::load(path)).transpose()?;
    let mut protocol_elf_hashes = std::collections::BTreeMap::new();
    let mut operational_recovery = None;
    let mut concentrated_pools = None;
    let mut hook_lifecycle_report = None;
    let mut keys = if options.second { vec![0x63, 0x64, 0x66] } else { vec![0x61, 0x62, 0x65] };
    if options.c4 {
        keys.push(if options.second { 0x69 } else { 0x67 });
    }
    if options.concentrated || options.fee_treasury.is_some() || options.signed_position_intent || options.inventory_shares {
        keys.push(0x67);
    }
    if options.fee_treasury == Some(fee_treasury::Lane::Extension)
        || matches!(
            options.concentrated_wallet_settlement,
            Some(
                ConcentratedWalletSettlement::ExtensionType
                    | ConcentratedWalletSettlement::ExtensionChild
                    | ConcentratedWalletSettlement::ClaimExtensionType
                    | ConcentratedWalletSettlement::ClaimExtensionChild
                    | ConcentratedWalletSettlement::ExtensionPairType
                    | ConcentratedWalletSettlement::ExtensionPairChild
                    | ConcentratedWalletSettlement::MixedExtensionPairType
                    | ConcentratedWalletSettlement::MixedExtensionPairChild
            )
        )
    {
        keys.push(0x68);
    }
    eprintln!("[finance-node] starting disposable pinned node");
    let fiber = options.fiber_runtime.as_deref().map(fiber_inventory::Runtime::load).transpose()?;
    let mut node = if let Some(fiber) = &fiber {
        fiber.start_chain(options, keys)?
    } else {
        backend::Backend::start(
            options.ckb_repo.clone(),
            options.ckb_bin.clone(),
            options.run.clone(),
            keys,
            options.artifact_assurance,
        )?
    };
    node.c4 = options.c4;
    if options.price_observation
        || options.claim_swap_batch.is_some()
        || options.wallet_deadlines
        || options.native_pool_storage
        || options.native_pool_retirement.is_some()
    {
        node.node.set_block_interval(std::num::NonZeroU64::new(1000).unwrap());
    }
    let result = (|| -> Result<()> {
        if options.temporal {
            eprintln!("[finance-node] exercising the six CKB input time domains");
            return temporal::run(&mut node);
        }
        if options.work_order_recipe {
            return work_order_recipe::run(&mut node, &options.root, &options.cellc, &mut protocol_elf_hashes);
        }
        eprintln!("[finance-node] compiling public finance packages for genesis {}", node.genesis);
        if let Some(fiber) = &fiber {
            return fiber.run(&mut node, &options.root, &options.cellc, &mut protocol_elf_hashes);
        }
        if let Some(lane) = options.fee_treasury {
            return fee_treasury::run(&mut node, &options.root, &options.cellc, &mut protocol_elf_hashes, lane);
        }
        if let Some(route) = options.hook_lifecycle {
            hook_lifecycle_report =
                Some(hook_lifecycle::run(&mut node, &options.root, &options.cellc, &mut protocol_elf_hashes, route)?);
            return Ok(());
        }
        if options.inventory {
            let profile = if options.inventory_shares {
                inventory::Profile::Shares
            } else if options.inventory_return_deltas {
                inventory::Profile::ReturnDeltas
            } else if options.inventory_deferred_rebates {
                inventory::Profile::Deferred
            } else if options.inventory_permission_updates {
                inventory::Profile::Governed
            } else if options.inventory_liquidity {
                inventory::Profile::Liquidity
            } else {
                inventory::Profile::Swap
            };
            return inventory::run(&mut node, &options.root, &options.cellc, &mut protocol_elf_hashes, profile);
        }
        if options.native_settlement {
            let asset = native_settlement::compile(&node, &options.root, &options.cellc)?;
            protocol_elf_hashes.insert(asset.name.clone(), backend::prefixed(&ckb_hash::blake2b_256(asset.code())));
            eprintln!("[finance-node] validating native capacity and signed mixed settlements");
            return native_settlement::run(&mut node, &asset);
        }
        if options.native_pool || options.native_claim_campaign {
            let programs = if options.native_claim_campaign {
                backed_claims::Programs::compile_campaign(&node, &options.root, &options.cellc)?
            } else {
                backed_claims::Programs::compile(&node, &options.root, &options.cellc)?
            };
            for program in programs.all() {
                protocol_elf_hashes.insert(program.name.clone(), backend::prefixed(&ckb_hash::blake2b_256(program.code())));
            }
            if options.native_claim_campaign {
                let seed = options.native_campaign_seed.unwrap_or(0x2027);
                eprintln!("[finance-node] replaying the generated native Claim campaign with seed {seed}");
                return backed_claims::native_claim_campaign::run(&mut node, &programs, seed);
            }
            eprintln!("[finance-node] exercising native CKB pool custody and LP settlement");
            return native_pool::run(&mut node, &programs);
        }
        if options.native_pool_storage {
            return native_pool::storage::run(&mut node, &options.root, &options.cellc, &mut protocol_elf_hashes);
        }
        if let Some(design) = options.native_pool_retirement {
            return native_pool::retirement::run(&mut node, &options.root, &options.cellc, &mut protocol_elf_hashes, design);
        }
        if options.signed_claim_intent {
            let verifier = options.bip340_elf.as_deref().context("missing pinned BIP340 ELF")?;
            let programs = backed_claims::Programs::compile(&node, &options.root, &options.cellc)?;
            eprintln!("[finance-node] comparing the two delegated claim authorizations");
            return backed_claims::run_signed_intent(
                &mut node,
                &programs,
                &options.cellc,
                verifier,
                &mut protocol_elf_hashes,
                options.native_claim_intent,
            );
        }
        if options.backed_claims {
            let programs = backed_claims::Programs::compile(&node, &options.root, &options.cellc)?;
            for program in programs.all() {
                protocol_elf_hashes.insert(program.name.clone(), backend::prefixed(&ckb_hash::blake2b_256(program.code())));
            }
            if let Some(batch) = options.claim_swap_batch {
                if !matches!(batch, ClaimSwapBatch::NativeMixed(_)) {
                    for program in [&programs.pool.escrow, &programs.pool.route] {
                        protocol_elf_hashes.insert(program.name.clone(), backend::prefixed(&ckb_hash::blake2b_256(program.code())));
                    }
                }
                eprintln!("[finance-node] comparing sequential and atomic settlement for {}", batch.lane());
                return match batch {
                    ClaimSwapBatch::ClaimsOnly => backed_claims::run_swap_batch(&mut node, &programs),
                    ClaimSwapBatch::Mixed => backed_claims::run_mixed_swap_batch(&mut node, &programs),
                    ClaimSwapBatch::NativeMixed(profile) => backed_claims::run_native_mixed(&mut node, &programs, profile),
                };
            }
            eprintln!("[finance-node] exercising typed-asset and native claims, exchange and pool settlement");
            return backed_claims::run(&mut node, &programs);
        }
        if options.signed_position_intent {
            let verifier = options.bip340_elf.as_deref().context("missing pinned BIP340 ELF")?;
            let programs = concentrated::Programs::compile(&node, &options.root, &options.cellc, false)?;
            eprintln!("[finance-node] comparing signed Position fee collection authorizations");
            return concentrated::run_position_intent(&mut node, &programs, &options.cellc, verifier, &mut protocol_elf_hashes);
        }
        if let Some(lane) = options.concentrated_migration {
            return concentrated::run_position_migration(
                &mut node,
                &options.root,
                &options.cellc,
                &mut protocol_elf_hashes,
                (lane, options.migration_position_dispatch.unwrap_or_default(), options.migration_campaign_seed.unwrap_or(0x2027)),
            );
        }
        if let Some(lane) = options.mixed_pool_route {
            return concentrated::run_mixed_pool_route(
                &mut node,
                &options.root,
                &options.cellc,
                &mut protocol_elf_hashes,
                (lane, options.route_campaign_seed.unwrap_or(0x2027)),
            );
        }
        if options.concentrated {
            let swap_entry = options.concentrated_wallet_settlement.map(ConcentratedWalletSettlement::entry);
            let programs = if options.funded_position_genesis {
                concentrated::Programs::compile_funded_genesis(&node, &options.root, &options.cellc)?
            } else {
                concentrated::Programs::compile_with_swap_entry(
                    &node,
                    &options.root,
                    &options.cellc,
                    options.unified_range_receipt,
                    swap_entry,
                    options.concentrated_wallet_settlement.is_some_and(ConcentratedWalletSettlement::collects_claims),
                    matches!(
                        options.concentrated_wallet_settlement,
                        Some(
                            ConcentratedWalletSettlement::ExtensionChild
                                | ConcentratedWalletSettlement::ClaimExtensionChild
                                | ConcentratedWalletSettlement::ExtensionPairChild
                                | ConcentratedWalletSettlement::MixedExtensionPairChild
                        )
                    ),
                )?
            };
            for program in programs.all() {
                protocol_elf_hashes.insert(program.name.clone(), backend::prefixed(&ckb_hash::blake2b_256(program.code())));
            }
            if options.funded_position_genesis {
                concentrated_pools = Some(concentrated::run_funded_genesis(&mut node, &programs)?);
            } else if options.range_campaign {
                let seed = options.range_campaign_seed.unwrap_or(0x2027);
                eprintln!("[finance-node] replaying the generated concentrated range campaign with seed {seed}");
                concentrated_pools = Some(concentrated::run_campaign(&mut node, &programs, &options.root, seed)?);
            } else if matches!(options.concentrated_wallet_settlement, Some(ConcentratedWalletSettlement::ClaimFunding)) {
                eprintln!("[finance-node] executing the two Claim-funded concentrated swaps");
                concentrated_pools = Some(concentrated::run_claim_batch(&mut node, &programs)?);
            } else if matches!(options.concentrated_wallet_settlement, Some(ConcentratedWalletSettlement::OrderedBatch)) {
                concentrated_pools = Some(concentrated::run_ordered_batch(&mut node, &programs)?);
            } else if matches!(
                options.concentrated_wallet_settlement,
                Some(
                    ConcentratedWalletSettlement::MultiBatch
                        | ConcentratedWalletSettlement::MultiBatchReplay
                        | ConcentratedWalletSettlement::MultiClaimBatch
                        | ConcentratedWalletSettlement::MultiClaimBatchReplay
                        | ConcentratedWalletSettlement::MultiPositionBatch
                        | ConcentratedWalletSettlement::MultiPositionBatchReplay
                )
            ) {
                concentrated_pools = Some(concentrated::run_multi_batch(&mut node, &programs)?);
            } else if matches!(
                options.concentrated_wallet_settlement,
                Some(
                    ConcentratedWalletSettlement::GovernedFees
                        | ConcentratedWalletSettlement::ProtocolTreasury
                        | ConcentratedWalletSettlement::IndependentTreasury
                        | ConcentratedWalletSettlement::ProtocolTreasuryClaims
                        | ConcentratedWalletSettlement::IndependentTreasuryClaims
                        | ConcentratedWalletSettlement::ExtensionType
                        | ConcentratedWalletSettlement::ExtensionChild
                        | ConcentratedWalletSettlement::ClaimExtensionType
                        | ConcentratedWalletSettlement::ClaimExtensionChild
                        | ConcentratedWalletSettlement::ExtensionPairType
                        | ConcentratedWalletSettlement::ExtensionPairChild
                        | ConcentratedWalletSettlement::MixedExtensionPairType
                        | ConcentratedWalletSettlement::MixedExtensionPairChild
                )
            ) {
                eprintln!("[finance-node] executing governed fees in one concentrated pool");
                let campaign =
                    options.extension_campaign.then(|| (options.root.as_path(), options.extension_campaign_seed.unwrap_or(0x2027)));
                concentrated_pools = Some(concentrated::run_governed_fees(&mut node, &programs, campaign)?);
            } else if options.price_observation {
                eprintln!("[finance-node] checking the authenticated concentrated observation page");
                concentrated_pools =
                    Some(concentrated::run_price_observation(&mut node, &programs, &options.cellc, &mut protocol_elf_hashes)?);
            } else {
                eprintln!("[finance-node] deploying and exercising the two concentrated pools");
                concentrated_pools = Some(concentrated::run(&mut node, &programs)?);
            }
            return Ok(());
        }
        let programs = if let Some(delivery) = options.route_hook {
            protocol::Programs::compile_hooked_route(&options.root, &options.cellc, &node, delivery)?
        } else {
            protocol::Programs::compile(&options.root, &node.run_dir, &options.cellc, &node, options.include_orders)?
        };
        for program in programs.all() {
            protocol_elf_hashes.insert(program.name.clone(), backend::prefixed(&ckb_hash::blake2b_256(program.code())));
        }
        if let Some(verifier) = &options.bip340_elf {
            eprintln!("[finance-node] comparing the two signed-intent authorization paths");
            signed_intent::run(
                &mut node,
                &programs,
                &options.cellc,
                verifier,
                &mut protocol_elf_hashes,
                options.batch_intent,
                options.wallet_deadlines,
            )?;
            if options.wallet_deadlines {
                wallet_deadlines::run_order(&mut node, &programs)?;
            }
            return Ok(());
        }
        eprintln!("[finance-node] deploying real verifiers and bootstrapping signed wallets");
        let (mut wallet, mut secondary) = protocol::bootstrap(&programs, &mut node)?;
        eprintln!("[finance-node] issuing two genuinely enforcing assets");
        let assets = protocol::issue_assets(&programs, &mut node, &mut wallet, &mut secondary)?;
        if options.route_hook.is_some() {
            return route::run(&programs, &mut node, &mut wallet, assets);
        }
        if options.fee_tiers {
            eprintln!("[finance-node] comparing signed fixed-fee swaps and actual reserve accounting");
            return fee_tiers::run(&mut node, &programs, &mut wallet, &mut secondary, assets);
        }
        if options.lp_portfolio {
            eprintln!("[finance-node] exercising LP ownership and portfolio observations");
            return portfolio::run(&mut node, &programs, &mut wallet, &mut secondary, assets);
        }
        if options.policy_migration {
            return migration::policy::run(
                &mut node,
                &programs,
                &mut wallet,
                &mut secondary,
                assets,
                &options.cellc,
                &mut protocol_elf_hashes,
            );
        }
        if options.migration {
            eprintln!("[finance-node] executing funded atomic liquidity migrations");
            return migration::run(&mut node, &programs, &mut wallet, &mut secondary, assets);
        }
        if options.split_route {
            eprintln!("[finance-node] executing signed direct and multi-hop splits");
            return split_route::run(&mut node, &programs, &mut wallet, &mut secondary, assets);
        }
        if options.operations {
            operational_recovery = Some(operations::run(
                &mut node,
                &programs,
                &mut wallet,
                &mut secondary,
                assets,
                options.observe_index,
                options.observe_history,
            )?);
            return Ok(());
        }
        use pool_operation_recipe::{compose as pool_candidate, Operation as PoolOperation};
        eprintln!("[finance-node] creating authentic pool and LP supply");
        let clock = operations::Clock::start(&mut node, &programs, &[wallet.a.clone(), wallet.b.clone()])?;
        let (mut pool, unsigned) =
            protocol::initialise(&programs, &mut node, &mut wallet, assets, options.fee, options.nonce, options.a, options.b)?;
        let candidate = pool_candidate(&node, &programs, &pool, PoolOperation::Initialise, unsigned)?;
        use cellscript_ckb_adapter::recovery::RecoverySubject;
        use recovery::{AmountEncoding, AssetAmountBound, FinanceIntent, FinanceIntentParameters};
        let share_profile = AmountEncoding::PoolShares {
            pool: pool.identity.calc_script_hash().unpack(),
            controller_code: pool.controller.code_hash().unpack(),
        };
        let intent = FinanceIntent::new(FinanceIntentParameters {
            operation_id: operation_id("initialise", &pool),
            operation: "initialise-pool".into(),
            owner: node.owner(wallet.key),
            recipient: node.owner(wallet.key),
            debits: vec![
                AssetAmountBound { asset: pool.assets[0].clone(), encoding: AmountEncoding::U128Le, amount: options.a },
                AssetAmountBound { asset: pool.assets[1].clone(), encoding: AmountEncoding::U128Le, amount: options.b },
            ],
            credits: vec![AssetAmountBound {
                asset: pool.lp.clone(),
                encoding: share_profile,
                amount: pool.state.total_lp - quote::LOCKED_MINIMUM,
            }],
            subjects: vec![RecoverySubject::Lock(pool.controller.clone())],
            maximum_fee_shannons: backend::FEE,
            maximum_capacity_debit_shannons: 3 * backend::CELL_CAPACITY + backend::FEE,
            maximum_occupied_capacity_shannons: 100 * backend::CELL_CAPACITY,
        })?;
        let points = candidate.execute(&mut node, &programs.all(), intent, "authentic-pool-and-lp-initialisation", None)?;
        pool.points = points[..3].to_vec();
        wallet.a = points[3].clone();
        wallet.b = points[4].clone();
        wallet.lp = Some(points[5].clone());
        clock.record(&mut node, &programs, "pool-initialise")?;
        eprintln!("[finance-node] two independent candidate builders quote the same live predecessor");
        let fund_a = wallet.funding()?;
        let fund_b = wallet.funding()?;
        let (candidate_a, next, received_a) =
            protocol::swap(&programs, &node, &pool, &wallet, fund_a, 1_000, quote::Direction::AForB)?;
        let (candidate_b, _, received_b) = protocol::swap(&programs, &node, &pool, &wallet, fund_b, 2_000, quote::Direction::AForB)?;
        let candidate_a = pool_candidate(&node, &programs, &pool, PoolOperation::Swap, candidate_a)?;
        let candidate_b = pool_candidate(&node, &programs, &pool, PoolOperation::Swap, candidate_b)?;
        let prepared_b = candidate_b.prepare(&node, &programs.all())?;
        let (candidate_b, _) = candidate_b.sign(&node, &programs.all(), &prepared_b)?;
        let contention_start = node.elapsed_ms();
        let before_b = node.node.rpc(
            "test_tx_pool_accept",
            vec![serde_json::to_value(cellscript_ckb_adapter::to_rpc_transaction(&candidate_b))?, json!("passthrough")],
        )?;
        let predecessor = pool.points.iter().map(|point| backend::prefixed(point.as_slice())).collect::<Vec<_>>();
        let original = unknown_original(&mut node, &programs, &candidate_a, &pool, &wallet, received_a)?;
        let points = original.points;
        pool.points = points[..3].to_vec();
        pool.state = next;
        pool.revision += 1;
        wallet.a = points[3].clone();
        wallet.b = points[4].clone();
        let stale = node.node.rpc(
            "test_tx_pool_accept",
            vec![serde_json::to_value(cellscript_ckb_adapter::to_rpc_transaction(&candidate_b))?, json!("passthrough")],
        );
        let error = stale.expect_err("the same predecessor cannot be spent twice");
        let stale_rpc_error = backend::Backend::require_stale_input(&error)?;
        let stale_submission = node.submit_stale_original(&candidate_b)?;
        let contention_window = node.contention_window(contention_start, "serialized-candidates-share-pool-predecessor");
        node.records.push(json!({"case":"two-builders-one-authentic-pool-predecessor","status":"conflict-observed",
            "shared_pool_predecessor":predecessor,"candidate_a":backend::prefixed(original.hash.as_bytes()),"candidate_b":backend::prefixed(candidate_b.hash().as_slice()),
            "candidate_a_presend_acceptance":original.preflight,"candidate_b_presend_acceptance":before_b,"candidate_b_after_commit_error":error.to_string(),
            "classification":"stale-input-not-financial-script-rejection","quote_a_received":received_a.to_string(),"quote_b_received":received_b.to_string(),
            "new_economic_retry_executed":false,"stale_rpc_error":stale_rpc_error,"stale_submission":stale_submission,"contention_window":contention_window}));
        eprintln!("[finance-node] reverse-direction swap through the same public adapter");
        let clock = operations::Clock::start(&mut node, &programs, &pool.points)?;
        let funding = wallet.funding()?;
        let (reverse, next, received) = protocol::swap(&programs, &node, &pool, &wallet, funding, 1000, quote::Direction::BForA)?;
        let candidate = pool_candidate(&node, &programs, &pool, PoolOperation::Swap, reverse)?;
        let intent = FinanceIntent::new(FinanceIntentParameters {
            operation_id: operation_id("reverse-swap", &pool),
            operation: "swap-b-for-a".into(),
            owner: node.owner(wallet.key),
            recipient: node.owner(wallet.key),
            debits: vec![
                AssetAmountBound { asset: pool.assets[0].clone(), encoding: AmountEncoding::U128Le, amount: 0 },
                AssetAmountBound { asset: pool.assets[1].clone(), encoding: AmountEncoding::U128Le, amount: 1000 },
            ],
            credits: vec![AssetAmountBound { asset: pool.assets[0].clone(), encoding: AmountEncoding::U128Le, amount: received }],
            subjects: vec![RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())],
            maximum_fee_shannons: backend::FEE,
            maximum_capacity_debit_shannons: backend::FEE,
            maximum_occupied_capacity_shannons: 100 * backend::CELL_CAPACITY,
        })?;
        let points = candidate.execute(&mut node, &programs.all(), intent, "authentic-reverse-swap", None)?;
        pool.points = points[..3].to_vec();
        pool.state = next;
        pool.revision += 1;
        wallet.a = points[3].clone();
        wallet.b = points[4].clone();
        clock.record(&mut node, &programs, "pool-reverse-swap")?;
        for stage in 0..2 {
            let clock = operations::Clock::start(&mut node, &programs, &pool.points)?;
            let held = protocol::value(&node, wallet.lp.as_ref().context("missing actual LP")?)?;
            let burn = if stage == 0 { 10_000.min(held) } else { held };
            eprintln!("[finance-node] redeeming {burn} actual circulating LP (stage {stage})");
            let funding = wallet.funding()?;
            let (unsigned, quoted) = protocol::withdraw(&programs, &node, &pool, &wallet, funding, burn)?;
            let candidate = pool_candidate(&node, &programs, &pool, PoolOperation::Withdraw, unsigned)?;
            let intent = FinanceIntent::new(FinanceIntentParameters {
                operation_id: operation_id("redeem", &pool),
                operation: "redeem-owned-lp".into(),
                owner: node.owner(wallet.key),
                recipient: node.owner(wallet.key),
                debits: vec![AssetAmountBound { asset: pool.lp.clone(), encoding: share_profile, amount: burn }],
                credits: vec![
                    AssetAmountBound { asset: pool.assets[0].clone(), encoding: AmountEncoding::U128Le, amount: quoted.paid_a },
                    AssetAmountBound { asset: pool.assets[1].clone(), encoding: AmountEncoding::U128Le, amount: quoted.paid_b },
                ],
                subjects: vec![RecoverySubject::Type(pool.identity.clone()), RecoverySubject::Lock(pool.controller.clone())],
                maximum_fee_shannons: backend::FEE,
                maximum_capacity_debit_shannons: backend::FEE,
                maximum_occupied_capacity_shannons: 100 * backend::CELL_CAPACITY,
            })?;
            let points = candidate.execute(
                &mut node,
                &programs.all(),
                intent,
                if stage == 0 { "partial-authentic-lp-redemption" } else { "all-circulating-lp-redeemed-locked-minimum-retained" },
                None,
            )?;
            pool.points = points[..3].to_vec();
            pool.state = quoted.next;
            pool.revision += 1;
            wallet.a = points[3].clone();
            wallet.b = points[4].clone();
            wallet.lp = if held > burn { Some(points[5].clone()) } else { None };
            clock.record(
                &mut node,
                &programs,
                if stage == 0 { "pool-partial-redemption" } else { "pool-all-circulating-redemption" },
            )?;
        }
        consolidate_wallet(&programs, &mut node, &mut wallet, &pool.assets)?;
        if options.include_orders {
            order::run(&programs, &mut node, &mut wallet, &mut secondary, pool.assets.clone())?;
        }
        route::run(&programs, &mut node, &mut wallet, pool.assets.clone())?;
        if options.include_orders {
            settlement::run(&programs, &mut node, &mut wallet, &mut secondary, pool.assets.clone())?;
            allocation::run(&programs, &mut node, &mut wallet, &mut secondary, pool.assets.clone())?;
        }
        let mut asset_totals = vec![];
        for asset in &pool.assets {
            let total =
                protocol::sum_amounts(node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(asset)))?;
            if total != 1_000_000 {
                bail!("actual live asset total changed: {total}");
            }
            asset_totals.push(total.to_string());
        }
        let lp_cells = node.live.values().filter(|(output, _)| output.type_().to_opt().as_ref() == Some(&pool.lp));
        let supply = protocol::sum_amounts(lp_cells.clone())?;
        let circulating = protocol::sum_amounts(lp_cells.filter(|(output, _)| output.lock() != pool.minimum))?;
        if supply != quote::LOCKED_MINIMUM || pool.state.total_lp != supply || circulating != 0 {
            bail!("final actual LP supply does not equal the locked minimum");
        }
        node.records.push(json!({"case":"continuous-actual-node-asset-and-lp-accounting","status":"matched","asset_totals":asset_totals,"lp_total":supply.to_string(),"pool_supply":pool.state.total_lp.to_string(),"circulating_lp":"0","node_outpoint_lineage":true}));
        Ok(())
    })();
    let result = result.and_then(|()| {
        if file_hash(&options.cellc)? != options.cellc_snapshot_hash {
            bail!("compiler snapshot changed during execution");
        }
        Ok(())
    });
    let mut report = json!({"schema":"cellscript-finance-node-example-v1","status":if result.is_ok(){"passed"}else{"failed"},
        "error":result.as_ref().err().map(|error|format!("{error:#}")),"chain_id":node.chain,"genesis_header_hash":node.genesis,"network_domain":backend::prefixed(&node.network_domain),
        "ckb_repo":options.ckb_repo,"ckb_binary":options.ckb_bin,"ckb_binary_hash":file_hash(&options.ckb_bin)?,
        "compiler_binary":options.cellc,"compiler_binary_hash":file_hash(&options.cellc)?,"compiler_version":cellscript::VERSION,
        "artifact_assurance":options.artifact_assurance,
        "elf_compiler":match options.artifact_assurance {
            cellscript::ArtifactAssurance::Compiled => "cellscript::package::frozen_interface::compile_ordinary_module",
            cellscript::ArtifactAssurance::Independent => "cellscript::package::frozen_interface::compile_module",
        },
        "compiler_cli_roles":["intentional-snapshot-lock-repin","generated-typescript-sdk-manifests"],
        "application_binary_hash":running_application_hash()?,"application_compiled_source_hashes":application_source_hashes(),
        "profile":if options.second{"second"}else{"reference"},"fee_bps":fee,"pool_nonce":options.nonce,
        "selected_lane":options.lane(),
        "migration_position_dispatch":options.concentrated_migration.map(|_| options.migration_position_dispatch.unwrap_or_default().name()),
        "profile_parameters":profile,"protocol_elf_hashes":protocol_elf_hashes,"resource_checker_source_hash":resource_limits::checker_source_hash(),
        "packing_reuses":node.packing.borrow().reuses,
        "quote_events":node.quote_events.borrow().as_slice(),"packing_build_events":node.packing_build_events.borrow().as_slice(),
        "timing_scopes":{"quote":"wall-clock nanoseconds around each pure public quote closure; includes its validation/math; excludes preparing arguments and external data/witness encoding",
            "packing_build":"successful SDK materializations including balancing, resolution and exact reuse checks charged to the original event. Excludes caller pre-encoding, post-build mutation and signing",
            "live_dependencies":"measured in aggregate artifact-check/materialization/live-resolution; the example selects code dependencies by their deployed OutPoints",
            "whole_operation":"named Clock samples begin before known-predecessor live RPCs, quote/funding/argument construction and canonical data/witness encoding, and end after actual inclusion or the intended late rejection; named funded composite samples include their explicit funding/unwrap transactions; nested phase times overlap",
            "canonical_encoding":"sum of actual compiler-owned Program.data and Program.witness calls, including calls before Backend::build; quote/encoding call counts identify legitimately unused phases",
            "case_timing":"one actual run per profile/case occurrence, including explicit example mining; no percentile or load guarantee"},
        "execution":"real-disposable-pinned-node","signing":"upstream-secp256k1-sighash-issuer-and-holder-groups",
        "bootstrap":"only-mined-untyped-funding-and-code-deployment-use-template-always-success; financial-assets-and-custody-use-their-compiled-enforcing-Scripts",
        "cases":node.records,"total_wall_ms":started.elapsed().as_secs_f64()*1000.0,"frozen_financial_budgets":"separate measured namespaces: v2 case stages and whole-operation samples including canonical data/witness encoding; consult each validation result; node VM stack/memory unavailable",
        "external_developer_reproduction":"not-performed","security_review":"not-claimed","gates_ci":"not-run"});
    report["compiler_binary_origin"] = json!(options.cellc_origin);
    if options.temporal {
        report["elf_compiler"] = Value::Null;
        report["compiler_cli_roles"] = json!([]);
        report["signing"] = json!("upstream-secp256k1-sighash-wallet-groups");
        report["bootstrap"] = json!("template funding is spent to create plain standard-wallet Cells");
    }
    report["compiler_snapshot_initial_hash"] = json!(options.cellc_snapshot_hash);
    report["compiler_snapshot_unchanged"] = json!(file_hash(&options.cellc)? == options.cellc_snapshot_hash);
    report["application_binary_hash_scope"] = json!("running-process-inode-on-Linux");
    report["operational_recovery"] = json!(operational_recovery);
    if options.concentrated {
        report["concentrated_pools"] = json!(concentrated_pools);
    }
    if let Some(hook_lifecycle) = hook_lifecycle_report {
        report["hook_lifecycle"] = hook_lifecycle;
    }
    report["whole_operation_samples"] = json!(node.full_operation_samples);
    report["host_context"] = operations::provenance(&options.root, &node)?;
    let mut budget_passed = if result.is_ok() {
        match resource_limits::observe(&report, profile) {
            Ok(observations) => {
                report["resource_observations"] = serde_json::to_value(&observations)?;
                report["resource_budget_validation"] = limits.as_ref().map_or_else(
                    || json!({"status":"not-requested","automatic_widening":false}),
                    |limits| limits.check(&report, &observations),
                );
            }
            Err(error) => {
                report["resource_budget_validation"] =
                    json!({"status":"failed","error":format!("resource observation failed: {error:#}")});
            }
        }
        report["resource_budget_validation"]["status"] != "failed"
    } else {
        report["resource_budget_validation"] = json!({"status":"not-evaluated-execution-failed"});
        true
    };
    if result.is_ok() && (options.operations || operations_limits.is_some()) {
        let validation = operations_limits
            .as_ref()
            .map_or_else(|| Ok(json!({"status":"not-requested","automatic_widening":false})), |limits| limits.check(&report))?;
        budget_passed &= validation["status"] != "failed";
        report["operations_budget_validation"] = validation;
    }
    if !budget_passed {
        report["execution_status"] = report["status"].clone();
        report["status"] = json!("failed");
        report["error"] = json!("measured resource ceilings exceeded; limits were not changed");
    }
    let report_path = options.run.join("finance-node-report.json");
    fs::write(&report_path, serde_json::to_vec_pretty(&report)?)?;
    eprintln!("[finance-node] report {}", report_path.display());
    result?;
    if !budget_passed {
        bail!("measured resource ceilings exceeded; see preserved report");
    }
    Ok(())
}
fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--index-observer") {
        return index_observation::run_observer(args);
    }
    execute(&Options::parse()?)
}
