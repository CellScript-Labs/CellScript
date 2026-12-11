//! Exercise signed fee updates and operation-scoped rates against a live pool.

use super::{
    fee_claims::{FeeClaims, Payee},
    *,
};
use crate::{
    concentrated_fee_quotes::{FeePolicyDeployment, FeePolicyQuote},
    concentrated_pool::PoolFeePolicy,
    concentrated_settlement::{
        collection_receipt_fields, extension_receipt_fields, extension_swap_proof, governed_receipt_fields, governed_swap_proof,
        prepare_protocol_collection, prepare_treasury_swap, receipt_script, swap_witnesses, treasury_receipt_fields,
        treasury_swap_proof, SwapWitness, STEPS,
    },
    live_settlement_cells::sibling as reserve_sibling,
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::{
        discover,
        governed::{ExtensionOffer, GovernedPricing},
        Costs, RoutePlan, Search, Trade,
    },
};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;

use crate::swap_fees::ExtensionAdjustment;

#[path = "concentrated_extension_campaign.rs"]
pub(crate) mod extension_campaign;
#[path = "concentrated_extension_pair.rs"]
mod extension_pair;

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
        let points = fee_recipe::policy(node, program, false, tx)?.submit(node, &programs.all(), "range-fee-open-policy", &BUDGET)?;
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
        let points = fee_recipe::policy(node, program, true, tx)?.submit(node, &programs.all(), "range-fee-update-policy", &BUDGET)?;
        self.point = points[0].clone();
        self.revision = revision;
        self.rates = rates;
        Ok(())
    }

    fn dependency(&self) -> packed::CellDep {
        packed::CellDep::new_builder().out_point(self.point.clone()).build()
    }
}

fn quote_fee_policy(node: &mut Backend, programs: &Programs, pool: &Pool) -> Result<FeePolicyQuote> {
    let program = programs.fee_policy.as_ref().context("missing fee policy")?;
    let out_point = node.code_points.get(&program.name).context("fee policy code Cell was not deployed")?.clone();
    ensure!(
        node.deps.iter().any(|dep| dep.out_point() == out_point && dep.dep_type().as_slice() == [0]),
        "fee policy code Cell is outside the admitted dependencies"
    );
    let (output, data) = node.refresh(&out_point)?;
    let code = ProtocolBundleLiveCellObservation { out_point, output, data };
    FeePolicyDeployment { code: &code, metadata: &program.metadata, signing_code: node.secp_code.as_slice().try_into()? }.discover(
        &pool.key,
        &node.rpc,
        &index_store(&node.run_dir)?,
        64,
        4096,
    )
}

fn policy_tip(quote: &FeePolicyQuote) -> BlockRef {
    BlockRef { hash: quote.origin.tip, height: quote.origin.height }
}

fn quote_route(
    node: &Backend,
    policy: &FeePolicyQuote,
    pool: &Pool,
    observed: &TickSnapshot,
    request: Request,
    extension: Option<(&crate::concentrated_extension_quotes::ExtensionQuote, ExtensionOffer)>,
) -> Result<GovernedPricing> {
    let book = policy.route_book(&pool.key, &pool.identity, observed, [request.price_limit; 2], request.step_limit)?;
    let book = match extension {
        Some((quote, offer)) => {
            book.with_extension(&quote.vault, offer).map_err(|error| anyhow::anyhow!("governed extension: {error:?}"))?
        }
        None => book,
    };
    let costs = Costs {
        fee_shannons: crate::backend::FEE,
        occupied_shannons: 1_000_000_000_000,
        witness_bytes: BUDGET.witness_bytes as u64,
        cycles: BUDGET.cycles,
    };
    let market = book.indexed_pool(costs);
    let side = usize::from(request.direction == Direction::BToA);
    let trade = match request.amount {
        Amount::ExactInput { gross, minimum_output } => Trade::ExactInput { gross, minimum_output },
        Amount::ExactOutput { output, maximum_input } => Trade::ExactOutput { output, maximum_input },
    };
    let search = Search {
        currency_in: market.currencies[side],
        currency_out: market.currencies[1 - side],
        trade,
        maximum_hops: 1,
        maximum_examined: 1,
        costs,
        fee_units_per_shannon: (0, 1),
    };
    let mut route = node
        .measure_quote("concentrated-governed-route", || {
            discover(policy.origin, &[market], search).map_err(|error| anyhow::anyhow!("governed route: {error:?}"))
        })?
        .best
        .context("no governed route satisfies the order")?;
    RoutePlan::from(&route)
        .validate([search.currency_in, search.currency_out], trade)
        .map_err(|error| anyhow::anyhow!("governed route plan: {error:?}"))?;
    let leg = route.legs.pop().context("missing governed route leg")?;
    let pricing = leg.governed.context("missing governor policy binding")?;
    let [policy_cell, code] = policy.observations();
    ensure!(
        leg.pool == script_hash(&pool.identity)
            && leg.predecessor == observed.state
            && leg.tick_root == Some(observed.balances.root)
            && pricing.policy.state == policy_cell.out_point
            && pricing.policy.executable == code.out_point
            && pricing.policy.revision == policy.revision
            && pricing.policy.share_bps == policy.treasury.map_or(0, |terms| terms.share_bps)
            && pricing.request == policy.price(request),
        "governed route selected different pool, policy or order coordinates"
    );
    Ok(pricing)
}

