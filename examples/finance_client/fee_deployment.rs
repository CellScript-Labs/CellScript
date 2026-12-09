//! Bind the governed pool to frozen CKB fee programs before locking the package.

use anyhow::{ensure, Context, Result};
use cellscript::artifact::ArtifactDeclaration;
use cellscript::package::frozen_interface::{FrozenCompiledModule, FrozenPackageModule};
use cellscript::package::{CkbEnvironment, CkbTrustedExternalVerifierConfig, Dependency, DetailedDependency, PackageManager};
use cellscript::{ckb_blake2b256, CompileMetadata};
use ckb_types::{packed, prelude::*};
use serde::Deserialize;
use std::{fs, path::Path};

pub const ARTIFACT: &str = "fee_pool";
pub const LOCK_ENTRY: &str = "verify_fee";
pub const MAX_EXTENSION_AMOUNT: u64 = 1_000_000_000_000;

#[derive(Clone, Copy)]
pub enum FeeProgram<'a> {
    Compiled(&'a FrozenCompiledModule),
    Independent(&'a FrozenPackageModule),
}

impl<'a> From<&'a FrozenPackageModule> for FeeProgram<'a> {
    fn from(module: &'a FrozenPackageModule) -> Self {
        Self::Independent(module)
    }
}

impl FeeProgram<'_> {
    pub(super) fn context_identity(&self) -> &str {
        match self {
            Self::Compiled(module) => module.context_identity(),
            Self::Independent(module) => module.context_identity(),
        }
    }
}

pub enum RateRoute<'a> {
    Child { policy: FeeProgram<'a>, callback: FeeProgram<'a>, cell_dep_index: u32 },
    StateType { policy: FeeProgram<'a> },
}

pub struct TreasuryTerms<'a> {
    pub state: FeeProgram<'a>,
    pub vault: FeeProgram<'a>,
    pub beneficiary: [u8; 32],
    pub share_bps: u64,
}

pub struct ExtensionTerms<'a> {
    pub state: FeeProgram<'a>,
    pub vault: FeeProgram<'a>,
    pub authority: [u8; 32],
    pub maximum_charge: u64,
    pub maximum_rebate: u64,
}

pub struct FeeDeployment<'a> {
    pub rate: RateRoute<'a>,
    pub hold: FeeProgram<'a>,
    pub governor: [u8; 32],
    pub treasury: Option<TreasuryTerms<'a>>,
}

#[derive(Deserialize)]
struct FrozenNetwork {
    chain_id: String,
    network_genesis: String,
}

fn frozen_program(program: FeeProgram<'_>, environment: &CkbEnvironment, module: &str, entry: &str, action: bool) -> Result<[u8; 32]> {
    let context = match program {
        FeeProgram::Compiled(module) => module.context_bytes()?,
        FeeProgram::Independent(module) => module.context_bytes()?,
    };
    let network: FrozenNetwork = serde_json::from_slice(&context)?;
    ensure!(
        network.chain_id == environment.chain_id && network.network_genesis == environment.genesis_hash,
        "{module}::{entry} must be frozen for the pool's chain and genesis"
    );
    let checked_metadata;
    let (elf, metadata) = match program {
        FeeProgram::Compiled(module) => (module.artifact(), module.metadata()),
        FeeProgram::Independent(module) => {
            let [elf, metadata, ..] = module.bundle();
            checked_metadata = serde_json::from_slice::<CompileMetadata>(metadata)?;
            (elf, &checked_metadata)
        }
    };
    let matches_entry = if action {
        metadata.locks.is_empty() && metadata.actions.len() == 1 && metadata.actions[0].name == entry
    } else {
        metadata.actions.is_empty() && metadata.locks.len() == 1 && metadata.locks[0].name == entry
    };
    ensure!(
        metadata.module == module && metadata.target_profile.name == "ckb" && matches_entry,
        "expected the frozen CKB artifact for {module}::{entry}"
    );
    Ok(ckb_blake2b256(elf))
}

pub(super) fn hash_literal(hash: [u8; 32]) -> String {
    let bytes = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    format!("Hash::from_bytes(b\"{bytes}\")")
}

fn local_dependency(path: &str) -> Dependency {
    Dependency::Detailed(DetailedDependency {
        version: "*".into(),
        namespace: None,
        package: None,
        resolver: None,
        git: None,
        branch: None,
        tag: None,
        rev: None,
        path: Some(path.into()),
        optional: false,
        features: Vec::new(),
        default_features: true,
        use_environment: None,
        environment_independent: false,
        allow_unverified: false,
        allow_quarantined: false,
    })
}

