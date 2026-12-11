//! Compare the complete signed balance sheets of the two treasury designs.

use super::*;

fn history(report: &Value) -> Result<(Vec<Value>, Vec<Value>)> {
    let programs = Programs::read(report)?;
    let network = hex_field(report, "genesis_header_hash")?;
    ensure!(network.len() == 32, "invalid treasury network identity");
    let mut ledger = Ledger::default();
    let mut tip = None;
    let (mut funding, mut operations) = (Vec::new(), Vec::new());
    for case in report["cases"].as_array().context("missing treasury history")? {
        let name = case["case"].as_str().context("missing treasury case name")?;
        let tx = validate_signed(case).with_context(|| format!("{name}: treasury transaction"))?;
        match case["status"].as_str() {
            Some("node-committed") => {
                check_commitment(case, &mut tip)?;
                let bootstrap = name.starts_with(BOOTSTRAP);
                ensure!(!bootstrap || operations.is_empty(), "treasury bootstrap appeared after execution");
                let step = ledger
                    .commit(case, &tx, &programs, &network, bootstrap)
                    .with_context(|| format!("{name}: treasury balance sheet"))?;
                if bootstrap {
                    funding.push(step);
                } else {
                    operations.push(step);
                }
            }
            Some("node-dry-run-rejected") => {
                ensure!(case["submitted"] == false, "rejected treasury candidate was submitted");
                ledger.inputs(case, &tx.raw(), false).with_context(|| format!("{name}: rejected treasury predecessor"))?;
            }
            _ => anyhow::bail!("{name}: unsupported treasury history case"),
        }
    }
    ensure!(!funding.is_empty() && !operations.is_empty(), "missing signed treasury lifecycle");
    Ok((funding, operations))
}

fn normalized(step: &Value) -> Result<Value> {
    let accounts = &step["accounts"];
    let pools = accounts["pool_accounts"].as_object().context("missing pool accounts")?;
    ensure!(pools.len() <= 1, "treasury comparison expects a single concentrated pool");
    let pool = pools.iter().next().map(|(id, state)| {
        let mut state = state.clone();
        if let Some(external) = accounts["protocol_treasuries"].get(id) {
            for side in [0, 1] {
                state[side]["protocol_fees"] = external["balances"][side].clone();
            }
        }
        state
    });
    let mut positions = accounts["positions"].as_object().context("missing live Positions")?.values().cloned().collect::<Vec<_>>();
    for position in &mut positions {
        position.as_object_mut().context("invalid live Position account")?.remove("pool_type_hash");
    }
    positions.sort_by_cached_key(Value::to_string);
    let mut claims = BTreeMap::new();
    for (id, vault) in accounts["claim_vaults"].as_object().context("missing live Claim vaults")? {
        let asset = vault["asset_type_hash"].as_str().context("treasury Claim must have a typed asset")?;
        let holders = accounts["claim_holders"].get(id).cloned().unwrap_or_else(|| json!({}));
        ensure!(
            claims.insert(asset, json!({"vault":vault,"holders":holders})).is_none(),
            "treasury has multiple Claim vaults for the same asset"
        );
    }
    Ok(json!({"pool":pool,"positions":positions,"claims":claims,
        "issued":accounts["assets"],"wallets":accounts["wallet_assets"],"fee_shannons":step["fee_shannons"]}))
}

pub(in crate::finance_assurance) fn compare(in_pool: &Value, independent: &Value) -> Result<Value> {
    let (in_pool_funding, in_pool_steps) = history(in_pool)?;
    let (independent_funding, independent_steps) = history(independent)?;
    ensure!(in_pool_steps.len() == independent_steps.len(), "custody histories have different numbers of signed operations");
    let mut checkpoints = Vec::new();
    for (left, right) in in_pool_steps.into_iter().zip(independent_steps) {
        let name = &left["case"];
        let economics = normalized(&left)?;
        ensure!(name == &right["case"], "custody histories differ in signed order at {name}");
        let other = normalized(&right)?;
        if economics != other {
            let fields = economics.as_object().context("invalid treasury economics")?;
            let difference = fields.keys().find(|key| economics[*key] != other[*key]);
            anyhow::bail!("{name}: custody checkpoint differs in {difference:?}");
        }
        checkpoints.push(json!({"case":name,"economics":economics,"in_pool":left,"independent":right}));
    }
    Ok(json!({"schema":"cellscript-finance-concentrated-custody-solvency-v1","status":"passed",
        "evidence_tier":"stateful-local-node","genesis_header_hash":in_pool["genesis_header_hash"],
        "compiler_binary_hash":in_pool["compiler_binary_hash"],"ckb_binary_hash":in_pool["ckb_binary_hash"],
        "application_binary_hash":in_pool["application_binary_hash"],
        "model_blake2b":hex0x(&ckb_blake2b256(include_bytes!("accounts.rs"))?),
        "ledger_blake2b":hex0x(&ckb_blake2b256(include_bytes!("../solvency.rs"))?),
        "comparison_blake2b":hex0x(&ckb_blake2b256(include_bytes!("treasury.rs"))?),
        "bootstrap":{"in_pool":in_pool_funding,"independent":independent_funding},"checkpoints":checkpoints}))
}
