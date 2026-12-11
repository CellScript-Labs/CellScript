//! Materialize the independent custody Cells with the emitted schema codecs.

use super::{fee_claims::Payee, governed_fees::Collection, *};
use crate::concentrated_pool::{Digest, PoolFeePolicy};

const STATE_INDEX: u32 = 5;

pub(super) struct VaultKey {
    identity: packed::Script,
    assets: [packed::Script; 2],
    pool: Digest,
    policy: Digest,
    network: Digest,
    beneficiary: Digest,
    ceiling: u64,
}

pub(super) struct Vault {
    key: VaultKey,
    points: [packed::OutPoint; 3],
    pub(super) revision: u64,
    pub(super) balances: [u128; 2],
}

pub(super) fn origin(
    node: &mut Backend,
    programs: &Programs,
    key: &PoolKey,
    pool: &packed::Script,
    dependency: &packed::CellDep,
) -> Result<VaultKey> {
    let Some(PoolFeePolicy::ExternalTreasury(policy)) = key.fee_policy else {
        anyhow::bail!("independent vault requires a pool bound to an external treasury");
    };
    let vault = program(programs)?;
    let policy_program = programs.fee_policy.as_ref().context("missing treasury policy program")?;
    let (cell, data) = node.refresh(&dependency.out_point())?;
    let identity = cell.type_().to_opt().context("treasury policy has no Type Script")?;
    ensure!(script_hash(&identity) == policy && identity.code_hash() == policy_program.script(&[]).code_hash());
    let layout = fixed_cell_contracts(&policy_program.metadata)?.remove("TreasuryPolicy").context("missing treasury policy layout")?;
    let fields = layout.decode_fields(&data)?;
    let pool = script_hash(pool);
    Ok(VaultKey {
        identity: vault.script(&pool),
        assets: key.assets.clone(),
        pool,
        policy,
        network: key.network,
        beneficiary: fields["beneficiary"].try_into()?,
        ceiling: key.fee,
    })
}

pub(super) fn program(programs: &Programs) -> Result<&Program> {
    programs.fee_vault.as_ref().context("missing independent vault program")
}

impl VaultKey {
    pub(super) fn outputs(&self, programs: &Programs, revision: u64, balances: [u128; 2]) -> Result<[Cell; 3]> {
        let lock = programs.state_lock.script(&script_hash(&self.identity));
        let data = program(programs)?.data(
            "ProtocolVault",
            &[
                ("pool", self.pool.to_vec()),
                ("policy", self.policy.to_vec()),
                ("network", self.network.to_vec()),
                ("asset_a", script_hash(&self.assets[0]).to_vec()),
                ("asset_b", script_hash(&self.assets[1]).to_vec()),
                ("beneficiary", self.beneficiary.to_vec()),
                ("reserve_code", programs.reserve.script(&[]).code_hash().as_slice().to_vec()),
                ("position_code", programs.position.script(&[]).code_hash().as_slice().to_vec()),
                ("receipt_code", programs.swap.script(&[]).code_hash().as_slice().to_vec()),
                ("fee_ceiling", self.ceiling.to_le_bytes().to_vec()),
                ("revision", revision.to_le_bytes().to_vec()),
                ("balance_a", balances[0].to_le_bytes().to_vec()),
                ("balance_b", balances[1].to_le_bytes().to_vec()),
            ],
        )?;
        Ok([
            cell(lock.clone(), Some(self.identity.clone()), data),
            reserve_cell(&programs.reserve, &self.assets[0], &self.identity, &lock, balances[0])?,
            reserve_cell(&programs.reserve, &self.assets[1], &self.identity, &lock, balances[1])?,
        ])
    }

    pub(super) fn connect(self, node: &mut Backend, programs: &Programs, pool: &Pool) -> Result<Vault> {
        let index = u32::from(pool.state.index()).checked_add(STATE_INDEX).context("vault output index overflow")?;
        let points = [index, index + 1, index + 2].map(|i| packed::OutPoint::new(pool.state.tx_hash(), i));
        let vault = Vault { key: self, points, revision: 0, balances: [0; 2] };
        vault.confirm(node, programs)?;
        Ok(vault)
    }
}

impl Vault {
    pub(super) fn confirm(&self, node: &mut Backend, programs: &Programs) -> Result<()> {
        for (point, expected) in self.points.iter().zip(self.key.outputs(programs, self.revision, self.balances)?) {
            ensure!(node.refresh(point)? == expected, "live protocol vault Cell differs from the signed balances");
        }
        Ok(())
    }

    pub(super) fn inputs(&self) -> &[packed::OutPoint; 3] {
        &self.points
    }

