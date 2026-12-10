//! Exercise signed fee updates and operation-scoped rates against a live pool.

use super::{
    fee_claims::{FeeClaims, Payee},
    *,
};
use crate::{
    concentrated_pool::PoolFeePolicy,
    concentrated_settlement::{
        collection_receipt_fields, governed_receipt_fields, governed_swap_proof, prepare_protocol_collection, prepare_treasury_swap,
        receipt_script, swap_witnesses, treasury_receipt_fields, treasury_swap_proof, SwapWitness, STEPS,
    },
};

const CEILING: u64 = 900;
const BUDGET: CommitBudget = CommitBudget { cycles: 6_000_000, transaction_bytes: 8192, witness_bytes: 4096 };

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Collection {
    Partial,
    AssetA,
    Final,
}

impl Collection {
    pub(super) fn amount(self, balances: [u128; 2]) -> Result<[u64; 2]> {
        Ok(match self {
            Self::Partial => [1, 1],
            Self::AssetA => [1, 0],
            Self::Final => [u64::try_from(balances[0])?, u64::try_from(balances[1])?],
        })
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Partial => "range-treasury-partial-collection",
            Self::AssetA => "range-treasury-single-asset-collection",
            Self::Final => "range-treasury-final-collection",
        }
    }
}

#[derive(Clone, Copy)]
struct TreasuryTerms {
    share_bps: u64,
    beneficiary: [u8; 32],
}

struct Policy {
    point: packed::OutPoint,
    identity: packed::Script,
    revision: u64,
    rates: [u64; 2],
    treasury: Option<TreasuryTerms>,
}

fn policy_data(
    program: &Program,
    network: [u8; 32],
    revision: u64,
    [base, exact_output]: [u64; 2],
    treasury: Option<TreasuryTerms>,
) -> Result<Vec<u8>> {
    let mut fields = vec![
        ("network", network.to_vec()),
        ("revision", revision.to_le_bytes().to_vec()),
        ("base_bps", base.to_le_bytes().to_vec()),
        ("exact_output_bps", exact_output.to_le_bytes().to_vec()),
    ];
    let name = if let Some(terms) = treasury {
        fields.extend([("share_bps", terms.share_bps.to_le_bytes().to_vec()), ("beneficiary", terms.beneficiary.to_vec())]);
        "TreasuryPolicy"
    } else {
        "FeePolicy"
    };
    program.data(name, &fields)
}

impl Policy {
    fn open(
        node: &mut Backend,
        programs: &Programs,
        program: &Program,
        governor: &mut Wallet,
        treasury: Option<TreasuryTerms>,
    ) -> Result<Self> {
        let funding = governor.funding()?;
        let input = packed::CellInput::new_builder().previous_output(funding.clone()).build();
        let origin = ckb_hash::blake2b_256([input.as_slice(), &0u64.to_le_bytes()].concat());
        let identity = program.script(&origin);
        let owner = node.owner(governor.key);
        let rates = if treasury.is_some() { [800, 900] } else { [0, 0] };
        let outputs = vec![
            cell(owner.clone(), Some(identity.clone()), policy_data(program, node.network_domain, 0, rates, treasury)?),
            cell(owner, None, vec![]),
        ];
        let tx = node.build(&[funding], outputs, 1, vec![program.witness(&[Arg::U64(0), Arg::U64(0)])?])?;
        let points = bundle::submit_checked_with_budget(node, &programs.all(), &tx, "range-fee-open-policy", &BUDGET)?;
        Ok(Self { point: points[0].clone(), identity, revision: 0, rates, treasury })
    }

    fn update(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        program: &Program,
        [governor, trader]: [&mut Wallet; 2],
        rates: [u64; 2],
    ) -> Result<()> {
        let owner = node.owner(governor.key);
        let revision = self.revision + 1;
        let current = node.refresh(&self.point)?.0;
        let outputs = vec![
            (current, Bytes::from(policy_data(program, node.network_domain, revision, rates, self.treasury)?)),
            cell(owner, None, vec![]),
        ];
        let tx =
            node.build(&[self.point.clone(), governor.funding()?], outputs, 1, vec![program.witness(&[Arg::U64(0), Arg::U64(0)])?])?;
        let mut changed = tx.outputs().into_iter().collect::<Vec<_>>();
        changed[0] = changed[0].clone().as_builder().lock(node.owner(trader.key)).build();
        node.reject(&tx.as_advanced_builder().set_outputs(changed).build(), program, "range-fee-rejects-governor-change", 47)?;
        let points = bundle::submit_checked_with_budget(node, &programs.all(), &tx, "range-fee-update-policy", &BUDGET)?;
        self.point = points[0].clone();
        self.revision = revision;
        self.rates = rates;
        Ok(())
    }