impl FeeDeployment<'_> {
    /// Prepare an isolated copy of the standard finance package tree. The caller
    /// explicitly resolves a new lock after this step, then freezes `fee_pool`.
    pub fn prepare_pool(&self, root: &Path, environment_name: &str) -> Result<()> {
        self.prepare_pool_with_extension(root, environment_name, None)
    }

    pub fn prepare_pool_with_extension(
        &self,
        root: &Path,
        environment_name: &str,
        extension: Option<&ExtensionTerms<'_>>,
    ) -> Result<()> {
        let manager = PackageManager::new(root);
        let mut manifest = manager.read_manifest()?;
        ensure!(manifest.package.name == "finance_pool", "select a finance_pool package snapshot");
        ensure!(manifest.artifacts.is_empty(), "select a fresh finance_pool snapshot without artifact declarations");
        ensure!(
            manifest.deploy.ckb.as_ref().is_none_or(|ckb| ckb.trusted_external_verifiers.is_empty()),
            "the fee deployment cannot replace existing verifier bindings"
        );
        ensure!(self.governor != [0; 32], "set a nonzero governor Lock hash");
        let environment = manifest.environments.get(environment_name).context("pin the pool's CKB environment before preparing")?;
        let hold_hash = frozen_program(self.hold, environment, "finance_fee_hook", "hold", false)?;
        let hold_script = packed::Script::new_builder().code_hash(hold_hash.pack()).hash_type(4u8).build();
        let (policy, policy_hash, callback) = match self.rate {
            RateRoute::Child { policy, callback, cell_dep_index } => (
                policy,
                frozen_program(policy, environment, "finance_fee_hook", "child_policy", true)?,
                Some((callback, frozen_program(callback, environment, "finance_fee_hook", "fee_callback", true)?, cell_dep_index)),
            ),
            RateRoute::StateType { policy } => {
                (policy, frozen_program(policy, environment, "finance_fee_hook", "receipt_policy", true)?, None)
            }
        };
        ensure!(
            policy.context_identity() == self.hold.context_identity(),
            "the FeeState and holding Lock must share one frozen package"
        );
        let treasury = self
            .treasury
            .as_ref()
            .map(|terms| {
                ensure!(
                    terms.beneficiary != [0; 32] && terms.share_bps <= 10_000,
                    "invalid beneficiary Lock hash or protocol fee share"
                );
                ensure!(
                    !manifest.dependencies.contains_key("finance_protocol_fees"),
                    "the fee deployment cannot replace the protocol treasury dependency"
                );
                ensure!(
                    terms.state.context_identity() == terms.vault.context_identity(),
                    "the ProtocolState and vault Lock must share one frozen package"
                );
                Ok(TreasuryPin {
                    state: frozen_program(terms.state, environment, "finance_protocol_fees", "verify", true)?,
                    vault: frozen_program(terms.vault, environment, "finance_protocol_fees", "hold_vault", false)?,
                    beneficiary: terms.beneficiary,
                    share_bps: terms.share_bps,
                })
            })
            .transpose()?;
        let extension = extension
            .map(|terms| {
                ensure!(treasury.is_some(), "the extension profile requires the independent protocol treasury");
                ensure!(
                    terms.authority != [0; 32]
                        && terms.maximum_charge <= MAX_EXTENSION_AMOUNT
                        && terms.maximum_rebate <= MAX_EXTENSION_AMOUNT,
                    "invalid extension authority or amount bounds"
                );
                ensure!(
                    terms.state.context_identity() == terms.vault.context_identity(),
                    "the ExtensionState and vault Lock must share one frozen package"
                );
                ensure!(
                    !manifest.dependencies.contains_key("finance_extension_fees"),
                    "the fee deployment cannot replace the extension treasury dependency"
                );
                Ok(ExtensionPin {
                    state: frozen_program(terms.state, environment, "finance_extension_fees", "verify", true)?,
                    vault: frozen_program(terms.vault, environment, "finance_extension_fees", "hold_extension_vault", false)?,
                    authority: terms.authority,
                    maximum_charge: terms.maximum_charge,
                    maximum_rebate: terms.maximum_rebate,
                })
            })
            .transpose()?;
        let path = root.join(&manifest.package.entry);
        let source = fs::read_to_string(&path)?;
        let parsed = cellscript::parser::parse(&cellscript::lexer::lex(&source)?)?;
        ensure!(parsed.name == "finance_pool", "expected the finance_pool source module");
        ensure!(
            !parsed.items.iter().any(|item| matches!(item, cellscript::ast::Item::Lock(lock) if lock.name == LOCK_ENTRY)),
            "select a fresh finance_pool source without the fee entry"
        );
        let check_rate = if let Some((callback, hash, index)) = callback {
            ensure!(
                policy.context_identity() == callback.context_identity(),
                "the FeeState and callback must share one frozen package"
            );
            let binding = CkbTrustedExternalVerifierConfig {
                proof_policy: None,
                schema: "cellscript-trusted-external-verifier-v1".into(),
                name: "swap-fee-bps".into(),
                scope: format!("lock:{LOCK_ENTRY}"),
                operation: "spawn-wait".into(),
                adapter: "u64-output-v1".into(),
                code_hash: hex::encode(hash),
                hash_type: "data".into(),
                source_identity: "finance_fee_hook::fee_callback".into(),
                applicability: "fixed-role wallet swaps with a continuing FeeState".into(),
                trust_basis: "compiled frozen CellScript package and matched complete CKB transactions".into(),
                guarantees: vec!["returns the authenticated basis point rate for this epoch and mode".into()],
            };
            manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers.push(binding);
            format!("require ckb::trusted_spawn_read_cell_dep_u64({index}, {}) == quoted_fee;", hash_literal(hash))
        } else {
            String::new()
        };
        let mut source = source;
        if treasury.is_some() {
            manifest.dependencies.insert("finance_protocol_fees".into(), local_dependency("../protocol-fees"));
            source.push_str("\nuse finance_protocol_fees::{ProtocolState, protocol_gross};\n");
        }
        if extension.is_some() {
            manifest.dependencies.insert("finance_extension_fees".into(), local_dependency("../extension-fees"));
            source.push_str("\nuse finance_extension_fees::{ExtensionState, extension_adjustment};\n");
        }
        source.push_str(&fee_entry(
            policy_hash,
            hold_script.calc_script_hash().unpack(),
            self.governor,
            &check_rate,
            treasury,
            extension,
        ));
        cellscript::parser::parse(&cellscript::lexer::lex(&source)?)?;
        manifest.artifacts.push(ArtifactDeclaration::single_lock_group(ARTIFACT, LOCK_ENTRY));
        manager.write_manifest(&manifest)?;
        fs::write(path, source)?;
        Ok(())
    }
}

