//! Native Rust release, audit, fixture, and acceptance tooling for CellScript.

#![recursion_limit = "256"]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod acceptance_helpers;
mod bip340_tcb;
mod btc_anchor;
mod btc_spv_adapter;
mod business_corpus;
mod capability_ledger;
mod ckb_acceptance;
mod ckb_acceptance_live;
mod ckb_adapter_live;
use cellscript_tools::ckb_devnet;
mod abstraction_evidence;
mod cost_comparison;
mod cost_evidence;
mod crypto;
mod evidence_retention;
mod executable_surface;
mod external_attestation;
mod external_handoff;
mod fiber_experiments;
mod finance_assurance;
mod novaseal_agreement_live;
mod novaseal_checkout;
mod novaseal_core_live;
mod novaseal_pin;
mod novaseal_planned_btc_tx;
mod novaseal_planned_btc_utxo;
mod novaseal_planned_dual;
mod novaseal_planned_fiber;
mod novaseal_planned_fungible;
mod novaseal_planned_live;
mod novaseal_planned_rwa;
mod production_evidence;
mod profile_operator;
mod pudge_deployment;
mod repository_checks;
mod scenario_evidence;
mod service_builder;
mod shared;
mod skill_pack;
mod strict_backend;
mod syntax_combo;
mod tooling_release;
mod verifier_pinning;
mod wallet_vectors;