    fn dependency(&self) -> packed::CellDep {
        packed::CellDep::new_builder().out_point(self.point.clone()).build()
    }
}

struct Trader {
    wallet: Wallet,
    assets: [packed::OutPoint; 2],
    state: packed::OutPoint,
    vault: Option<fee_vault::Vault>,
}

impl Trader {
    fn swap(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        pool: &Pool,
        policy: &Policy,
        mut request: Request,
        stale_revision: Option<u64>,
    ) -> Result<Value> {
        let live = node.refresh(&policy.point)?;
        ensure!(
            live.0.type_().to_opt().as_ref() == Some(&policy.identity)
                && live.1.as_ref()
                    == policy_data(
                        programs.fee_policy.as_ref().context("missing fee policy")?,
                        node.network_domain,
                        policy.revision,
                        policy.rates,
                        policy.treasury,
                    )?,
            "live fee schedule differs from the quoted policy"
        );
        request.fee_bps = policy.rates[usize::from(matches!(request.amount, Amount::ExactOutput { .. }))];
        let observed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(observed.state == self.state, "range fee order has a stale pool predecessor");
        let identity = script_hash(&pool.identity);
        let opening = Snapshot {
            price: observed.balances.price,
            liquidity: observed.balances.liquidity,
            principal: observed.balances.principal,
            fee_inventory: observed.balances.position_fees,
            growth: observed.balances.growth,
        };
        let share = policy.treasury.map_or(0, |terms| terms.share_bps);
        let oracle = range::quote_swap_with_share(opening, observed.index.swap_ticks(), request, share)
            .context("unquotable independent fee swap")?;
        let external = self.vault.is_some();
        let plan = prepare_treasury_swap(identity, observed.balances, observed.index, request, share, external)
            .context("unquotable governed swap")?;
        ensure!(
            (plan.input, plan.output, plan.successor.principal, plan.successor.position_fees, plan.successor.growth)
                == (oracle.gross_input, oracle.output, oracle.state.principal, oracle.state.fee_inventory, oracle.state.growth),
            "governed swap differs from the independent quote"
        );

        let owner = node.owner(self.wallet.key);
        let bought = usize::from(request.direction == Direction::AToB);
        let sold = 1 - bought;
        let funds = value(node, &self.assets[sold])?;
        let mut outputs = pool_cells(programs, pool, plan.successor)?;
        let receipt = receipt_script(identity, &self.state, programs.swap.script(&[]).code_hash());
        let order = if policy.treasury.is_some() {
            treasury_receipt_fields(identity, script_hash(&owner), request, external)
        } else {
            governed_receipt_fields(identity, script_hash(&owner), request)
        };
        outputs.push(cell(owner.clone(), Some(receipt), programs.swap.data("SwapReceipt", &order)?));
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[bought], self.wallet.key, u128::from(plan.output))?);
        let refund = funds.checked_sub(u128::from(plan.input)).context("insufficient governed funding")?;
        outputs.push(token_cell(&programs.asset, node, &pool.key.assets[sold], self.wallet.key, refund)?);
        let coords = [Arg::U64(0), Arg::U64(0)];
        let mut inputs = vec![
            self.state.clone(),
            packed::OutPoint::new(self.state.tx_hash(), 1u32),
            packed::OutPoint::new(self.state.tx_hash(), 2u32),
            self.assets[sold].clone(),
            self.wallet.funding()?,
        ];
        let mut vault_deposit = None;
        if let Some(vault) = self.vault.as_ref().filter(|_| plan.protocol_fee != 0) {
            let mut balances = vault.balances;
            balances[sold] = balances[sold].checked_add(plan.protocol_fee).context("vault fee balance overflow")?;
            inputs.extend_from_slice(vault.inputs());
            outputs.extend(vault.successor(programs, balances)?);
            vault_deposit = Some(balances);
        }
        let expected = outputs.clone();
        outputs.push(cell(owner, None, vec![]));
        let build = |revision| -> Result<_> {
            let proof = if policy.treasury.is_some() {
                treasury_swap_proof(revision, request.fee_bps, share, &plan.proof)
            } else {
                governed_swap_proof(revision, request.fee_bps, &plan.proof)
            };
            let entries = SwapWitness {
                state_input: 0,
                state_output: 0,
                pool_entry: programs.pool.witness(&coords)?,
                receipt_entry: programs.swap.witness(&coords)?,
                range_entries: None,
                proof: &proof,
            };
            let mut witnesses = swap_witnesses([entries], inputs.len(), outputs.len())
                .map_err(|error| anyhow::anyhow!("governed swap proof slots: {error:?}"))?;
            if vault_deposit.is_some() {
                witnesses[5] = fee_vault::witness(fee_vault::program(programs)?, 5, 6, 0, 0, [0; 2])?;
            }
            node.build(&inputs, outputs.clone(), expected.len(), witnesses)
        };
        let raw = build(policy.revision)?;
        let tx = raw.as_advanced_builder().cell_dep(policy.dependency()).build();
        if let Some(old) = stale_revision {
            let stale = build(old)?.as_advanced_builder().cell_dep(policy.dependency()).build();
            node.reject(&stale, &programs.swap, "range-fee-rejects-stale-revision", 5)?;
            node.reject(&raw, &programs.swap, "range-fee-rejects-missing-policy", 5)?;
        }
        let (signed, admission) = submit_with_budget(node, programs, &tx, BUDGET)?;
        let label = match request.amount {
            Amount::ExactOutput { .. } => "range-fee-exact-output-override",
            Amount::ExactInput { .. } if policy.revision == 0 => "range-fee-initial-base",
            Amount::ExactInput { .. } => "range-fee-updated-base",
        };
        let points = node.complete_submitted(&signed, label, admission)?;
        for (point, output) in points.iter().zip(expected) {
            ensure!(node.refresh(point)? == output, "governed swap final Cell differs from the signed quote");
        }
        self.state = points[0].clone();
        self.assets[sold] = points[5].clone();
        let replay = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(
            replay.state == self.state && replay.balances == plan.successor,
            "governed tick history differs from the signed quote"
        );
        let accrued = plan.successor.position_fees[sold] - observed.balances.position_fees[sold];
        let protocol_accrued = if let Some(vault) = self.vault.as_mut() {
            ensure!(replay.balances.protocol_fees == [0; 2], "independent custody leaves no protocol liability in the pool");
            let before = vault.balances[sold];
            if let Some(balances) = vault_deposit {
                vault.advance(node, programs, &points[6..9], balances)?;
            } else {
                vault.confirm(node, programs)?;
            }
            vault.balances[sold] - before
        } else {
            plan.successor.protocol_fees[sold] - observed.balances.protocol_fees[sold]
        };
        let expected_cut = oracle.steps.iter().map(|step| u128::from(step.fee) * u128::from(share) / 10_000).sum::<u128>();
        ensure!(
            protocol_accrued == plan.protocol_fee && protocol_accrued == expected_cut,
            "protocol accrual differs from the independent step sums"
        );
        let mut trade = json!({"revision":policy.revision,"bps":request.fee_bps,"gross":plan.input,"payout":plan.output,
            "lp_fee":accrued,"crossings":plan.crossings,"tick_root":prefixed(&replay.balances.root)});
        if policy.treasury.is_some() {
            trade["protocol_fee"] = json!(protocol_accrued);
        }
        Ok(trade)
    }
}

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let policy_program = programs.fee_policy.as_ref().context("missing governed fee deployment")?;
    let [trader, issuer, governor, beneficiary, ..] = node.key_labels[..] else { anyhow::bail!("missing fixture signers") };
    let treasury = (policy_program.entry == "verify_treasury")
        .then(|| TreasuryTerms { share_bps: 7500, beneficiary: script_hash(&node.owner(beneficiary)) });
    let beneficiary_funding = match (treasury.is_some(), programs.claims.is_some()) {
        (true, true) => 10,
        (true, false) => 4,
        (false, _) => 0,
    };
    let [mut trader, mut issuer, mut governor, mut beneficiary] =
        deploy_and_fund(node, &programs.all(), [(trader, 14), (issuer, 3), (governor, 5), (beneficiary, beneficiary_funding)])?;
    let mut policy = Policy::open(node, programs, policy_program, &mut governor, treasury)?;
    let a = issue_asset(&programs.asset, node, trader.key, trader.key, trader.funding()?, "range-fee-issue-a")?;
    let b = issue_asset(&programs.asset, node, issuer.key, trader.key, issuer.funding()?, "range-fee-issue-b")?;
    let mut assets = [a, b];
    assets.sort_by_key(|(asset, _)| script_hash(asset));
    let [(a, a_point), (b, b_point)] = assets;
    let key = PoolKey {
        assets: [a, b],
        network: node.network_domain,
        deployment: programs.settlement().committed,
        fee: CEILING,
        fee_policy: Some(if programs.fee_vault.is_some() {
            PoolFeePolicy::ExternalTreasury(script_hash(&policy.identity))
        } else if treasury.is_some() {
            PoolFeePolicy::Treasury(script_hash(&policy.identity))
        } else {
            PoolFeePolicy::Governed(script_hash(&policy.identity))
        }),
        spacing: 60,
    };
    let pool = genesis_from_assets_with_policy(
        node,
        programs,
        &mut trader,
        0,
        (key, Some(policy.dependency())),
        [a_point, b_point],
        "range-fee-genesis",
    )?;
    let initial = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), 1),
        packed::OutPoint::new(pool.state.tx_hash(), 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
    ];
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool state layout")?;
    let position = open_position(node, programs, &pool, &mut trader, &initial, &layout, "range-fee-open-position")?;
    let funding = trader.funding()?;
    let adjacent =
        [&position.cells[0], &position.cells[1], &position.cells[2], &position.funding_cells[0], &position.funding_cells[1], &funding]
            .map(Clone::clone);
    let points = swap_transcript::fund_adjacent_range(
        node,
        programs,
        &pool,
        &trader,
        adjacent,
        position.position.boundaries[1],
        "range-fee-adjacent-position",
    )?;
    let vault = programs
        .fee_vault
        .as_ref()
        .map(|_| fee_vault::origin(node, programs, &pool.key, &pool.identity, &policy.dependency())?.connect(node, programs, &pool))
        .transpose()?;
    let mut trader = Trader { wallet: trader, assets: [points[4].clone(), points[5].clone()], state: points[0].clone(), vault };
    let request = |direction, amount, tick| Request {
        direction,
        amount,
        price_limit: range::price_at_tick(tick).expect("fixture tick"),
        fee_bps: 0,
        step_limit: STEPS,
    };
    let buy = Amount::ExactInput { gross: 100, minimum_output: 1 };
    let first = trader.swap(node, programs, &pool, &policy, request(Direction::BToA, buy, 4186), None)?;
    policy.update(node, programs, policy_program, [&mut governor, &mut trader.wallet], [300, 900])?;
    let sell = Amount::ExactOutput { output: 24, maximum_input: 75 };
    let second = trader.swap(node, programs, &pool, &policy, request(Direction::AToB, sell, 4070), Some(0))?;
    let third = trader.swap(node, programs, &pool, &policy, request(Direction::BToA, buy, 4176), None)?;
    ensure!(second["lp_fee"].as_u64().unwrap_or(0) > 0 && third["lp_fee"].as_u64().unwrap_or(0) > 0);
    if treasury.is_none() {
        ensure!(first["lp_fee"] == 0);
        return Ok(json!({"governed_fees":[first,second,third]}));
    }
    ensure!(first["protocol_fee"].as_u64().unwrap_or(0) > 0 && second["protocol_fee"].as_u64().unwrap_or(0) > 0);
    let lp_quote = quote_position_fees(node, programs, &pool, &position.script)?;
    ensure!(lp_quote.predecessors[0].out_point == trader.state, "LP fee quote must use the current pool Cells");
    let mut claims = FeeClaims::open(node, programs, (&pool.key.assets, &mut trader.assets), &mut beneficiary, BUDGET)?;
    let mut collections = vec![Collection::Partial];
    if claims.is_some() {
        collections.push(Collection::AssetA);
    }
    collections.push(Collection::Final);
    let mut payments = Vec::new();
    if let Some(vault) = &mut trader.vault {
        ensure!(lp_quote.balances.protocol_fees == [0; 2] && vault.balances.iter().all(|amount| *amount > 0));
        let before = observe_ticks(node, programs, &pool, current_tip(node)?, TickRead::Cold)?;
        for collection in collections {
            let payee = Payee { beneficiary: &mut beneficiary, governor: &mut governor, claims: claims.as_mut() };
            let mut payment = vault.collect(node, programs, policy.dependency(), payee, collection, BUDGET)?;
            let after = observe_ticks(node, programs, &pool, current_tip(node)?, TickRead::Cold)?;
            ensure!(before.state == after.state && before.balances == after.balances, "vault collection changed the live pool");
            payment["tick_root"] = json!(prefixed(&after.balances.root));
            payments.push(payment);
        }
    } else {
        ensure!(lp_quote.balances.protocol_fees.iter().all(|amount| *amount > 0));
        for collection in collections {
            let payee = Payee { beneficiary: &mut beneficiary, governor: &mut governor, claims: claims.as_mut() };
            payments.push(collect(node, programs, &pool, &policy, &mut trader.state, payee, collection)?);
        }
    }
    let mut report = json!({"governed_fees":[first,second,third],"protocol_collections":payments});
    if let Some(claims) = claims {
        report["claim_redemptions"] = json!(claims.redeem(node, programs, &mut beneficiary, BUDGET)?);
    }
    Ok(report)
}