struct TreasuryPin {
    state: [u8; 32],
    vault: [u8; 32],
    beneficiary: [u8; 32],
    share_bps: u64,
}

struct ExtensionPin {
    state: [u8; 32],
    vault: [u8; 32],
    authority: [u8; 32],
    maximum_charge: u64,
    maximum_rebate: u64,
}

fn extension_checks(pin: Option<ExtensionPin>, hold_hash: &str) -> (String, String, &'static str) {
    let Some(pin) = pin else {
        return (String::new(), String::new(), "wallet_charge: 0, wallet_rebate: 0, wallet_cap: 0");
    };
    let state_hash = hash_literal(pin.state);
    let vault_hash = hash_literal(pin.vault);
    let authority = hash_literal(pin.authority);
    let maximum_charge = pin.maximum_charge;
    let maximum_rebate = pin.maximum_rebate;
    (
        format!(
            r#"
        let extension = source::output(12);
        ckb::require_cell_type_script_hash_type(extension, {state_hash}, 4);
        ckb::require_cell_type_args32(extension, ckb::cell_type_hash(pool).0);
        ckb::require_cell_lock_hash(extension, {hold_hash});
        require ckb::cell_data_size(extension) == 208;
        let extension_terms = ckb::output::<ExtensionState>(12).data;
        require (extension_terms.authority == {authority}) && (extension_terms.maximum_charge == {maximum_charge}) && (extension_terms.maximum_rebate == {maximum_rebate});
        let extension_vault = source::output(13);
        ckb::require_cell_lock_script_hash_type(extension_vault, {vault_hash}, 4);
        ckb::require_cell_lock_args32(extension_vault, ckb::cell_type_hash(extension).0);
        ckb::require_cell_lock_hash(source::output(14), ckb::cell_lock_hash(extension_vault));
"#
        ),
        format!(
            r#"
    let extension = source::input(10);
    ckb::require_cell_type_script_hash_type(extension, {state_hash}, 4);
    ckb::require_cell_type_args32(extension, ckb::cell_type_hash(source::input(0)).0);
    ckb::require_cell_type_hash(source::output(10), ckb::cell_type_hash(extension));
    let adjustment = extension_adjustment();
    require (adjustment.kind <= 2) && (adjustment.maximum_wallet_debit != 0);
    let charge = if adjustment.kind == 1 {{ adjustment.amount }} else {{ 0 }};
    let rebate = if adjustment.kind == 2 {{ adjustment.amount }} else {{ 0 }};
"#
        ),
        "wallet_charge: charge, wallet_rebate: rebate, wallet_cap: adjustment.maximum_wallet_debit",
    )
}