#[derive(Debug, Parser)]
#[command(name = "cellscript-tools", version, about = "CellScript repository tooling")]
struct Cli {
    /// Override repository-root autodetection.
    #[arg(long, global = true, value_name = "PATH")]
    root: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Print the pinned Rust toolchain channel.
    RustToolchainChannel,
    /// Print the tab-separated fields consumed by the NovaSeal acceptance wrapper.
    NovasealAcceptanceSummary { report: PathBuf },
    /// Verify that Fiber compatibility and acceptance reports share one binding.
    FiberReportBinding { compatibility_report: PathBuf, acceptance_report: PathBuf, fiber_revision: String },
    /// Validate CKB compatibility and action-builder CLI contracts.
    EcosystemReuseContracts { compatibility_report: PathBuf, action_report: PathBuf },
    /// Validate the CellScript 0.14 metadata scope.
    Scope014 {
        out_dir: PathBuf,
        #[arg(required = true)]
        metadata: Vec<PathBuf>,
    },
    /// Validate the CellScript-to-CellFabric bridge summary.
    CellfabricBridge { envelope: PathBuf, summary: PathBuf },
    /// Run the focused CKB adapter local-node acceptance scenario.
    CkbAdapterLive {
        #[arg(long)]
        ckb_repo: PathBuf,
        #[arg(long)]
        ckb_bin: Option<PathBuf>,
        #[arg(long)]
        run_dir: PathBuf,
        #[arg(long)]
        action_plan: PathBuf,
        #[arg(long)]
        report: PathBuf,
    },
    /// Compile and, when requested, execute the production CKB acceptance matrix.
    CkbAcceptance {
        #[arg(long)]
        ckb_repo: Option<PathBuf>,
        #[arg(long)]
        ckb_bin: Option<PathBuf>,
        #[arg(long)]
        compile_only: bool,
        #[arg(long)]
        stateful_scenarios: bool,
        #[arg(long, default_value = "production", value_parser = ["production", "bounded"])]
        mode: String,
        #[arg(long)]
        run_dir: Option<PathBuf>,
        #[arg(long)]
        keep_node: bool,
    },
    /// Validate the tooling release boundary.
    ValidateToolingRelease,
    /// Validate the CellScript skill pack.
    CheckSkillPack,
    /// Run focused backend tests for the dev gate.
    StrictBackend {
        #[arg(default_value = "quick", value_parser = ["quick"])]
        mode: String,
    },
    /// Generate NovaSeal service-builder fixtures.
    ServiceBuilderFixtures {
        #[arg(long)]
        operator_fixtures: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Generate NovaSeal profile-operator fixtures.
    ProfileOperatorFixtures {
        /// Read live and external evidence below this root instead of the repository root.
        #[arg(long)]
        evidence_root: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Generate NovaSeal wallet-signing vectors.
    WalletSigningVectors {
        #[arg(long)]
        core_vectors: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Run the syntax-combination audit.
    SyntaxComboAudit {
        #[arg(default_value = "quick", value_parser = ["quick", "ci", "deep", "repro"])]
        mode: String,
        #[arg(long, default_value_t = 20_260_503)]
        seed: u64,
        #[arg(long)]
        budget: Option<usize>,
        #[arg(long = "case")]
        case_name: Option<String>,
    },
    /// Validate freshness markers in CellScript documentation headers.
    CheckDocStatus,
    /// Validate versioned cost measurements and the frozen per-fixture ceilings.
    CheckCostEvidence {
        report: PathBuf,
        multi_script_report: PathBuf,
        #[arg(long)]
        abstractions: Option<PathBuf>,
    },
    /// Qualify paired Developer and Architect Position migration node runs.
    CheckFinanceMigrationAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify the paired Work Order Recipe runs against the signed workload ledger.
    CheckWorkOrderRecipeAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify matching offline fee exports with source replay and independent artifact checking.
    CheckFinanceFeeExport {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify paired Developer and Architect governed fee node runs.
    CheckFinanceFeeAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
        #[arg(long)]
        require_live_claims: bool,
    },
    /// Compare in-pool and independent concentrated protocol fee custody using qualified node pairs.
    CompareFinanceConcentratedCustody {
        in_pool_developer: PathBuf,
        in_pool_architect: PathBuf,
        independent_developer: PathBuf,
        independent_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
        /// Save the independent balance sheets for each signed checkpoint.
        #[arg(long)]
        solvency_output: Option<PathBuf>,
    },
    /// Compare concentrated extension fee settlement in the Type and child execution routes.
    CompareFinanceConcentratedExtension {
        type_developer: PathBuf,
        type_architect: PathBuf,
        child_developer: PathBuf,
        child_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Compare pinned check-only lifecycle settlements through a state Type or exact children.
    CompareFinanceHookLifecycle {
        type_developer: PathBuf,
        type_architect: PathBuf,
        child_developer: PathBuf,
        child_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Compare the same two-pool hook under exact-child and receipt Type delivery.
    CompareFinanceRouteHook {
        child_developer: PathBuf,
        child_architect: PathBuf,
        receipt_developer: PathBuf,
        receipt_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Rebuild a paired node run's live Cells and reconcile assets, custody and liabilities at every commitment.
    CheckFinanceSolvency {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Compare qualified split and unified node histories against the same signed VM campaign.
    CompareFinanceRangeCampaign {
        split: PathBuf,
        unified: PathBuf,
        vm_campaign: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Compare generated mixed extension histories under identical state and resource limits.
    CompareFinanceExtensionCampaign {
        child: PathBuf,
        receipt_type: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Compare qualified generated two-hop route histories and their transaction costs.
    CompareFinanceRouteCampaign {
        split: PathBuf,
        unified: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Compare qualified migration histories by receipt architecture or Position dispatch.
    CompareFinanceMigrationCampaign {
        first: PathBuf,
        second: PathBuf,
        #[arg(long, value_enum, default_value = "receipts")]
        axis: finance_assurance::solvency::MigrationComparisonAxis,
        #[arg(long)]
        output: PathBuf,
    },
    /// Compare partitioned and complete curve replay for the signed multi-pool batch.
    CompareFinanceOrderedBatchArchitectures {
        partitioned_developer: PathBuf,
        partitioned_architect: PathBuf,
        complete_developer: PathBuf,
        complete_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify paired Developer and Architect inventory quote node runs.
    CheckFinanceInventoryAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify sequential and atomic Claim-funded and mixed swaps in both assurance modes.
    CheckFinanceClaimSwapAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify signed delegated settlement on paired Developer and Architect nodes.
    CheckFinanceDelegatedSettlementAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify signed positive-credit forfeiture in both assurance modes.
    CheckFinanceForfeitureAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify wallet deadlines and independently admitted signed orders and intents.
    CheckFinanceWalletDeadlineAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify owner-funded native-pool storage on paired Developer and Architect node runs.
    CheckFinanceNativeStorageAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify native-pool retirement on paired Developer and Architect node runs.
    CheckFinanceNativeRetirementAssurance {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Compare both native-pool retirement designs under matched node conditions.
    CheckFinanceNativeRetirementArchitectures {
        #[arg(long)]
        staged_developer: PathBuf,
        #[arg(long)]
        staged_architect: PathBuf,
        #[arg(long)]
        atomic_developer: PathBuf,
        #[arg(long)]
        atomic_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify authenticated observation pages on both receipt architectures.
    CheckFinanceObservationAssurance {
        #[arg(long)]
        split_developer: PathBuf,
        #[arg(long)]
        split_architect: PathBuf,
        #[arg(long)]
        unified_developer: PathBuf,
        #[arg(long)]
        unified_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Qualify paired Developer and Architect tick checkpoint recovery.
    CheckFinanceTickRecovery {
        developer_dir: PathBuf,
        architect_dir: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
        #[arg(long)]
        require_position_fee_quotes: bool,
        #[arg(long)]
        require_price_policy: bool,
        #[arg(long)]
        require_price_checkpoints: bool,
    },
    /// Qualify paired node runs for both mixed-pool receipt architectures.
    CheckFinanceRouteAssurance {
        #[arg(long)]
        split_developer: PathBuf,
        #[arg(long)]
        split_architect: PathBuf,
        #[arg(long)]
        unified_developer: PathBuf,
        #[arg(long)]
        unified_architect: PathBuf,
        #[arg(long)]
        cellc: PathBuf,
    },
    /// Compare complete baseline/candidate report pairs without changing budgets.
    CompareCostEvidence {
        baseline: PathBuf,
        baseline_multi: PathBuf,
        candidate: PathBuf,
        candidate_multi: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
    /// Validate the frozen 0.30 business-capability corpus inventory.
    CheckBusinessCorpus {
        /// Refresh the sorted evidence inventory and its content digest.
        #[arg(long)]
        write: bool,
        /// Require every release-level evidence layer to be complete.
        #[arg(long)]
        release: bool,
    },
    /// Validate a reproduced NovaSeal BIP340 parent/child resource report.
    CheckCryptographicResourceReport {
        /// Parent-lock CKB-VM report produced by the NovaSeal harness.
        #[arg(long)]
        report: PathBuf,
        /// Verified lowering record for the parent CellScript lock ELF.
        #[arg(long)]
        lowering: PathBuf,
    },
    /// Validate or regenerate the compiler-owned executable-surface matrix.
    CheckExecutableSurface {
        #[arg(long)]
        write: bool,
    },
    /// Validate repository-local Markdown link targets.
    CheckMarkdownLinks,
    /// Reject retired runtime sources, artifacts, and active-tooling residue.
    CheckSourcePolicy,
    /// Validate the file list emitted by `cargo package --list`.
    CheckPackageContents { package_files: PathBuf },
    /// Print the root package version from Cargo.toml.
    WorkspaceVersion,
    /// Build the NovaSeal external-attestation adapter report.
    ExternalAttestationAdapter {
        #[arg(long)]
        tcb_review: Option<PathBuf>,
        #[arg(long)]
        public_template: Option<PathBuf>,
        #[arg(long)]
        external_template: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Build the NovaSeal BTC SPV evidence adapter report.
    BtcSpvEvidenceAdapter {
        #[arg(long)]
        service_builder_fixtures: Option<PathBuf>,
        #[arg(long)]
        template: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Run the NovaSeal BIP340 TCB review.
    Bip340TcbReview {
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Build the NovaSeal external-evidence handoff bundle.
    ExternalEvidenceHandoff {
        #[arg(long)]
        btc_spv_adapter: Option<PathBuf>,
        #[arg(long)]
        external_attestation_adapter: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
    },
    /// Validate release-critical CKB production acceptance evidence.
    ValidateProductionEvidence {
        report: PathBuf,
        #[arg(long)]
        repo_root: Option<PathBuf>,
        #[arg(long)]
        compile_only: bool,
    },
    /// Recompute and verify the pinned NovaSeal RISC-V verifier identity.
    CheckNovasealVerifierPinning,
    /// Discover or execute the required external Fiber node workflow suites.
    FiberNodeExperiments {
        #[arg(long)]
        repo_root: Option<PathBuf>,
        #[arg(long)]
        fiber_repo: Option<PathBuf>,
        /// Operator Ed25519 receipt signing key (PKCS#8 DER, hex) for
        /// execution receipts. Without it, executions stay unsigned and can
        /// never back an aggregate all-passed claim.
        #[arg(long)]
        receipt_key: Option<String>,
        /// Temporarily install this exact CellScript fungible ELF as Fiber's dev SimpleUDT contract.
        #[arg(long)]
        cellscript_fungible_artifact: Option<PathBuf>,
        /// Exact Bruno CLI package version (defaults to the version pinned by Fiber CI).
        #[arg(long, default_value = "@usebruno/cli@1.20.0")]
        bruno_cli: String,
        /// Bruno JavaScript sandbox (`safe` matches upstream CI; `developer` is an explicit compatibility mode).
        #[arg(long, default_value = "safe")]
        bruno_sandbox: String,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
        #[arg(long = "run-suite")]
        run_suite: Vec<String>,
        #[arg(long)]
        run_all: bool,
        #[arg(long)]
        assume_nodes_running: bool,
        #[arg(long, default_value_t = 1800)]
        timeout_seconds: u64,
    },
    /// Run the live NovaSeal core bootstrap/transition CKB devnet scenario.
    NovasealCoreDevnet {
        #[arg(long)]
        repo_root: Option<PathBuf>,
        #[arg(long)]
        ckb_repo: Option<PathBuf>,
        #[arg(long)]
        ckb_bin: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        run_dir: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
        #[arg(long)]
        keep_node: bool,
    },
    /// Run the live NovaSeal Agreement originate/repay/claim CKB devnet scenario.
    NovasealAgreementDevnet {
        #[arg(long)]
        repo_root: Option<PathBuf>,
        #[arg(long)]
        ckb_repo: Option<PathBuf>,
        #[arg(long)]
        ckb_bin: Option<PathBuf>,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        run_dir: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
        #[arg(long)]
        keep_node: bool,
    },
    /// Run or describe a planned NovaSeal profile devnet evidence contract.
    NovasealPlannedDevnet {
        #[arg(long)]
        repo_root: Option<PathBuf>,
        #[arg(long)]
        ckb_repo: Option<PathBuf>,
        #[arg(long)]
        ckb_bin: Option<PathBuf>,
        #[arg(long)]
        profile: String,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        run_dir: Option<PathBuf>,
        #[arg(long)]
        pretty: bool,
        #[arg(long)]
        keep_node: bool,
        #[arg(long)]
        list_contract: bool,
        #[arg(long)]
        prepare_artifacts: bool,
        #[arg(long)]
        live: bool,
    },
}

fn failure(error: anyhow::Error) -> ExitCode {
    eprintln!("{error:#}");
    ExitCode::FAILURE
}

/// Release-layout NovaSeal evidence hashes sources under `proposals/novaseal`
/// of `repo_root`; that checkout must be the clean revision that
/// `scripts/novaseal_pin.json` under the CellScript `root` pins.
fn pinned_novaseal(root: &std::path::Path, repo_root: &std::path::Path) -> anyhow::Result<()> {
    novaseal_pin::verify(root, &repo_root.join(novaseal_pin::RELEASE_CHECKOUT))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let root = match shared::resolve_repo_root(cli.root.as_deref()) {
        Ok(root) => root,
        Err(error) => return failure(error),
    };

    match cli.command {
        Command::RustToolchainChannel => match acceptance_helpers::rust_toolchain_channel(&root) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::NovasealAcceptanceSummary { report } => match acceptance_helpers::novaseal_summary(&report) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::FiberReportBinding { compatibility_report, acceptance_report, fiber_revision } => {
            match acceptance_helpers::fiber_report_binding(&compatibility_report, &acceptance_report, &fiber_revision) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::EcosystemReuseContracts { compatibility_report, action_report } => {
            match acceptance_helpers::ecosystem_reuse_contracts(&compatibility_report, &action_report) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::Scope014 { out_dir, metadata } => match acceptance_helpers::scope_014(&out_dir, &metadata) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CellfabricBridge { envelope, summary } => match acceptance_helpers::cellfabric_bridge(&envelope, &summary) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CkbAdapterLive { ckb_repo, ckb_bin, run_dir, action_plan, report } => {
            match ckb_adapter_live::run(&ckb_repo, ckb_bin.as_deref(), &run_dir, &action_plan, &report) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::CkbAcceptance { ckb_repo, ckb_bin, compile_only, stateful_scenarios, mode, run_dir, keep_node } => {
            match ckb_acceptance::run(
                &root,
                ckb_repo.as_deref(),
                ckb_bin.as_deref(),
                compile_only,
                stateful_scenarios,
                &mode,
                run_dir.as_deref(),
                keep_node,
            ) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::ValidateToolingRelease => match tooling_release::run(&root) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CheckSkillPack => match skill_pack::run(&root) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(_) => ExitCode::FAILURE,
            Err(error) => failure(error),
        },
        Command::StrictBackend { mode } => match strict_backend::run(&root, &mode) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(2) => ExitCode::from(2),
            Ok(_) => ExitCode::FAILURE,
            Err(error) => failure(error),
        },
        Command::ServiceBuilderFixtures { operator_fixtures, output, pretty } => {
            match service_builder::run(&root, operator_fixtures.as_deref(), output.as_deref(), pretty) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::ProfileOperatorFixtures { evidence_root, output, pretty } => {
            match profile_operator::run(&root, evidence_root.as_deref(), output.as_deref(), pretty) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::WalletSigningVectors { core_vectors, output, pretty } => {
            match wallet_vectors::run(&root, core_vectors.as_deref(), output.as_deref(), pretty) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::SyntaxComboAudit { mode, seed, budget, case_name } => {
            match syntax_combo::run(&root, &mode, seed, budget, case_name.as_deref()) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(2) => ExitCode::from(2),
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::CheckDocStatus => match repository_checks::check_doc_status(&root) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CheckCostEvidence { report, multi_script_report, abstractions } => {
            match cost_evidence::check(&root, &report, &multi_script_report).and_then(|()| match abstractions {
                Some(dir) => abstraction_evidence::check(&root, &report, &multi_script_report, &dir),
                None => Ok(()),
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceMigrationAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::check_migration(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckWorkOrderRecipeAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::work_order_recipe::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceFeeExport { developer_dir, architect_dir, cellc } => {
            match finance_assurance::fee_export::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceFeeAssurance { developer_dir, architect_dir, cellc, require_live_claims } => {
            match finance_assurance::fee_node::check(&developer_dir, &architect_dir, &cellc, require_live_claims) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceConcentratedCustody {
            in_pool_developer,
            in_pool_architect,
            independent_developer,
            independent_architect,
            cellc,
            solvency_output,
        } => match finance_assurance::fee_node::compare_concentrated_custody(
            &in_pool_developer,
            &in_pool_architect,
            &independent_developer,
            &independent_architect,
            &cellc,
            solvency_output.as_deref(),
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CompareFinanceConcentratedExtension { type_developer, type_architect, child_developer, child_architect, cellc } => {
            match finance_assurance::fee_node::compare_concentrated_extension(
                &type_developer,
                &type_architect,
                &child_developer,
                &child_architect,
                &cellc,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceHookLifecycle { type_developer, type_architect, child_developer, child_architect, cellc } => {
            match finance_assurance::hook_lifecycle::compare(
                &type_developer,
                &type_architect,
                &child_developer,
                &child_architect,
                &cellc,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceRouteHook { child_developer, child_architect, receipt_developer, receipt_architect, cellc } => {
            match finance_assurance::route_hook::compare(
                &child_developer,
                &child_architect,
                &receipt_developer,
                &receipt_architect,
                &cellc,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceSolvency { developer_dir, architect_dir, cellc, output } => {
            match finance_assurance::solvency::check(&root, &developer_dir, &architect_dir, &cellc, &output) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceRangeCampaign { split, unified, vm_campaign, output } => {
            match finance_assurance::solvency::compare_range_campaign(&split, &unified, &vm_campaign, &output) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceExtensionCampaign { child, receipt_type, output } => {
            match finance_assurance::solvency::compare_extension_campaign(&child, &receipt_type, &output) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceRouteCampaign { split, unified, output } => {
            match finance_assurance::solvency::compare_route_campaign(&split, &unified, &output) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceMigrationCampaign { first, second, axis, output } => {
            match finance_assurance::solvency::compare_migration_campaign(&first, &second, axis, &output) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareFinanceOrderedBatchArchitectures {
            partitioned_developer,
            partitioned_architect,
            complete_developer,
            complete_architect,
            cellc,
        } => match finance_assurance::multi_pool_settlement::compare(
            &partitioned_developer,
            &partitioned_architect,
            &complete_developer,
            &complete_architect,
            &cellc,
        ) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CheckFinanceInventoryAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::inventory::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceClaimSwapAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::claim_swap_batch::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceDelegatedSettlementAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::delegated_settlement::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceForfeitureAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::credit_forfeiture::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceWalletDeadlineAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::wallet_deadlines::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceNativeStorageAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::native_pool_storage::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceNativeRetirementAssurance { developer_dir, architect_dir, cellc } => {
            match finance_assurance::native_pool_retirement::check(&developer_dir, &architect_dir, &cellc) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceNativeRetirementArchitectures {
            staged_developer,
            staged_architect,
            atomic_developer,
            atomic_architect,
            cellc,
        } => {
            match finance_assurance::native_pool_retirement::compare(
                &staged_developer,
                &staged_architect,
                &atomic_developer,
                &atomic_architect,
                &cellc,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceObservationAssurance {
            split_developer,
            split_architect,
            unified_developer,
            unified_architect,
            cellc,
        } => {
            match finance_assurance::price_observation::check(
                &split_developer,
                &split_architect,
                &unified_developer,
                &unified_architect,
                &cellc,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceTickRecovery {
            developer_dir,
            architect_dir,
            cellc,
            require_position_fee_quotes,
            require_price_policy,
            require_price_checkpoints,
        } => {
            match finance_assurance::tick_recovery::check(
                &developer_dir,
                &architect_dir,
                &cellc,
                require_position_fee_quotes,
                require_price_policy,
                require_price_checkpoints,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckFinanceRouteAssurance { split_developer, split_architect, unified_developer, unified_architect, cellc } => {
            match finance_assurance::mixed_routes::check(
                &split_developer,
                &split_architect,
                &unified_developer,
                &unified_architect,
                &cellc,
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CompareCostEvidence { baseline, baseline_multi, candidate, candidate_multi, output } => {
            match cost_comparison::run(&root, &baseline, &baseline_multi, &candidate, &candidate_multi, &output) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckBusinessCorpus { write, release } => match business_corpus::run(&root, write, release) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CheckCryptographicResourceReport { report, lowering } => {
            match business_corpus::validate_novaseal_resource_report(&root, &report, &lowering) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => failure(error),
            }
        }
        Command::CheckExecutableSurface { write } => match executable_surface::run(&root, write) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CheckMarkdownLinks => match repository_checks::check_markdown_links(&root) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CheckSourcePolicy => match repository_checks::check_source_policy(&root) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::CheckPackageContents { package_files } => match repository_checks::check_package_contents(&package_files) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => failure(error),
        },
        Command::WorkspaceVersion => match repository_checks::workspace_version(&root) {
            Ok(version) => {
                println!("{version}");
                ExitCode::SUCCESS
            }
            Err(error) => failure(error),
        },
        Command::ExternalAttestationAdapter { tcb_review, public_template, external_template, output, pretty } => {
            match pinned_novaseal(&root, &root).and_then(|()| {
                external_attestation::run(
                    &root,
                    tcb_review.as_deref(),
                    public_template.as_deref(),
                    external_template.as_deref(),
                    output.as_deref(),
                    pretty,
                )
            }) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::BtcSpvEvidenceAdapter { service_builder_fixtures, template, output, pretty } => {
            match pinned_novaseal(&root, &root).and_then(|()| {
                btc_spv_adapter::run(&root, service_builder_fixtures.as_deref(), template.as_deref(), output.as_deref(), pretty)
            }) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::Bip340TcbReview { output, pretty } => {
            match pinned_novaseal(&root, &root).and_then(|()| bip340_tcb::run(&root, output.as_deref(), pretty)) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::ExternalEvidenceHandoff { btc_spv_adapter, external_attestation_adapter, output, pretty } => {
            match pinned_novaseal(&root, &root).and_then(|()| {
                external_handoff::run(
                    &root,
                    btc_spv_adapter.as_deref(),
                    external_attestation_adapter.as_deref(),
                    output.as_deref(),
                    pretty,
                )
            }) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::ValidateProductionEvidence { report, repo_root, compile_only } => {
            match production_evidence::run(&root, &report, repo_root.as_deref(), compile_only) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::CheckNovasealVerifierPinning => match verifier_pinning::run(&root) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(_) => ExitCode::FAILURE,
            Err(error) => failure(error),
        },
        Command::FiberNodeExperiments {
            repo_root,
            fiber_repo,
            receipt_key,
            cellscript_fungible_artifact,
            bruno_cli,
            bruno_sandbox,
            output,
            pretty,
            run_suite,
            run_all,
            assume_nodes_running,
            timeout_seconds,
        } => match fiber_experiments::run(
            repo_root.as_deref().unwrap_or(&root),
            fiber_repo.as_deref(),
            cellscript_fungible_artifact.as_deref(),
            &bruno_cli,
            &bruno_sandbox,
            output.as_deref(),
            pretty,
            &run_suite,
            run_all,
            assume_nodes_running,
            timeout_seconds,
            receipt_key.as_deref().and_then(|text| hex::decode(text).ok()).as_deref(),
        ) {
            Ok(0) => ExitCode::SUCCESS,
            Ok(_) => ExitCode::FAILURE,
            Err(error) => failure(error),
        },
        Command::NovasealCoreDevnet { repo_root, ckb_repo, ckb_bin, output, run_dir, pretty, keep_node } => {
            let repo_root = repo_root.as_deref().unwrap_or(&root);
            match pinned_novaseal(&root, repo_root).and_then(|()| {
                novaseal_core_live::run(
                    repo_root,
                    ckb_repo.as_deref(),
                    ckb_bin.as_deref(),
                    output.as_deref(),
                    run_dir.as_deref(),
                    pretty,
                    keep_node,
                )
            }) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::NovasealAgreementDevnet { repo_root, ckb_repo, ckb_bin, output, run_dir, pretty, keep_node } => {
            let repo_root = repo_root.as_deref().unwrap_or(&root);
            match pinned_novaseal(&root, repo_root).and_then(|()| {
                novaseal_agreement_live::run(
                    repo_root,
                    ckb_repo.as_deref(),
                    ckb_bin.as_deref(),
                    output.as_deref(),
                    run_dir.as_deref(),
                    pretty,
                    keep_node,
                )
            }) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
        Command::NovasealPlannedDevnet {
            repo_root,
            ckb_repo,
            ckb_bin,
            profile,
            output,
            run_dir,
            pretty,
            keep_node,
            list_contract,
            prepare_artifacts,
            live,
        } => {
            let repo_root = repo_root.as_deref().unwrap_or(&root);
            match pinned_novaseal(&root, repo_root).and_then(|()| {
                novaseal_planned_live::run(
                    repo_root,
                    &profile,
                    output.as_deref(),
                    ckb_repo.as_deref(),
                    ckb_bin.as_deref(),
                    run_dir.as_deref(),
                    pretty,
                    keep_node,
                    list_contract,
                    prepare_artifacts,
                    live,
                )
            }) {
                Ok(0) => ExitCode::SUCCESS,
                Ok(_) => ExitCode::FAILURE,
                Err(error) => failure(error),
            }
        }
    }
}