struct Trader {
    wallet: Wallet,
    assets: [packed::OutPoint; 2],
    state: packed::OutPoint,
    vault: Option<fee_vault::Vault>,
    extension: Option<extension::Vault>,
    claims: Option<[extension_claims::Funding; 2]>,
}

#[derive(Clone, Copy)]
struct SwapTerms {
    stale_revision: Option<u64>,
    adjustment: ExtensionAdjustment,
    maximum_wallet_debit: u128,
    label: Option<&'static str>,
}

impl Default for SwapTerms {
    fn default() -> Self {
        Self { stale_revision: None, adjustment: ExtensionAdjustment::None, maximum_wallet_debit: 100, label: None }
    }
}

impl Trader {
    fn swap(&mut self, node: &mut Backend, programs: &Programs, pool: &Pool, request: Request, terms: SwapTerms) -> Result<Value> {
        let policy = quote_fee_policy(node, programs, pool)?;
        let observed = observe_ticks(node, programs, pool, policy_tip(&policy), TickRead::Cold)?;
        ensure!(observed.state == self.state, "range fee order has a stale pool predecessor");
        let owner = node.owner(self.wallet.key);
        let bought = usize::from(request.direction == Direction::AToB);
        let sold = 1 - bought;
        let claim = self.claims.as_ref().map(|claims| &claims[sold]);
        let funding = claim.map_or(&self.assets[sold], |claim| &claim.ticket);
        let funds = value(node, funding)?;
        let live_extension =
            self.extension.as_ref().map(|vault| vault.observe_quote(node, programs, pool, policy.origin)).transpose()?;
        let offer = ExtensionOffer {
            payer: script_hash(&owner),
            available: funds,
            maximum_debit: terms.maximum_wallet_debit,
            adjustment: terms.adjustment,
        };
        let routed = quote_route(node, &policy, pool, &observed, request, live_extension.as_ref().map(|quote| (quote, offer)))?;
        let request = routed.request;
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
            routed.amounts == [plan.input, plan.output]
                && routed.successor == plan.successor
                && routed.protocol_fee == plan.protocol_fee,
            "governed route differs from the executable settlement proof"
        );
        ensure!(
            (plan.input, plan.output, plan.successor.principal, plan.successor.position_fees, plan.successor.growth)
                == (oracle.gross_input, oracle.output, oracle.state.principal, oracle.state.fee_inventory, oracle.state.growth),
            "governed swap differs from the independent quote"
        );