fn fee_entry(
    policy: [u8; 32],
    hold: [u8; 32],
    governor: [u8; 32],
    check_rate: &str,
    treasury: Option<TreasuryPin>,
    extension: Option<ExtensionPin>,
) -> String {
    let policy_hash = hash_literal(policy);
    let hold_hash = hash_literal(hold);
    let governor = hash_literal(governor);
    let (extension_genesis, extension_trade, adjustment) = extension_checks(extension, &hold_hash);
    let liquidity = if treasury.is_some() {
        r#"
    if (mode == 3) || (mode == 4) {
        require (input_base == 0) && (quoted_fee == 0) && (fee_epoch == 0);
        require check_pool(mode, input_base, output_base, amounts, owner);
        return true;
    }
"#
    } else {
        ""
    };
    let (treasury_genesis, charges) = if let Some(treasury) = treasury {
        let type_hash = hash_literal(treasury.state);
        let vault_hash = hash_literal(treasury.vault);
        let beneficiary = hash_literal(treasury.beneficiary);
        let share_bps = treasury.share_bps;
        (
            format!(
                r#"
        let treasury = source::output(9);
        ckb::require_cell_type_script_hash_type(treasury, {type_hash}, 4);
        ckb::require_cell_type_args32(treasury, ckb::cell_type_hash(pool).0);
        ckb::require_cell_lock_hash(treasury, {hold_hash});
        require ckb::cell_data_size(treasury) == 200;
        let terms = ckb::output::<ProtocolState>(9).data;
        require (terms.beneficiary == {beneficiary}) && (terms.share_bps == {share_bps});
        let vault = source::output(10);
        ckb::require_cell_lock_script_hash_type(vault, {vault_hash}, 4);
        ckb::require_cell_lock_args32(vault, ckb::cell_type_hash(treasury).0);
        ckb::require_cell_lock_hash(source::output(11), ckb::cell_lock_hash(vault));
"#
            ),
            format!(
                r#"
    let treasury = source::input(7);
    ckb::require_cell_type_script_hash_type(treasury, {type_hash}, 4);
    ckb::require_cell_type_args32(treasury, ckb::cell_type_hash(source::input(0)).0);
    ckb::require_cell_type_hash(source::output(7), ckb::cell_type_hash(treasury));
    let gross = protocol_gross();
    require gross != 0;
    let charges = SwapFee::Protocol(new SwapCharges {{ bps: quoted_fee, gross, share_bps: {share_bps}, {adjustment} }});
"#
            ),
        )
    } else {
        (String::new(), "let charges = SwapFee::Authenticated(quoted_fee);".to_string())
    };
    format!(
        r#"
public lock {LOCK_ENTRY}(witness mode: u64, witness input_base: u64, witness output_base: u64, witness a_max: u128,
    witness b_max: u128, witness shares: u128, witness min_a: u128, witness min_b: u128, witness owner: Hash,
    witness quoted_fee: u64, witness fee_epoch: u64,) {{
    let amounts = new WitnessAmounts {{ a_max, b_max, shares, min_a, min_b }};
    let pool = source::output(0);
    require output_base == 0;
    if mode == 0 {{
        require (input_base == 1) && (quoted_fee == 0) && (fee_epoch == 0);
        let policy = source::output(8);
        ckb::require_cell_type_script_hash_type(policy, {policy_hash}, 4);
        ckb::require_cell_type_args32(policy, ckb::cell_type_hash(pool).0);
        ckb::require_cell_lock_hash(policy, {hold_hash});
        require ckb::cell_data_size(policy) == 144;
        require Hash::from_bytes(ckb::cell_data_bytes32(policy, 32)) == {governor};
        {treasury_genesis}
        {extension_genesis}
        require check_pool(mode, input_base, output_base, amounts, owner);
        return true;
    }}
    {liquidity}
    require (input_base == 0) && ((mode == 1) || (mode == 2) || (mode == 10) || (mode == 11));
    require quoted_fee <= 1000;
    let old = source::input(6);
    let next = source::output(6);
    ckb::require_cell_type_script_hash_type(old, {policy_hash}, 4);
    ckb::require_cell_type_args32(old, ckb::cell_type_hash(source::input(0)).0);
    ckb::require_cell_type_hash(next, ckb::cell_type_hash(old));
    {check_rate}
    {extension_trade}
    {charges}
    require check_pool_execution(mode, input_base, output_base, amounts, owner, false, charges);
    return true;
}}
"#
    )
}
