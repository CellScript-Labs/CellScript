//! Export an offline finance deployment bundle for either fee route.

#[path = "../../finance_client/fee_deployment.rs"]
mod fee_deployment;
#[path = "support/frozen_artifact.rs"]
mod frozen_artifact;

use anyhow::{bail, ensure, Context, Result};
use camino::Utf8Path;
use cellscript::package::frozen_interface::EntrySelection;
use cellscript::package::{CkbEnvironment, PackageManager};
use cellscript::{ckb_blake2b256, ArtifactAssurance};
use fee_deployment::{ExtensionTerms, FeeDeployment, FeeProgram, RateRoute, TreasuryTerms, MAX_EXTENSION_AMOUNT};
use frozen_artifact::FrozenArtifact;
use serde_json::{json, Value};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const USAGE: &str = "finance_fee_deployment <new-output-dir> <cellc> <chain-id> <genesis-hash> \
    <governor-lock-hash> <beneficiary-lock-hash> <protocol-share-bps> <state-type|child:cell-dep-index> \
    [<extension-authority-lock-hash> <maximum-charge> <maximum-rebate>] [--artifact-assurance compiled|independent]";

#[derive(Clone, Copy)]
enum Route {
    StateType,
    Child(u32),
}

struct Extension {
    authority: [u8; 32],
    maximum_charge: u64,
    maximum_rebate: u64,
}

struct Options {
    output: PathBuf,
    cellc: PathBuf,
    assurance: ArtifactAssurance,
    env: CkbEnvironment,
    genesis: [u8; 32],
    governor: [u8; 32],
    beneficiary: [u8; 32],
    share_bps: u64,
    route: Route,
    extension: Option<Extension>,
}

fn hash(value: &str, field: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(value.strip_prefix("0x").unwrap_or(value)).with_context(|| format!("invalid {field}"))?;
    let bytes: [u8; 32] = bytes.try_into().map_err(|_| anyhow::anyhow!("{field} must contain 32 bytes"))?;
    ensure!(bytes != [0; 32], "{field} must be nonzero");
    Ok(bytes)
}

fn opts() -> Result<Option<Options>> {
    let mut args = env::args().skip(1).collect::<Vec<_>>();
    if args.as_slice() == ["--help"] {
        println!("{USAGE}");
        return Ok(None);
    }
    let assurance = match args.iter().position(|arg| arg == "--artifact-assurance") {
        None => ArtifactAssurance::Compiled,
        Some(index) => {
            let mode = match args.get(index + 1).map(String::as_str) {
                Some("compiled") => ArtifactAssurance::Compiled,
                Some("independent") => ArtifactAssurance::Independent,
                _ => bail!("--artifact-assurance expects compiled or independent"),
            };
            args.drain(index..=index + 1);
            ensure!(!args.iter().any(|arg| arg == "--artifact-assurance"), "select artifact assurance once");
            mode
        }
    };
    let [output, cellc, chain, genesis, governor, beneficiary, share, route, extension @ ..] = args.as_slice() else {
        bail!("{USAGE}");
    };
    let genesis = hash(genesis, "genesis hash")?;
    ensure!(!chain.trim().is_empty(), "set the CKB chain identifier");
    let share_bps: u64 = share.parse().context("invalid protocol share in basis points")?;
    ensure!(share_bps <= 10_000, "protocol share must be at most 10,000 bps");
    let route = match route.as_str() {
        "state-type" => Route::StateType,
        child => Route::Child(child.strip_prefix("child:").context("select state-type or child:cell-dep-index")?.parse()?),
    };
    let extension = match extension {
        [] => None,
        [authority, charge, rebate] => {
            let maximum_charge = charge.parse().context("invalid maximum extension charge")?;
            let maximum_rebate = rebate.parse().context("invalid maximum extension rebate")?;
            ensure!(
                maximum_charge <= MAX_EXTENSION_AMOUNT && maximum_rebate <= MAX_EXTENSION_AMOUNT,
                "extension limits exceed the pool amount domain"
            );
            Some(Extension { authority: hash(authority, "extension authority Lock hash")?, maximum_charge, maximum_rebate })
        }
        _ => bail!("{USAGE}"),
    };
    Ok(Some(Options {
        output: output.into(),
        cellc: fs::canonicalize(cellc).context("locate the chosen cellc executable")?,
        assurance,
        env: CkbEnvironment { chain_id: chain.clone(), genesis_hash: format!("0x{}", hex::encode(genesis)) },
        genesis,
        governor: hash(governor, "governor Lock hash")?,
        beneficiary: hash(beneficiary, "beneficiary Lock hash")?,
        share_bps,
        route,
        extension,
    }))
}