        let claim_funding = claim.is_some();
        let (state_input, state_output, vault_input, vault_output) = if claim_funding { (3, 4, 6, 9) } else { (0, 0, 5, 6) };
        let extension_trade = routed.extension.as_ref();
        let rebate = extension_trade.map_or(0, |trade| trade.settlement.rebate);
        let debit = extension_trade.map_or(u128::from(plan.input), |trade| trade.settlement.upfront_debit);
        let refund = funds.checked_sub(debit).context("insufficient governed funding")?;
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let payout = token_cell(&programs.asset, node, &pool.key.assets[bought], self.wallet.key, u128::from(plan.output))?;
        if let Some(claim) = claim {
            inputs.extend(claim.inputs());
            let [state, reserve, remaining] = claim.successor(node, programs, self.wallet.key, debit)?;
            outputs.extend([state, reserve, payout.clone(), remaining]);
        }
        inputs.extend([self.state.clone(), reserve_sibling(&self.state, 1)?, reserve_sibling(&self.state, 2)?]);
        if !claim_funding {
            inputs.push(funding.clone());
            inputs.push(self.wallet.funding()?);
        }
        outputs.extend(pool_cells(programs, pool, plan.successor)?);
        let receipt = receipt_script(identity, &self.state, programs.swap.script(&[]).code_hash());
        let order = if self.extension.is_some() {
            extension_receipt_fields(identity, script_hash(&owner), request, claim_funding)
        } else if policy.treasury.is_some() {
            treasury_receipt_fields(identity, script_hash(&owner), request, external)
        } else {
            governed_receipt_fields(identity, script_hash(&owner), request)
        };
        outputs.push(cell(owner.clone(), Some(receipt), programs.swap.data("SwapReceipt", &order)?));
        if !claim_funding {
            outputs.push(payout);
            let wallet_change = extension_trade.map_or(refund, |trade| trade.refund);
            outputs.push(token_cell(&programs.asset, node, &pool.key.assets[sold], self.wallet.key, wallet_change)?);
        } else {
            outputs.push(if rebate == 0 {
                cell(owner.clone(), None, vec![])
            } else {
                token_cell(&programs.asset, node, &pool.key.assets[sold], self.wallet.key, rebate)?
            });
        }
        let coords = [Arg::U64(state_input as u64), Arg::U64(state_output as u64)];
        let mut vault_deposit = None;
        if let Some(vault) = self.vault.as_ref().filter(|_| plan.protocol_fee != 0) {
            let mut balances = vault.balances;
            balances[sold] = balances[sold].checked_add(plan.protocol_fee).context("vault fee balance overflow")?;
            inputs.extend_from_slice(vault.inputs());
            outputs.extend(vault.successor(programs, balances)?);
            vault_deposit = Some(balances);
        }
        if let Some((vault, trade)) = self.extension.as_ref().zip(extension_trade) {
            inputs.extend_from_slice(&vault.points);
            outputs.extend(vault.successor(node, programs, trade.balances)?);
        }
        if claim_funding {
            inputs.push(self.wallet.funding()?);
        }
        let expected = outputs.clone();
        outputs.push(cell(owner, None, vec![]));
        let build = |node: &Backend, revision, adjustment: Option<[u8; 32]>| -> Result<_> {
            let proof = if let Some(adjustment) = adjustment {
                extension_swap_proof(revision, request.fee_bps, share, adjustment, plan.input, &plan.proof)
            } else if policy.treasury.is_some() {
                treasury_swap_proof(revision, request.fee_bps, share, &plan.proof)
            } else {
                governed_swap_proof(revision, request.fee_bps, &plan.proof)
            };
            let entries = SwapWitness {
                state_input,
                state_output,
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
            if extension_trade.is_some() {
                witnesses[vault_input] = extension::witness(programs, vault_input as u64, vault_output as u64)?;
            }
            if claim_funding {
                let claims = extension_claims::terms(programs)?.witness(&[(0, 0, 0), (2, 0, 0)])?;
                witnesses[0] = claims[0].clone();
                witnesses[2] = claims[2].clone();
            }
            node.build(&inputs, outputs.clone(), expected.len(), witnesses)
        };
        let command = extension_trade.map(|trade| trade.settlement.witness);
        let revision = routed.policy.revision;
        let dependency = policy.dependency().as_builder().out_point(routed.policy.state.clone()).build();
        let raw = build(node, revision, command)?;
        let tx = raw.as_advanced_builder().cell_dep(dependency.clone()).build();
        let contains_code = |point: &packed::OutPoint| {
            tx.cell_deps().into_iter().any(|dep| dep.out_point() == *point && dep.dep_type().as_slice() == [0])
        };
        ensure!(
            contains_code(&routed.policy.executable),
            "governed route executable is missing from the signed transaction dependencies"
        );
        if let Some(price) = extension_trade {
            ensure!(
                inputs[vault_input..vault_input + 3] == price.vault.cells
                    && contains_code(&price.vault.executable)
                    && price.vault.child.as_ref().is_none_or(contains_code),
                "extension route inputs or executables differ from the signed transaction"
            );
        }
        if let Some(old) = terms.stale_revision {
            let stale = build(node, old, command)?.as_advanced_builder().cell_dep(policy.dependency()).build();
            node.reject(&stale, &programs.swap, "range-fee-rejects-stale-revision", 5)?;
            node.reject(&raw, &programs.swap, "range-fee-rejects-missing-policy", 5)?;
        }
        if let Some((vault, trade)) = self.extension.as_ref().zip(extension_trade) {
            let verifier = extension::vault_program(programs)?;
            let variant = |node: &Backend, command| -> Result<_> {
                Ok(build(node, policy.revision, Some(command))?.as_advanced_builder().cell_dep(policy.dependency()).build())
            };
            let command = trade.settlement.witness;
            if policy.revision == 0 {
                let mut low_cap = command;
                let limit = u64::try_from(trade.settlement.upfront_debit)?.checked_sub(1).context("no positive debit")?;
                low_cap[24..32].copy_from_slice(&limit.to_le_bytes());
                node.reject(&variant(node, low_cap)?, verifier, "range-extension-rejects-low-debit-cap", 5)?;

                let ExtensionAdjustment::Charge(accepted) = terms.adjustment else {
                    anyhow::bail!("missing initial extension charge")
                };
                let excess = extension::MAXIMUM_CHARGE + 1;
                let difference = u128::from(excess).checked_sub(accepted).context("missing excess charge")?;
                let mut command = command;
                command[16..24].copy_from_slice(&excess.to_le_bytes());
                let candidate = variant(node, command)?;
                let mut data = candidate.outputs_data().into_iter().collect::<Vec<_>>();
                let mut balances = trade.balances;
                balances[sold] += difference;
                for (slot, cell) in data[vault_output..vault_output + 3].iter_mut().zip(vault.successor(node, programs, balances)?) {
                    *slot = cell.1.pack();
                }
                if let Some(claim) = claim {
                    let [state, reserve, ticket] = claim.successor(node, programs, self.wallet.key, debit + difference)?;
                    for (index, cell) in [(0, state), (1, reserve), (3, ticket)] {
                        data[index] = cell.1.pack();
                    }
                } else {
                    let reduced = refund.checked_sub(difference).context("excess charge exceeds fixture wallet")?;
                    data[5] = Bytes::from(reduced.to_le_bytes().to_vec()).pack();
                }
                node.reject(
                    &candidate.as_advanced_builder().set_outputs_data(data).build(),
                    verifier,
                    "range-extension-rejects-excess-charge",
                    5,
                )?;
            } else if terms.stale_revision.is_some() {
                let mut unfunded = command;
                let amount = u64::try_from(vault.balances[sold])? + 1;
                unfunded[16..24].copy_from_slice(&amount.to_le_bytes());
                node.reject(&variant(node, unfunded)?, verifier, "range-extension-rejects-unfunded-rebate", 5)?;
                if claim_funding {
                    let mut diverted = tx.outputs().into_iter().collect::<Vec<_>>();
                    diverted[8] = diverted[8].clone().as_builder().lock(node.owner(node.key_labels[2])).build();
                    node.reject(
                        &tx.as_advanced_builder().set_outputs(diverted).build(),
                        verifier,
                        "range-extension-rejects-diverted-claim-rebate",
                        47,
                    )?;
                }
            } else if terms.adjustment == ExtensionAdjustment::None {
                let mut noncanonical = command;
                noncanonical[16..24].copy_from_slice(&1u64.to_le_bytes());
                node.reject(&variant(node, noncanonical)?, verifier, "range-extension-rejects-noncanonical-zero", 5)?;
            }
        }
        let freshness = policy.freshness(&node.rpc)?;
        ensure!(freshness == QuoteFreshness::Current, "pool fee policy changed before signing: {freshness:?}");
        if let Some(quote) = &live_extension {
            let freshness = quote.freshness(&node.rpc)?;
            ensure!(freshness == QuoteFreshness::Current, "extension vault changed before signing: {freshness:?}");
        }
        let label = terms.label.unwrap_or(match request.amount {
            Amount::ExactOutput { .. } => "range-fee-exact-output-override",
            Amount::ExactInput { .. } if policy.revision == 0 => "range-fee-initial-base",
            Amount::ExactInput { .. } => "range-fee-updated-base",
        });
        let custody = if claim_funding {
            fee_recipe::Custody::ClaimExtension
        } else if extension_trade.is_some() {
            fee_recipe::Custody::Extension
        } else if vault_deposit.is_some() {
            fee_recipe::Custody::IndependentDeposit
        } else {
            fee_recipe::Custody::PoolOnly
        };
        let candidate = fee_recipe::swap(node, programs, custody, dependency, tx)?;
        let points = fee_recipe::commit(node, programs, candidate, label, &BUDGET)?;
        let [policy_cell, executable] = policy.observations();
        node.records.last_mut().context("missing live fee quote case")?["live_fee_quote"] = json!({
            "reference":{"genesis":prefixed(&policy.origin.genesis),"block_hash":prefixed(&policy.origin.tip),
                "block_number":policy.origin.height,"confirmed":policy.origin.confirmed},
            "pool":prefixed(observed.state.as_slice()),"tick_root":prefixed(&observed.balances.root),
            "policy":prefixed(policy_cell.out_point.as_slice()),"policy_executable":prefixed(executable.out_point.as_slice()),
            "revision":policy.revision,"rate_bps":request.fee_bps,"share_bps":share,
            "beneficiary":policy.treasury.map(|treasury| prefixed(&treasury.beneficiary)),
            "route_amounts":routed.amounts,
            "route_protocol_fee":routed.protocol_fee,
            "route_extension":extension_trade.map(|price| json!({
                "cells":price.vault.cells.each_ref().map(|point| prefixed(point.as_slice())),
                "executable":prefixed(price.vault.executable.as_slice()),
                "child":price.vault.child.as_ref().map(|point| prefixed(point.as_slice())),
                "revision":price.vault.revision,"payer":prefixed(&price.offer.payer),
                "opening":price.vault.balances,"closing":price.balances,
                "upfront_debit":price.settlement.upfront_debit,"rebate":price.settlement.rebate,
                "funding":price.offer.available,"refund":price.refund,
                "command":prefixed(&price.settlement.witness),
            })),
        });
        for (point, output) in points.iter().zip(expected) {
            ensure!(node.refresh(point)? == output, "governed swap final Cell differs from the signed quote");
        }
        self.state = points[state_output].clone();
        let claim_balances = if let Some(claims) = &mut self.claims {
            let claim = &mut claims[sold];
            let opening = claim.backing();
            claim.confirm(node, &points, debit)?;
            Some((opening, claim.backing()))
        } else {
            self.assets[sold] = points[5].clone();
            None
        };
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
        if let Some((vault, extension_trade)) = self.extension.as_mut().zip(extension_trade) {
            let opening = vault.balances;
            vault.advance(node, programs, &points[vault_output..vault_output + 3], extension_trade.balances)?;
            trade["extension"] =
                json!({"asset":sold,"opening":opening,"closing":vault.balances,"upfront_debit":debit,"rebate":rebate});
            if let Some((backing_opening, backing_closing)) = claim_balances {
                trade["extension"]["claim"] = json!({"opening":funds,"closing":refund,"backing_opening":backing_opening,
                    "backing_closing":backing_closing});
            } else {
                trade["extension"]["wallet_opening"] = json!(funds);
                trade["extension"]["wallet_closing"] = json!(extension_trade.refund);
            }
        }
        Ok(trade)
    }
}

