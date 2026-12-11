//! Exact deployment and signed custody for concentrated extension fees.

use super::*;
use crate::{
    concentrated_extension_quotes::{ExtensionDeployment, ExtensionQuote},
    pool_discovery::index_store,
    route_search::ChainSnapshot,
};
use cellscript::package::{CkbTrustedExternalVerifierConfig, PackageManager};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;

pub(super) const MAXIMUM_CHARGE: u64 = 10;
pub(super) const MAXIMUM_REBATE: u64 = 12;

pub(super) struct Deployment {
    pub(super) vault: Program,
    pub(super) child: Option<Program>,
}

#[derive(Clone, Copy)]
pub(super) enum SettlementShape {
    Single,
    WalletPair,
    MixedPair,
}

impl SettlementShape {
    fn child_entry(self) -> &'static str {
        match self {
            Self::Single => "quote_child",
            Self::WalletPair => "quote_pair_child",
            Self::MixedPair => "quote_mixed_pair_child",
        }
    }

    fn type_entry(self, child: bool) -> &'static str {
        match (self, child) {
            (Self::Single, false) => "verify",
            (Self::Single, true) => "verify_child",
            (Self::WalletPair, false) => "verify_pair",
            (Self::WalletPair, true) => "verify_pair_child",
            (Self::MixedPair, false) => "verify_mixed_pair",
            (Self::MixedPair, true) => "verify_mixed_pair_child",
        }
    }
}

impl Deployment {
    pub(super) fn compile(node: &Backend, finance: &Path, cellc: &Path, child: bool, shape: SettlementShape) -> Result<Self> {
        let artifacts = node.run_dir.join("artifacts");
        let root = finance.join("concentrated-extension");
        let child = if child {
            let child = Program::compile_entry(
                &finance.join("concentrated-extension-policy"),
                "concentrated-extension-child",
                EntrySelection::Action(shape.child_entry().into()),
                cellc,
                node,
                &artifacts,
            )?;
            bind_child(&root, &child, node.deps.len(), shape)?;
            Some(child)
        } else {
            None
        };
        let vault = Program::compile_entry(
            &root,
            "concentrated-extension",
            EntrySelection::Action(shape.type_entry(child.is_some()).into()),
            cellc,
            node,
            &artifacts,
        )?;
        let code = literal(ckb_hash::blake2b_256(vault.code()));
        fs::write(
            finance.join("concentrated-extension-deployment/src/lib.cell"),
            format!("module finance_concentrated_extension_deployment;\npublic fn extension_vault_code_hash() -> Hash {{ return {code}; }}\n"),
        )?;
        Ok(Self { vault, child })
    }
}

fn literal(hash: [u8; 32]) -> String {
    let bytes = hash.iter().map(|byte| format!("\\x{byte:02x}")).collect::<String>();
    format!("Hash::from_bytes(b\"{bytes}\")")
}

fn bind_child(root: &Path, child: &Program, index: usize, shape: SettlementShape) -> Result<()> {
    let entry = shape.type_entry(true);
    let (transition, settled, result_bytes) = match shape {
        SettlementShape::Single => ("valid_transition", "settled_quote(vault_input == 6)", 25),
        SettlementShape::WalletPair => ("valid_pair_transition", "settled_pair_quote()", 49),
        SettlementShape::MixedPair => ("valid_mixed_pair_transition", "settled_mixed_pair_quote()", 49),
    };
    let hash = ckb_hash::blake2b_256(child.code());
    let manager = PackageManager::new(root);
    let mut manifest = manager.read_manifest()?;
    manifest.deploy.ckb.get_or_insert_with(Default::default).trusted_external_verifiers.push(CkbTrustedExternalVerifierConfig {
        proof_policy: None,
        schema: "cellscript-trusted-external-verifier-v1".into(),
        name: "concentrated-extension-quote".into(),
        scope: format!("action:{entry}"),
        operation: "spawn-wait".into(),
        adapter: format!("bytes-output-v1:{result_bytes}"),
        code_hash: hex::encode(hash),
        hash_type: "data".into(),
        source_identity: format!("finance_concentrated_extension_policy::{}", child.entry),
        applicability: "fixed-role concentrated swaps with independently backed adjustments".into(),
        trust_basis: "exact frozen CellScript Action and verified source closure".into(),
        guarantees: vec!["returns the packed adjustment for the live sold-asset reserve and signed terms".into()],
    });
    manager.write_manifest(&manifest)?;
    let source = root.join("src/main.cell");
    let mut text = fs::read_to_string(&source)?;
    let code = literal(hash);
    text.push_str(&format!(
        "\npublic action {entry}(witness vault_input: u64, witness vault_output: u64) {{\n\
         \x20   require {transition}(vault_input, vault_output);\n\
         \x20   if vault_input != 0 {{\n\
         \x20       let expected = {settled};\n\
         \x20       require expected.accepted;\n\
         \x20       let computed = ckb::trusted_spawn_read_cell_dep_bytes({index}, {code}, {result_bytes});\n\
         \x20       require ckb::hash_data_packed(computed) == ckb::hash_data_packed(expected);\n\
         \x20   }}\n}}\n",
    ));
    fs::write(source, text)?;
    Ok(())
}