fn copy_sources(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = destination.join(entry.file_name());
        if kind.is_dir() {
            copy_sources(&entry.path(), &target)?;
        } else {
            ensure!(kind.is_file(), "package source must be a regular file: {}", entry.path().display());
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn snapshot(package: &Path, target: &Path, environment: &CkbEnvironment) -> Result<()> {
    copy_sources(&package.join("src"), &target.join("src"))?;
    fs::copy(package.join("Cell.toml"), target.join("Cell.toml"))?;
    let manager = PackageManager::new(target);
    let mut manifest = manager.read_manifest()?;
    manifest.environments.insert("dev".into(), environment.clone());
    manager.write_manifest(&manifest)?;
    Ok(())
}

struct Export<'a> {
    cellc: &'a Path,
    output: &'a Path,
    assurance: ArtifactAssurance,
    artifacts: serde_json::Map<String, Value>,
}

fn fee_program(module: &FrozenArtifact) -> FeeProgram<'_> {
    match module {
        FrozenArtifact::Compiled(module) => FeeProgram::Compiled(module),
        FrozenArtifact::Independent(module) => FeeProgram::Independent(module),
    }
}

impl Export<'_> {
    fn freeze(&mut self, package: &str, selection: EntrySelection, name: &str) -> Result<FrozenArtifact> {
        let root = self.output.join("packages/finance").join(package);
        let lock = root.join("Cell.lock");
        if !lock.exists() {
            let result =
                Command::new(self.cellc).current_dir(&root).args(["lock", "--json"]).env("CELLSCRIPT_OFFLINE", "1").output()?;
            ensure!(result.status.success(), "lock {package}: {}", String::from_utf8_lossy(&result.stderr));
        }
        let locked = fs::read(&lock)?;
        let (kind, entry) = match &selection {
            EntrySelection::Action(name) => ("action", name),
            EntrySelection::Lock(name) => ("lock", name),
            EntrySelection::Artifact(name) => ("artifact", name),
            EntrySelection::Default => bail!("fee deployment requires a named entry"),
        };
        let entry = json!({"kind":kind,"name":entry});
        let module = FrozenArtifact::compile(
            Utf8Path::from_path(&root).context("package path must be UTF-8")?,
            "dev",
            selection,
            self.assurance,
        )
        .with_context(|| format!("freeze {package} as {name}"))?;
        ensure!(fs::read(&lock)? == locked, "compilation changed {package}/Cell.lock");
        module.write(&self.output.join("artifacts"), name)?;
        self.artifacts.insert(
            name.into(),
            json!({
                "package": format!("packages/finance/{package}"),
                "elf": format!("artifacts/{name}.elf"),
                "entry": entry,
                "ckb_code_hash": format!("0x{}", hex::encode(ckb_blake2b256(module.code()))),
                "context_id": fee_program(&module).context_identity(),
            }),
        );
        Ok(module)
    }
}