pub(crate) fn run(node: &mut Backend, programs: &Programs, campaign: Option<(&Path, u64)>) -> Result<Value> {
    let policy_program = programs.fee_policy.as_ref().context("missing governed fee deployment")?;
    let [trader, issuer, governor, beneficiary, ..] = node.key_labels[..] else { anyhow::bail!("missing fixture signers") };
    let treasury = (policy_program.entry == "verify_treasury")
        .then(|| TreasuryTerms { share_bps: 7500, beneficiary: script_hash(&node.owner(beneficiary)) });
    let claim_extension = programs.swap.entry == "verify_claim_extension";
    let mixed_extension = programs.swap.entry == "verify_mixed_extension_pair";
    let pair_extension = programs.swap.entry == "verify_extension_pair";
    let beneficiary_funding = match (treasury.is_some(), programs.claims.is_some() && !claim_extension && !mixed_extension) {
        (true, true) => 10,
        (true, false) => 4,
        (false, _) => 0,
    };
    let extension_owner =
        programs.extension.as_ref().map(|_| node.key_labels.get(4).copied().context("missing extension signer")).transpose()?;
    let [mut trader, mut issuer, mut governor, mut beneficiary, extension_signer] = deploy_and_fund(
        node,
        &programs.all(),
        [
            (
                trader,
                if campaign.is_some() {
                    30
                } else if claim_extension {
                    22
                } else if extension_owner.is_some() {
                    18
                } else {
                    14
                },
            ),
            (
                issuer,
                if campaign.is_some() {
                    12
                } else if mixed_extension {
                    6
                } else {
                    3
                },
            ),
            (governor, 5),
            (beneficiary, beneficiary_funding),
            (extension_owner.unwrap_or(beneficiary), if extension_owner.is_some() { 3 } else { 0 }),
        ],
    )?;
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
        (key, GenesisFee { policy: Some(policy.dependency()), extension_authority: extension_owner }),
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
    let mut trader = Trader {
        wallet: trader,
        assets: [points[4].clone(), points[5].clone()],
        state: points[0].clone(),
        vault,
        extension: None,
        claims: None,
    };
    let mut extension_wallet = None;
    if let Some(owner) = extension_owner {
        let mut signer = extension_signer;
        let mut holdings = extension::seed_wallet(
            node,
            programs,
            &pool,
            &mut trader.wallet,
            &mut trader.assets,
            (owner, "range-extension-seed-wallet"),
            &BUDGET,
        )?;
        let mut vault = extension::Vault::connect(node, programs, &pool, owner)?;
        let prefund = vault.manage(
            node,
            programs,
            &mut signer,
            &mut holdings,
            if campaign.is_some() { [20; 2] } else { [8, if pair_extension || mixed_extension { 0 } else { 40 }] },
            &BUDGET,
        )?;
        trader.extension = Some(vault);
        if pair_extension || mixed_extension {
            let participants = extension_pair::Participants {
                first: &mut trader,
                second: &mut issuer,
                governor: &mut governor,
                beneficiary: &mut beneficiary,
                authority: signer,
                authority_holdings: holdings,
            };
            return if let Some((root, seed)) = campaign {
                extension_campaign::run(
                    node,
                    programs,
                    &pool,
                    &mut policy,
                    participants,
                    (root, seed, [position.cells[3].clone(), points[3].clone()]),
                )
            } else if mixed_extension {
                extension_pair::run_mixed(node, programs, &pool, &mut policy, participants, prefund)
            } else {
                extension_pair::run(node, programs, &pool, &mut policy, participants, prefund)
            };
        }
        extension_wallet = Some((signer, holdings, prefund));
    }
    if claim_extension {
        let [asset_a, asset_b] = &mut trader.assets;
        trader.claims = Some([
            extension_claims::Funding::open(node, programs, &pool.key.assets[0], asset_a, &mut trader.wallet, (103, "a"), &BUDGET)?,
            extension_claims::Funding::open(node, programs, &pool.key.assets[1], asset_b, &mut trader.wallet, (150, "b"), &BUDGET)?,
        ]);
    }
    let request = |direction, amount, tick| Request {
        direction,
        amount,
        price_limit: range::price_at_tick(tick).expect("fixture tick"),
        fee_bps: 0,
        step_limit: STEPS,
    };
    let buy = Amount::ExactInput { gross: 100, minimum_output: 1 };
    let first = trader.swap(
        node,
        programs,
        &pool,
        request(Direction::BToA, buy, 4186),
        SwapTerms {
            adjustment: if extension_owner.is_some() { ExtensionAdjustment::Charge(5) } else { ExtensionAdjustment::None },
            ..Default::default()
        },
    )?;
    let prior_policy = quote_fee_policy(node, programs, &pool)?;
    policy.update(node, programs, policy_program, [&mut governor, &mut trader.wallet], [300, 900])?;
    let updated_policy = quote_fee_policy(node, programs, &pool)?;
    let retired = prior_policy.dependency().out_point();
    ensure!(
        matches!(prior_policy.freshness(&node.rpc)?, QuoteFreshness::TipChanged(_))
            && observe_freshness(&node.rpc, updated_policy.origin, prior_policy.observations())?
                == QuoteFreshness::InputUnavailable(retired.clone())
            && prior_policy.revision.checked_add(1) == Some(updated_policy.revision)
            && updated_policy.dependency() == policy.dependency(),
        "fee discovery did not replace the spent policy dependency"
    );
    node.records.last_mut().context("missing updated fee policy case")?["live_policy_refresh"] = json!({
        "retired":prefixed(retired.as_slice()),"current":prefixed(updated_policy.dependency().out_point().as_slice()),
        "revision":updated_policy.revision,"old_dependency":"unavailable",
    });
    let sell = Amount::ExactOutput { output: 24, maximum_input: 75 };
    let second = trader.swap(
        node,
        programs,
        &pool,
        request(Direction::AToB, sell, 4070),
        SwapTerms {
            stale_revision: Some(prior_policy.revision),
            adjustment: if extension_owner.is_some() { ExtensionAdjustment::Rebate(7) } else { ExtensionAdjustment::None },
            ..Default::default()
        },
    )?;
    let third = trader.swap(node, programs, &pool, request(Direction::BToA, buy, 4176), SwapTerms::default())?;
    if let Some((mut signer, mut holdings, prefund)) = extension_wallet {
        let fourth = trader.swap(
            node,
            programs,
            &pool,
            request(Direction::AToB, buy, 4070),
            SwapTerms {
                adjustment: ExtensionAdjustment::Charge(3),
                label: Some("range-extension-exact-input-a"),
                ..Default::default()
            },
        )?;
        let reverse = Amount::ExactOutput { output: 5, maximum_input: 75 };
        let fifth = trader.swap(
            node,
            programs,
            &pool,
            request(Direction::BToA, reverse, 4176),
            SwapTerms {
                adjustment: ExtensionAdjustment::Rebate(4),
                label: Some("range-extension-exact-output-b"),
                ..Default::default()
            },
        )?;
        let before = observe_ticks(node, programs, &pool, current_tip(node)?, TickRead::Cold)?;
        let vault = trader.extension.as_mut().context("missing extension vault")?;
        let withdrawal = vault.manage(node, programs, &mut signer, &mut holdings, [0; 2], &BUDGET)?;
        let after = observe_ticks(node, programs, &pool, current_tip(node)?, TickRead::Cold)?;
        ensure!(before.state == after.state && before.balances == after.balances, "extension withdrawal moved the live pool");
        let mut collections = Vec::new();
        for withdrawal in [Collection::Partial, Collection::Final] {
            let payee = Payee { beneficiary: &mut beneficiary, governor: &mut governor, claims: None };
            collections.push(collect(node, programs, &pool, &policy, &mut trader.state, payee, withdrawal)?);
            vault.confirm(node, programs)?;
        }
        return Ok(json!({"governed_fees":[first,second,third,fourth,fifth],"extension_management":[prefund,withdrawal],
            "protocol_collections":collections}));
    }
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
    let mut inputs = vec![state.clone(), reserve_sibling(state, 1)?, reserve_sibling(state, 2)?, beneficiary.funding()?];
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
        // Both participating Types check the beneficiary. CKB group order
        // follows their complete Script hashes across deployments.
        let owner_verifiers =
            [programs.swap.as_ref()].into_iter().chain(programs.claims.as_ref().filter(|_| deposit.is_some())).collect::<Vec<_>>();
        let mut diverted = tx.outputs().into_iter().collect::<Vec<_>>();
        let payout = deposit.as_ref().map_or(4, fee_claims::Deposit::first_ticket);
        diverted[payout] = diverted[payout].clone().as_builder().lock(node.owner(governor.key)).build();
        node.reject_one_of(
            &tx.as_advanced_builder().set_outputs(diverted).build(),
            &owner_verifiers,
            "range-treasury-rejects-diverted-payment",
            47,
        )?;
        inputs[3] = governor.funding()?;
        let unauthorized =
            node.build(&inputs, outputs, expected.len(), witnesses)?.as_advanced_builder().cell_dep(policy.dependency()).build();
        node.reject_one_of(&unauthorized, &owner_verifiers, "range-treasury-rejects-governor-collection", 47)?;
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
    let payout = if deposit.is_some() { fee_recipe::CollectionPayout::Claims(amounts) } else { fee_recipe::CollectionPayout::Wallet };
    let candidate = fee_recipe::collect(node, programs, false, payout, policy.dependency(), tx)?;
    let points = fee_recipe::commit(node, programs, candidate, collection.label(), &BUDGET)?;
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