pub(super) fn vault_program(programs: &Programs) -> Result<&Program> {
    programs.extension.as_ref().map(|deployment| &deployment.vault).context("missing extension deployment")
}

pub(super) fn witness(programs: &Programs, input: u64, output: u64) -> Result<packed::WitnessArgs> {
    vault_program(programs)?.witness(&[Arg::U64(input), Arg::U64(output)])
}

struct Scope {
    pool: packed::Byte32,
    identity: packed::Script,
    owner: packed::Script,
    assets: [packed::Script; 2],
}

impl Scope {
    fn new(programs: &Programs, key: &PoolKey, identity: &packed::Script, owner: packed::Script) -> Result<Self> {
        let pool = identity.calc_script_hash();
        let identity = vault_program(programs)?.script(pool.as_slice());
        Ok(Self { pool, identity, owner, assets: key.assets.clone() })
    }

    fn outputs(&self, network: [u8; 32], programs: &Programs, revision: u64, [a, b]: [u128; 2]) -> Result<[Cell; 3]> {
        let reserve_code = programs.reserve.script(&[]).code_hash();
        let data = vault_program(programs)?.data(
            "ExtensionVault",
            &[
                ("pool", self.pool.as_slice().to_vec()),
                ("network", network.to_vec()),
                ("asset_a", script_hash(&self.assets[0]).to_vec()),
                ("asset_b", script_hash(&self.assets[1]).to_vec()),
                ("reserve_code", reserve_code.as_slice().to_vec()),
                ("position_code", programs.position.script(&[]).code_hash().as_slice().to_vec()),
                ("receipt_code", programs.swap.script(&[]).code_hash().as_slice().to_vec()),
                ("maximum_charge", MAXIMUM_CHARGE.to_le_bytes().to_vec()),
                ("maximum_rebate", MAXIMUM_REBATE.to_le_bytes().to_vec()),
                ("revision", revision.to_le_bytes().to_vec()),
                ("balance_a", a.to_le_bytes().to_vec()),
                ("balance_b", b.to_le_bytes().to_vec()),
            ],
        )?;
        Ok([
            cell(self.owner.clone(), Some(self.identity.clone()), data),
            reserve_cell(&programs.reserve, &self.assets[0], &self.identity, &self.owner, a)?,
            reserve_cell(&programs.reserve, &self.assets[1], &self.identity, &self.owner, b)?,
        ])
    }
}

pub(super) fn opening(node: &Backend, programs: &Programs, key: &PoolKey, pool: &packed::Script, owner: u8) -> Result<[Cell; 3]> {
    Scope::new(programs, key, pool, node.owner(owner))?.outputs(node.network_domain, programs, 0, [0; 2])
}

pub(super) struct Vault {
    scope: Scope,
    pub(super) points: [packed::OutPoint; 3],
    pub(super) balances: [u128; 2],
    revision: u64,
}

impl Vault {
    pub(super) fn connect(node: &mut Backend, programs: &Programs, pool: &Pool, owner: u8) -> Result<Self> {
        let scope = Scope::new(programs, &pool.key, &pool.identity, node.owner(owner))?;
        let points = [5, 6, 7].map(|index| packed::OutPoint::new(pool.state.tx_hash(), index));
        let vault = Self { scope, points, balances: [0; 2], revision: 0 };
        vault.confirm(node, programs)?;
        Ok(vault)
    }