    pub(super) fn successor(&self, programs: &Programs, balances: [u128; 2]) -> Result<[Cell; 3]> {
        self.key.outputs(programs, self.revision.checked_add(1).context("treasury revision overflow")?, balances)
    }

    pub(super) fn advance(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        points: &[packed::OutPoint],
        balances: [u128; 2],
    ) -> Result<()> {
        self.points.clone_from_slice(points);
        self.revision += 1;
        self.balances = balances;
        self.confirm(node, programs)
    }

    pub(super) fn collect(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        dependency: packed::CellDep,
        Payee { beneficiary, governor, claims }: Payee<'_, '_>,
        collection: Collection,
        budget: CommitBudget,
    ) -> Result<Value> {
        let vault = program(programs)?;
        let opening = self.balances;
        let paid = collection.amount(opening)?;
        let closing = [
            opening[0].checked_sub(u128::from(paid[0])).context("vault asset A collection exceeds backing")?,
            opening[1].checked_sub(u128::from(paid[1])).context("vault asset B collection exceeds backing")?,
        ];
        let owner = node.owner(beneficiary.key);
        let mut outputs = Vec::from(self.successor(programs, closing)?);
        let mut inputs = Vec::from(self.points.clone());
        inputs.push(beneficiary.funding()?);
        let mut witnesses = vec![witness(vault, 0, 0, 0, 0, paid)?];
        let deposit = if let Some(claims) = claims.as_deref() {
            Some(claims.append_deposit(node, beneficiary.key, paid, (&mut inputs, &mut outputs, &mut witnesses))?)
        } else {
            for (asset, amount) in self.key.assets.iter().zip(paid) {
                outputs.push(if amount == 0 {
                    cell(owner.clone(), None, vec![])
                } else {
                    token_cell(&programs.asset, node, asset, beneficiary.key, u128::from(amount))?
                });
            }
            None
        };
        let change = outputs.len();
        outputs.push(cell(owner, None, vec![]));
        let build = |node: &Backend, inputs: &[packed::OutPoint], amounts| -> Result<_> {
            let mut args = witnesses.clone();
            args[0] = witness(vault, 0, 0, 0, 0, amounts)?;
            let tx = node.build(inputs, outputs.clone(), change, args)?;
            Ok(tx.as_advanced_builder().cell_dep(dependency.clone()).build())
        };
        let tx = build(node, &inputs, paid)?;
        // Exercise the same beneficiary and withdrawal bounds as in-pool custody.
        if collection == Collection::Partial {
            // Both participating Types check the beneficiary. CKB group order
            // follows their complete Script hashes across deployments.
            let owner_verifiers =
                [vault].into_iter().chain(programs.claims.as_ref().filter(|_| deposit.is_some())).collect::<Vec<_>>();
            let mut diverted = tx.outputs().into_iter().collect::<Vec<_>>();
            let payout = deposit.as_ref().map_or(3, fee_claims::Deposit::first_ticket);
            diverted[payout] = diverted[payout].clone().as_builder().lock(node.owner(governor.key)).build();
            node.reject_one_of(
                &tx.as_advanced_builder().set_outputs(diverted).build(),
                &owner_verifiers,
                "range-treasury-rejects-diverted-payment",
                47,
            )?;
            inputs[3] = governor.funding()?;
            node.reject_one_of(&build(node, &inputs, paid)?, &owner_verifiers, "range-treasury-rejects-governor-collection", 47)?;
        } else if collection == Collection::Final {
            let over = build(node, &inputs, [paid[0] + 1, paid[1]])?;
            node.reject(&over, vault, "range-treasury-rejects-excess-collection", 5)?;
        }
        let payout = if deposit.is_some() { fee_recipe::CollectionPayout::Claims(paid) } else { fee_recipe::CollectionPayout::Wallet };
        let candidate = fee_recipe::collect(node, programs, true, payout, dependency, tx)?;
        let points = fee_recipe::commit(node, programs, candidate, collection.label(), &budget)?;
        for (point, expected) in points.iter().zip(&outputs[..change]) {
            ensure!(&node.refresh(point)? == expected, "protocol vault payment differs from the signed output");
        }
        if let Some((claims, deposit)) = claims.zip(deposit) {
            claims.confirm_deposit(node, deposit, &points)?;
        }
        self.advance(node, programs, &points[..3], closing)?;
        Ok(json!({"opening":opening, "paid":paid, "closing":closing}))
    }
}

pub(super) fn witness(
    vault: &Program,
    input: u64,
    output: u64,
    pool_input: u64,
    pool_output: u64,
    [a, b]: [u64; 2],
) -> Result<packed::WitnessArgs> {
    vault.witness(&[input, output, pool_input, pool_output, a, b].map(Arg::U64))
}