fn collect(
    node: &mut Backend,
    programs: &Programs,
    pool: &Pool,
    policy: &Policy,
    state: &mut packed::OutPoint,
    Payee { beneficiary, governor, claims }: Payee<'_, '_>,
    collection: Collection,
) -> Result<Value> {
    let observed = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(observed.state == *state, "protocol collection has a stale pool predecessor");
    let backing = observed.balances.protocol_fees;
    let amounts = collection.amount(backing)?;
    let successor = prepare_protocol_collection(observed.balances, amounts).context("invalid protocol collection")?;
    let identity = script_hash(&pool.identity);
    let owner = node.owner(beneficiary.key);
    let mut outputs = pool_cells(programs, pool, successor)?;
    let receipt = receipt_script(identity, state, programs.swap.script(&[]).code_hash());
    let owner_hash = script_hash(&owner);
    let claim_payment = claims.is_some();
    let data = |amounts| programs.swap.data("SwapReceipt", &collection_receipt_fields(identity, owner_hash, amounts, claim_payment));
    outputs.push(cell(owner.clone(), Some(receipt), data(amounts)?));
    let coords = [Arg::U64(0), Arg::U64(0)];
    let mut witnesses = vec![
        programs.pool.witness(&coords)?,
        packed::WitnessArgs::default(),
        packed::WitnessArgs::default(),
        programs.swap.witness(&coords)?,
    ];
    let mut inputs = vec![
        state.clone(),
        packed::OutPoint::new(state.tx_hash(), 1u32),
        packed::OutPoint::new(state.tx_hash(), 2u32),
        beneficiary.funding()?,
    ];
    let deposit = if let Some(claims) = claims.as_deref() {
        Some(claims.append_deposit(node, beneficiary.key, amounts, (&mut inputs, &mut outputs, &mut witnesses))?)
    } else {
        for (asset, amount) in pool.key.assets.iter().zip(amounts) {
            outputs.push(if amount == 0 {
                cell(owner.clone(), None, vec![])
            } else {
                token_cell(&programs.asset, node, asset, beneficiary.key, u128::from(amount))?
            });
        }
        None
    };
    let expected = outputs.clone();
    outputs.push(cell(owner, None, vec![]));
    let tx = node
        .build(&inputs, outputs.clone(), expected.len(), witnesses.clone())?
        .as_advanced_builder()
        .cell_dep(policy.dependency())
        .build();
    if collection == Collection::Partial {
        let owner_verifier = programs.claims.as_ref().filter(|_| deposit.is_some()).unwrap_or(&programs.swap);
        let mut diverted = tx.outputs().into_iter().collect::<Vec<_>>();
        let payout = deposit.as_ref().map_or(4, fee_claims::Deposit::first_ticket);
        diverted[payout] = diverted[payout].clone().as_builder().lock(node.owner(governor.key)).build();
        node.reject(
            &tx.as_advanced_builder().set_outputs(diverted).build(),
            owner_verifier,
            "range-treasury-rejects-diverted-payment",
            47,
        )?;
        inputs[3] = governor.funding()?;
        let unauthorized =
            node.build(&inputs, outputs, expected.len(), witnesses)?.as_advanced_builder().cell_dep(policy.dependency()).build();
        node.reject(&unauthorized, owner_verifier, "range-treasury-rejects-governor-collection", 47)?;
    } else if collection == Collection::Final {
        let mut repeated = tx.outputs_data().into_iter().collect::<Vec<_>>();
        repeated[3] = Bytes::from(data([amounts[0] + 1, amounts[1]])?).pack();
        node.reject(
            &tx.as_advanced_builder().set_outputs_data(repeated).build(),
            &programs.swap,
            "range-treasury-rejects-excess-collection",
            5,
        )?;
    }
    let (signed, admission) = submit_with_budget(node, programs, &tx, BUDGET)?;
    let points = node.complete_submitted(&signed, collection.label(), admission)?;
    for (point, output) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == output, "protocol collection differs from signed output");
    }
    if let Some((claims, deposit)) = claims.zip(deposit) {
        claims.confirm_deposit(node, deposit, &points)?;
    }
    *state = points[0].clone();
    let replay = observe_ticks(node, programs, pool, current_tip(node)?, TickRead::Cold)?;
    ensure!(replay.state == *state && replay.balances == successor, "protocol collection changed another pool balance");
    Ok(json!({"opening":backing,"paid":amounts,"closing":successor.protocol_fees,"tick_root":prefixed(&successor.root)}))
}