fn main() -> Result<()> {
    let Some(options) = opts()? else { return Ok(()) };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    fs::create_dir(&options.output).context("create a new deployment output directory")?;
    fs::create_dir(options.output.join("artifacts"))?;
    let packages = options.output.join("packages");
    let finance = packages.join("finance");
    for name in ["asset", "reserve", "lp", "minimum", "pool", "layouts", "deployment", "fee-hook", "protocol-fees"] {
        snapshot(&root.join("finance").join(name), &finance.join(name), &options.env)?;
    }
    snapshot(&root.join("finance_math"), &packages.join("finance_math"), &options.env)?;

    let mut export =
        Export { cellc: &options.cellc, output: &options.output, assurance: options.assurance, artifacts: serde_json::Map::new() };
    let mut source = "module finance_deployment;\n".to_owned();
    for (package, entry) in [
        ("asset", EntrySelection::Action("verify".into())),
        ("reserve", EntrySelection::Lock("verify".into())),
        ("lp", EntrySelection::Action("verify".into())),
        ("minimum", EntrySelection::Lock("verify".into())),
    ] {
        let module = export.freeze(package, entry, package)?;
        let literal = fee_deployment::hash_literal(ckb_blake2b256(module.code()));
        source.push_str(&format!("public fn {package}_code_hash() -> Hash {{ return {literal}; }}\n"));
    }
    let network = fee_deployment::hash_literal(options.genesis);
    source.push_str(&format!("public fn network_domain() -> Hash {{ return {network}; }}\n"));
    source.push_str("public fn allocation_code_hash() -> Hash { return Hash::zero(); }\n");
    fs::write(finance.join("deployment/src/lib.cell"), source)?;

    let hold = export.freeze("fee-hook", EntrySelection::Lock("hold".into()), "fee-hold")?;
    let state_entry = match options.route {
        Route::StateType => "receipt_policy",
        Route::Child(_) => "child_policy",
    };
    let policy = export.freeze("fee-hook", EntrySelection::Action(state_entry.into()), "fee-state")?;
    let callback = match options.route {
        Route::StateType => None,
        Route::Child(index) => {
            Some((export.freeze("fee-hook", EntrySelection::Action("fee_callback".into()), "fee-callback")?, index))
        }
    };
    let state = export.freeze("protocol-fees", EntrySelection::Action("verify".into()), "protocol-state")?;
    let vault = export.freeze("protocol-fees", EntrySelection::Lock("hold_vault".into()), "protocol-vault")?;
    let deployment = FeeDeployment {
        rate: match &callback {
            Some((callback, index)) => {
                RateRoute::Child { policy: fee_program(&policy), callback: fee_program(callback), cell_dep_index: *index }
            }
            None => RateRoute::StateType { policy: fee_program(&policy) },
        },
        hold: fee_program(&hold),
        governor: options.governor,
        treasury: Some(TreasuryTerms {
            state: fee_program(&state),
            vault: fee_program(&vault),
            beneficiary: options.beneficiary,
            share_bps: options.share_bps,
        }),
    };
    let pool = finance.join("pool");
    if let Some(extension) = &options.extension {
        snapshot(&root.join("finance/extension-fees"), &finance.join("extension-fees"), &options.env)?;
        let state = export.freeze("extension-fees", EntrySelection::Action("verify".into()), "extension-state")?;
        let vault = export.freeze("extension-fees", EntrySelection::Lock("hold_extension_vault".into()), "extension-vault")?;
        deployment.prepare_pool_with_extension(
            &pool,
            "dev",
            Some(&ExtensionTerms {
                state: fee_program(&state),
                vault: fee_program(&vault),
                authority: extension.authority,
                maximum_charge: extension.maximum_charge,
                maximum_rebate: extension.maximum_rebate,
            }),
        )?;
    } else {
        deployment.prepare_pool(&pool, "dev")?;
    }
    export.freeze("pool", EntrySelection::Artifact(fee_deployment::ARTIFACT.into()), "fee-pool")?;

    let mut report = json!({
        "schema": "cellscript-finance-fee-build-v1",
        "artifact_assurance": options.assurance,
        "environment": options.env,
        "pool_artifact": fee_deployment::ARTIFACT,
        "pool_lock_entry": fee_deployment::LOCK_ENTRY,
        "fee_state_entry": state_entry,
        "callback_cell_dep_index": callback.as_ref().map(|(_, index)| *index),
        "governor_lock_hash": format!("0x{}", hex::encode(options.governor)),
        "beneficiary_lock_hash": format!("0x{}", hex::encode(options.beneficiary)),
        "protocol_share_bps": options.share_bps,
        "artifacts": export.artifacts,
    });
    if let Some(terms) = &options.extension {
        report["extension"] = json!({
            "authority_lock_hash": format!("0x{}", hex::encode(terms.authority)),
            "maximum_charge": terms.maximum_charge,
            "maximum_rebate": terms.maximum_rebate,
        });
    }
    let path = options.output.join("deployment.json");
    fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
    println!("{}", path.display());
    Ok(())
}