    pub(super) fn observe_quote(
        &self,
        node: &mut Backend,
        programs: &Programs,
        pool: &Pool,
        origin: ChainSnapshot,
    ) -> Result<ExtensionQuote> {
        let deployment = programs.extension.as_ref().context("missing extension deployment")?;
        let mut read_code = |program: &Program| -> Result<ProtocolBundleLiveCellObservation> {
            let point = node.code_points.get(&program.name).context("extension code was not deployed")?.clone();
            ensure!(
                node.deps.iter().any(|dep| dep.out_point() == point && dep.dep_type().as_slice() == [0]),
                "extension code is outside the admitted dependencies"
            );
            let (output, data) = node.refresh(&point)?;
            Ok(ProtocolBundleLiveCellObservation { out_point: point, output, data })
        };
        let vault_code = read_code(&deployment.vault)?;
        let child_code = deployment.child.as_ref().map(read_code).transpose()?;
        let quote = ExtensionDeployment {
            pool: &pool.identity,
            key: &pool.key,
            authority: &self.scope.owner,
            vault_code: &vault_code,
            child_code: child_code.as_ref(),
            vault_metadata: &deployment.vault.metadata,
            reserve_metadata: &programs.reserve.metadata,
            position_code: ckb_hash::blake2b_256(programs.position.code()),
            receipt_code: ckb_hash::blake2b_256(programs.swap.code()),
            entry: &deployment.vault.entry,
        }
        .discover(origin, &node.rpc, &index_store(&node.run_dir)?, 64, 4096)?;
        ensure!(
            quote.vault.cells == self.points && quote.vault.revision == self.revision && quote.vault.balances == self.balances,
            "the indexed extension custody differs from the committed fixture lineage"
        );
        Ok(quote)
    }

    pub(super) fn successor(&self, node: &Backend, programs: &Programs, balances: [u128; 2]) -> Result<[Cell; 3]> {
        self.scope.outputs(node.network_domain, programs, self.revision + 1, balances)
    }

    pub(super) fn advance(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        points: &[packed::OutPoint],
        balances: [u128; 2],
    ) -> Result<()> {
        self.points.clone_from_slice(points);
        self.balances = balances;
        self.revision += 1;
        self.confirm(node, programs)
    }

    pub(super) fn confirm(&self, node: &mut Backend, programs: &Programs) -> Result<()> {
        let expected = self.scope.outputs(node.network_domain, programs, self.revision, self.balances)?;
        for (point, expected) in self.points.iter().zip(expected) {
            ensure!(node.refresh(point)? == expected, "extension vault differs from actual signed backing");
        }
        Ok(())
    }

    pub(super) fn manage(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        authority: &mut Wallet,
        holdings: &mut [packed::OutPoint; 2],
        balances: [u128; 2],
        budget: &CommitBudget,
    ) -> Result<Value> {
        let opening = self.balances;
        let deposit = opening == [0; 2];
        let name = if deposit { "range-extension-prefund" } else { "range-extension-withdraw" };
        let mut outputs = self.successor(node, programs, balances)?.to_vec();
        let mut unsigned_wallet = [0u128; 2];
        for lane in 0..2 {
            let amount = value(node, &holdings[lane])?;
            unsigned_wallet[lane] = amount
                .checked_add(opening[lane])
                .and_then(|amount| amount.checked_sub(balances[lane]))
                .context("unfunded extension reserve")?;
            outputs.push(token_cell(&programs.asset, node, &self.scope.assets[lane], authority.key, unsigned_wallet[lane])?);
        }
        outputs.push(cell(self.scope.owner.clone(), None, vec![]));
        let mut inputs = self.points.to_vec();
        inputs.extend(holdings.clone());
        inputs.push(authority.funding()?);
        let tx = node.build(&inputs, outputs, 5, vec![witness(programs, 0, 0)?])?;
        let (signed, admission) = submit_programs(node, &programs.all(), &tx, budget)?;
        let points = node.complete_submitted(&signed, name, admission)?;
        self.advance(node, programs, &points[..3], balances)?;
        holdings.clone_from_slice(&points[3..5]);
        let wallet = [value(node, &holdings[0])?, value(node, &holdings[1])?];
        ensure!(wallet == unsigned_wallet, "extension wallet differs from signed management");
        Ok(json!({"opening":opening,"closing":balances,"wallet":wallet}))
    }
}

pub(super) fn seed_wallet(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    trader: &mut Wallet,
    trader_assets: &mut [packed::OutPoint; 2],
    (recipient, label): (u8, &str),
    budget: &CommitBudget,
) -> Result<[packed::OutPoint; 2]> {
    const SEED: u128 = 200;
    let mut inputs = trader_assets.to_vec();
    inputs.push(trader.funding()?);
    let mut outputs = Vec::new();
    for (asset, point) in pool.key.assets.iter().zip(trader_assets.iter()) {
        let change = value(node, point)?.checked_sub(SEED).context("extension authority funding source")?;
        outputs.extend([
            token_cell(&programs.asset, node, asset, trader.key, change)?,
            token_cell(&programs.asset, node, asset, recipient, SEED)?,
        ]);
    }
    outputs.push(cell(node.owner(trader.key), None, vec![]));
    let tx = node.build(&inputs, outputs, 4, vec![])?;
    let (signed, admission) = submit_programs(node, &programs.all(), &tx, budget)?;
    let points = node.complete_submitted(&signed, label, admission)?;
    *trader_assets = [points[0].clone(), points[2].clone()];
    Ok([points[1].clone(), points[3].clone()])
}
