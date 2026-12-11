//! Compare receipt architectures on the same two-pool signed transcript.

#[path = "concentrated_multi_recipe.rs"]
mod recipe;

use super::*;
use crate::{
    backed_claims::{observe_vault, ClaimPrograms, Position as ClaimVault},
    concentrated_multi_batch::{self as batch, Action, Operation},
    concentrated_multi_batch_quotes::{BatchQuote, ClaimInput, Opening, PoolInput, PositionInput},
    concentrated_pool::PositionCell,
    concentrated_pool_catalog::{Catalog, CatalogDeployment, CatalogLimits},
    concentrated_settlement::{receipt_script, STEPS},
    live_settlement_cells::sibling,
    recipe_builder::Candidate,
    route_quote_rpc::QuoteFreshness,
    route_search::ChainSnapshot,
};

use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation as LiveCell;

const DONATION: [u64; 2] = [7, 11];
const DONOR_FUNDING: u128 = 100;
const DONATION_CASE: &str = "multi-batch-replace-first-pool-with-donation";

const BUDGET: CommitBudget = CommitBudget { cycles: 28_000_000, transaction_bytes: 20_480, witness_bytes: 13_312 };

struct FundedClaim {
    vault: ClaimVault,
    ticket: packed::OutPoint,
}

fn fund_claim(
    node: &mut Backend,
    programs: &Programs,
    custody: &ClaimPrograms<'_>,
    holder: &mut Wallet,
    (asset, origin): (&packed::Script, packed::OutPoint),
    supply: u128,
    lane: &str,
) -> Result<(FundedClaim, packed::OutPoint)> {
    let (layout, tx) = custody.open_candidate(node, asset, holder, origin)?;
    let opened = bundle::submit_checked_with_budget(node, &programs.all(), &tx, &format!("multi-batch-open-{lane}-claim"), &BUDGET)?;
    let mut vault =
        ClaimVault { asset: asset.clone(), layout, points: [opened[0].clone(), opened[1].clone()], supply: 0, revision: 0 };
    let (supply, tx) = custody.deposit_candidate(node, &vault, holder, opened[2].clone(), supply)?;
    let funded = bundle::submit_checked_with_budget(node, &programs.all(), &tx, &format!("multi-batch-fund-{lane}-claim"), &BUDGET)?;
    vault.continue_at(&funded, supply);
    ensure!(observe_vault(node, &vault)?.balances.claim_backing == supply, "Claim deposit differs from live backing");
    Ok((FundedClaim { vault, ticket: funded[2].clone() }, funded[3].clone()))
}

struct BatchSources<'a> {
    pools: &'a [Pool; 2],
    positions: &'a [LivePosition],
    owners: &'a [packed::Script],
    wallets: &'a [packed::OutPoint],
    claims: &'a [FundedClaim],
    fee: &'a packed::OutPoint,
}

fn observe_cell(node: &mut Backend, point: &packed::OutPoint) -> Result<LiveCell> {
    let (output, data) = node.refresh(point)?;
    Ok(LiveCell { out_point: point.clone(), output, data })
}

impl<'a> BatchSources<'a> {
    fn opening(&self, node: &mut Backend, programs: &'a Programs, catalog: Option<&'a Catalog>) -> Result<Opening<'a>> {
        let tip = current_tip(node)?;
        let origin = ChainSnapshot { genesis: node.network_domain, tip: tip.hash, height: tip.height, confirmed: true };
        let mut pools = Vec::new();
        for pool in self.pools {
            let opening = if let Some(catalog) = catalog {
                ensure!(catalog.origin() == origin, "catalog and batch funding observations use different tips");
                let mut candidates = catalog.pools().values().filter(|observed| observed.key.bytes() == pool.key.bytes());
                let observed = candidates.next().context("no discovered pool for the wallet's admitted key")?;
                ensure!(candidates.next().is_none(), "the fixture requires a unique discovered pool for each key");
                let ticks = with_deployed_tick_contracts(programs, |contracts| {
                    Ok(read_ticks_paginated(&observed.source, &observed.key, contracts, tip, COLD_REPLAY, &node.rpc)?)
                })?;
                ensure!(ticks.balances == observed.balances, "discovered balances differ from authenticated tick history");
                PoolInput { identity: &observed.source.pool_type, key: &observed.key, ticks, cells: observed.cells.clone() }
            } else {
                let ticks = observe_ticks(node, programs, pool, tip, TickRead::Cold)?;
                let cells = [
                    observe_cell(node, &ticks.state)?,
                    observe_cell(node, &sibling(&ticks.state, 1)?)?,
                    observe_cell(node, &sibling(&ticks.state, 2)?)?,
                ];
                PoolInput { identity: &pool.identity, key: &pool.key, ticks, cells }
            };
            pools.push(opening);
        }
        let wallets = self.wallets.iter().map(|point| observe_cell(node, point)).collect::<Result<Vec<_>>>()?;
        let mut claims = Vec::new();
        for claim in self.claims {
            let [state, reserve] = &claim.vault.points;
            let cells = [observe_cell(node, state)?, observe_cell(node, reserve)?, observe_cell(node, &claim.ticket)?];
            claims.push(ClaimInput { layout: &claim.vault.layout, asset: &claim.vault.asset, owner: 0, cells });
        }
        let mut positions = Vec::new();
        for (lane, position) in self.positions.iter().enumerate() {
            let cell = observe_cell(node, &position.cells[3])?;
            positions.push(PositionInput { pool: lane, owner: lane, identity: &position.script, cell });
        }
        let mut dependencies = Vec::new();
        for program in programs.all() {
            let point = node.code_points.get(&program.name).context("missing deployed multi-pool executable")?.clone();
            dependencies.push(observe_cell(node, &point)?);
        }
        let fee = observe_cell(node, self.fee)?;
        Ok(Opening {
            origin,
            codes: programs.deployment_codes(),
            position_metadata: &programs.position.metadata,
            pools,
            owners: self.owners,
            wallets,
            claims,
            positions,
            fee,
            dependencies,
        })
    }
}

fn discover_pools(node: &Backend, programs: &Programs, keys: &[PoolKey], previous: Option<&Catalog>) -> Result<Catalog> {
    let deployment = CatalogDeployment {
        pool_code: programs.pool.script(&[]).code_hash().unpack(),
        state_lock: programs.state_lock.script(&[]).code_hash().unpack(),
        reserve_lock: programs.reserve.script(&[]).code_hash().unpack(),
        metadata: &programs.pool.metadata,
    };
    let checkpoints = index_store(&node.run_dir)?;
    let limits = CatalogLimits { rollback_depth: 64, index_blocks: 4096, origin_blocks: 128, pools: 8 };
    match previous {
        Some(previous) => deployment.refresh(&node.rpc, &checkpoints, keys, limits, previous),
        None => deployment.discover(&node.rpc, &checkpoints, keys, limits),
    }
}

fn compare_quote(known: &BatchQuote, discovered: &BatchQuote) -> Result<()> {
    ensure!(
        known.origin == discovered.origin
            && known.inputs().eq(discovered.inputs())
            && known.dependencies().eq(discovered.dependencies())
            && known.pool_roots == discovered.pool_roots
            && known.execution.tape == discovered.execution.tape
            && known.execution.closing == discovered.execution.closing,
        "catalog and explicit pool origins produced different settlement quotes"
    );
    Ok(())
}

fn block_record(block: BlockRef) -> Value {
    json!({"hash":prefixed(&block.hash), "height":block.height})
}

fn catalog_record(catalog: &Catalog) -> Value {
    let pools = catalog
        .pools()
        .values()
        .map(|pool| {
            json!({
                "type":prefixed(pool.source.pool_type.as_slice()),
                "creation":prefixed(pool.source.creation.as_slice()),
                "creation_block":block_record(pool.source.creation_block),
                "state_block":block_record(pool.state_block),
                "inputs":pool.cells.iter().map(|cell| prefixed(cell.out_point.as_slice())).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "pools":pools,
        "origin_blocks":catalog.origin_blocks,
        "reused_origins":catalog.reused_origins,
        "index_blocks":catalog.index_recovery.fetched_blocks,
        "resumed_from":catalog.index_recovery.resumed_from.map(block_record),
    })
}

fn compare_catalog_refresh(
    node: &mut Backend,
    programs: &Programs,
    sources: &BatchSources<'_>,
    keys: &[PoolKey],
    previous: &Catalog,
    original: &BatchQuote,
) -> Result<(Catalog, BatchQuote, Value)> {
    let cached = discover_pools(node, programs, keys, Some(previous))?;
    let full = discover_pools(node, programs, keys, None)?;
    let quote = sources.opening(node, programs, Some(&cached))?.rebuild(original)?;
    compare_quote(&sources.opening(node, programs, Some(&full))?.rebuild(original)?, &quote)?;
    let mut evidence = catalog_record(&cached);
    ensure!(
        cached.origin() == full.origin()
            && cached.reused_origins == full.pools().len()
            && cached.origin_blocks == 0
            && evidence["pools"] == catalog_record(&full)["pools"],
        "cached catalog differs from the full branch scan"
    );
    evidence["full_scan_blocks"] = json!(full.origin_blocks);
    Ok((cached, quote, evidence))
}

fn reorg_donation(
    node: &mut Backend,
    programs: &Programs,
    sources: &BatchSources<'_>,
    keys: &[PoolKey],
    initial: &Catalog,
    original: &BatchQuote,
    candidate: &TransactionView,
) -> Result<(Catalog, BatchQuote, Vec<packed::OutPoint>, Value)> {
    let common = current_tip(node)?;
    let live_before = node.live.clone();
    let (signed, admission) = submit(node, programs, candidate)?;
    let orphan_outputs = node.complete_submitted(&signed, DONATION_CASE, admission)?;
    let orphan = node.records.pop().context("missing first donation commitment")?;
    let orphan_tip = current_tip(node)?;
    let (orphan_catalog, orphan_quote, orphan_evidence) = compare_catalog_refresh(node, programs, sources, keys, initial, original)?;
    ensure!(orphan_quote.inputs().take(3).eq(&orphan_outputs[..3]), "first branch did not consume the donation outputs");

    node.node.rpc("truncate", vec![json!(prefixed(&common.hash))])?;
    node.node.wait_tx_pool_tip("multi-pool rollback")?;
    ensure!(current_tip(node)? == common, "multi-pool reorg restored a different tip");
    node.live = live_before;
    let (_, rolled_quote, rolled_evidence) = compare_catalog_refresh(node, programs, sources, keys, &orphan_catalog, original)?;
    compare_quote(original, &rolled_quote)?;
    ensure!(orphan_quote.freshness(&node.rpc)? == QuoteFreshness::TipChanged(common), "orphaned quote did not report the rollback");

    node.node.generate_block()?;
    node.node.wait_tx_pool_tip("multi-pool replacement branch")?;
    let (replacement, admission) = submit(node, programs, candidate)?;
    ensure!(signed.data().as_slice() == replacement.data().as_slice(), "re-signed donation changed bytes on the replacement branch");
    let outputs = node.complete_submitted(&replacement, DONATION_CASE, admission)?;
    let tip = current_tip(node)?;
    ensure!(
        tip != orphan_tip
            && node.rpc.get_block_hash(orphan_tip.height.into())? != Some(H256::from(orphan_tip.hash))
            && outputs == orphan_outputs,
        "multi-pool replacement did not orphan the original block and reinclude the exact donation"
    );
    let (catalog, quote, replacement_evidence) = compare_catalog_refresh(node, programs, sources, keys, &orphan_catalog, original)?;
    ensure!(
        quote.execution.tape == orphan_quote.execution.tape
            && quote.inputs().eq(orphan_quote.inputs())
            && quote.dependencies().eq(orphan_quote.dependencies()),
        "the replacement branch changed the re-included settlement"
    );
    let evidence = json!({
        "initial":catalog_record(initial), "refreshed":replacement_evidence,
        "reorg":{
            "common":block_record(common), "orphan_tip":block_record(orphan_tip), "replacement_tip":block_record(tip),
            "orphan_commitment":orphan["commitment"], "donation_hash":orphan["serialized_transaction_hash"],
            "orphaned":orphan_evidence, "restored":rolled_evidence,
        },
    });
    Ok((catalog, quote, outputs, evidence))
}

fn fund_donor(
    node: &mut Backend,
    programs: &Programs,
    trader: &mut Wallet,
    donor: u8,
    assets: &[packed::Script],
    funding: [packed::OutPoint; 2],
) -> Result<([packed::OutPoint; 2], packed::OutPoint)> {
    let mut outputs = Vec::new();
    for (asset, point) in assets.iter().zip(&funding) {
        outputs.push(token_cell(&programs.asset, node, asset, donor, DONOR_FUNDING)?);
        let change = value(node, point)?.checked_sub(DONOR_FUNDING).context("missing competing donor inventory")?;
        outputs.push(token_cell(&programs.asset, node, asset, trader.key, change)?);
    }
    outputs.push(cell(node.owner(trader.key), None, vec![]));
    let inputs = [funding[0].clone(), funding[1].clone(), trader.funding()?];
    let unsigned = node.build(&inputs, outputs, 4, vec![])?;
    let (tx, admission) = submit_with_budget(node, programs, &unsigned, BUDGET)?;
    let points = node.complete_submitted(&tx, "multi-batch-fund-competing-donor", admission)?;
    Ok(([points[0].clone(), points[2].clone()], points[3].clone()))
}

pub(crate) fn run(node: &mut Backend, programs: &Programs) -> Result<Value> {
    let keys: [u8; 4] = node.key_labels.as_slice().try_into().context("expected four fixture signers")?;
    let funding = [14, 2, 2, 0];
    let [mut trader, mut issuer_b, mut issuer_c, _] =
        deploy_and_fund(node, &programs.all(), std::array::from_fn(|index| (keys[index], funding[index])))?;
    let mut assets = [
        issue_asset(&programs.asset, node, keys[0], keys[0], trader.funding()?, "multi-batch-issue-asset-first")?,
        issue_asset(&programs.asset, node, keys[1], keys[0], issuer_b.funding()?, "multi-batch-issue-asset-second")?,
        issue_asset(&programs.asset, node, keys[2], keys[0], issuer_c.funding()?, "multi-batch-issue-asset-third")?,
    ];
    assets.sort_by_key(|(script, _)| script_hash(script));
    let [(a, a_funding), (b, b_funding), (c, c_funding)] = assets;
    let holding = value(node, &b_funding)?;
    let half = holding / 2;
    let locks = keys.map(|key| node.owner(key));
    let split = node.build(
        &[b_funding, trader.funding()?],
        vec![
            token_cell(&programs.asset, node, &b, keys[0], half)?,
            token_cell(&programs.asset, node, &b, keys[0], holding - half)?,
            cell(locks[0].clone(), None, vec![]),
        ],
        2,
        vec![],
    )?;
    let (signed, admission) = submit_with_budget(node, programs, &split, BUDGET)?;
    let split = node.complete_submitted(&signed, "multi-batch-split-shared-asset", admission)?;
    let key = |assets, fee| PoolKey {
        assets,
        network: node.network_domain,
        deployment: programs.settlement().committed,
        fee,
        fee_policy: None,
        spacing: 60,
    };
    let first_key = key([a.clone(), b.clone()], 30);
    let second_key = key([b.clone(), c.clone()], 65);
    let pools = [
        genesis_from_assets(node, programs, &mut trader, 0, first_key, [a_funding, split[0].clone()], "multi-batch-open-first-pool")?,
        genesis_from_assets(
            node,
            programs,
            &mut trader,
            0,
            second_key,
            [split[1].clone(), c_funding],
            "multi-batch-open-second-pool",
        )?,
    ];
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing pool layout")?;
    let mut open = |pool: &Pool, label| {
        let initial = [
            pool.state.clone(),
            packed::OutPoint::new(pool.state.tx_hash(), 1),
            packed::OutPoint::new(pool.state.tx_hash(), 2),
            pool.assets[0].clone(),
            pool.assets[1].clone(),
        ];
        open_position(node, programs, pool, &mut trader, &initial, &layout, label)
    };
    let mut positions = [open(&pools[0], "multi-batch-fund-first-range")?, open(&pools[1], "multi-batch-fund-second-range")?];
    let with_positions = programs.position.entry == "verify_ordered";
    if with_positions {
        let other = &mut positions[1];
        let (output, data) = node.refresh(&other.cells[3])?;
        let actual = PositionCell::read(&programs.position.metadata, &output, &data, &other.script, other.position.pool)
            .context("unbound second Position before transfer")?;
        let transferred = actual.transfer(locks[1].clone()).context("encode second Position transfer")?;
        other.cells[3] = multiple_positions::wallet_action(
            node,
            &programs.position,
            &mut trader,
            other.cells[3].clone(),
            transferred,
            "multi-batch-transfer-second-position",
        )?;
        other.position.owner = script_hash(&locks[1]);
    }
    let assets = [a, b, c];
    let custody = programs.claims.as_ref().map(|claims| ClaimPrograms {
        asset: &programs.asset,
        reserve: &programs.reserve,
        lock: &programs.state_lock,
        claims,
    });
    let mut seed_assets = [
        Some(positions[0].funding_cells[0].clone()),
        Some(positions[0].funding_cells[1].clone()),
        Some(positions[1].funding_cells[0].clone()),
        Some(positions[1].funding_cells[1].clone()),
    ];
    let mut funded_claims = Vec::new();
    let mut donor_funding = None;
    if let Some(custody) = &custody {
        let first_origin = seed_assets[0].take().context("missing A for Claim backing")?;
        let second_origin = seed_assets[1].take().context("missing B for Claim backing")?;
        let (first, remaining_a) = fund_claim(node, programs, custody, &mut trader, (&assets[0], first_origin), 22, "first")?;
        let (second, change) = fund_claim(node, programs, custody, &mut trader, (&assets[1], second_origin), 10, "second")?;
        seed_assets[1] = Some(change);
        if with_positions {
            let remaining_b = seed_assets[2].take().context("missing independent B funding")?;
            let (funding, change) = fund_donor(node, programs, &mut trader, issuer_c.key, &assets[..2], [remaining_a, remaining_b])?;
            donor_funding = Some(funding);
            seed_assets[2] = Some(change);
        }
        funded_claims.extend([first, second]);
    }
    let seed_balance = |slot: usize| seed_assets[slot].as_ref().map_or(Ok(0), |point| value(node, point));
    let seed_opening =
        vec![vec![seed_balance(0)?, 0, 0], vec![0; 3], vec![0; 3], vec![0, seed_balance(1)? + seed_balance(2)?, seed_balance(3)?]];
    let wallet_cells = |node: &Backend, balances: &[Vec<u128>]| -> Result<Vec<Cell>> {
        let mut outputs = Vec::new();
        for ((key, lock), wallet) in keys.into_iter().zip(&locks).zip(balances) {
            for (asset, amount) in assets.iter().zip(wallet) {
                let (typed, data) = token_cell(&programs.asset, node, asset, key, (*amount).max(1))?;
                outputs.push(if *amount == 0 {
                    let (output, data) = cell(lock.clone(), None, vec![]);
                    (output.as_builder().capacity(typed.capacity()).build(), data)
                } else {
                    (typed, data)
                });
            }
        }
        Ok(outputs)
    };
    let mut wallets = wallet_cells(node, &seed_opening)?;
    let wallet_count = wallets.len();
    wallets.push(cell(locks[0].clone(), None, vec![]));
    let mut seed_inputs = seed_assets.into_iter().flatten().collect::<Vec<_>>();
    seed_inputs.push(trader.funding()?);
    seed_inputs.push(trader.funding()?);
    let seed = node.build(&seed_inputs, wallets, wallet_count, vec![])?;
    let (signed, admission) = submit_with_budget(node, programs, &seed, BUDGET)?;
    let seed = node.complete_submitted(&signed, "multi-batch-fund-wallets", admission)?;

    let swap = |pool: usize, direction, amount, tick| Action::Swap {
        pool,
        request: Request {
            direction,
            amount,
            price_limit: range::price_at_tick(tick).expect("fixture tick"),
            fee_bps: pools[pool].key.fee,
            step_limit: STEPS,
        },
    };
    let wallet_operations = [
        Operation { owner: 0, action: swap(0, Direction::AToB, Amount::ExactOutput { output: 20, maximum_input: 40 }, 4050) },
        Operation { owner: 0, action: Action::Pay { recipient: 1, asset: 1, amount: 12 } },
        Operation { owner: 1, action: swap(1, Direction::AToB, Amount::ExactOutput { output: 7, maximum_input: 12 }, 4050) },
        Operation { owner: 1, action: Action::Pay { recipient: 2, asset: 2, amount: 5 } },
        Operation { owner: 2, action: swap(1, Direction::BToA, Amount::ExactInput { gross: 5, minimum_output: 2 }, 4130) },
        Operation { owner: 2, action: Action::Pay { recipient: 3, asset: 1, amount: 1 } },
        Operation { owner: 3, action: Action::Forfeit { pool: 0, side: 1, amount: 1 } },
        Operation { owner: 1, action: Action::Donate { pool: 1, amounts: [0, 1] } },
    ];
    let with_claims = !funded_claims.is_empty();
    let funding = |index: usize, change, liquidity| Operation {
        owner: index,
        action: Action::FundPosition { pool: index, position: index, change, liquidity },
    };
    let operations = if with_positions {
        [
            funding(0, FundingChange::Remove, 2_000),
            Operation { owner: 0, action: Action::Redeem { claim: 0, amount: 22 } },
            wallet_operations[0],
            Operation { owner: 0, action: Action::Redeem { claim: 1, amount: 2 } },
            Operation { owner: 0, action: Action::Pay { recipient: 1, asset: 1, amount: 25 } },
            wallet_operations[2],
            funding(0, FundingChange::Add, 400),
            funding(1, FundingChange::Add, 400),
        ]
    } else if with_claims {
        [
            Operation { owner: 0, action: Action::Redeem { claim: 0, amount: 22 } },
            wallet_operations[0],
            Operation { owner: 0, action: Action::Redeem { claim: 1, amount: 2 } },
            Operation { owner: 0, action: Action::Pay { recipient: 1, asset: 1, amount: 21 } },
            wallet_operations[2],
            wallet_operations[3],
            wallet_operations[4],
            wallet_operations[7],
        ]
    } else {
        wallet_operations
    };
    let sources = BatchSources {
        pools: &pools,
        positions: if with_positions { &positions } else { &[] },
        owners: &locks,
        wallets: &seed[..wallet_count],
        claims: &funded_claims,
        fee: &seed[wallet_count],
    };
    let admitted_keys = pools.each_ref().map(|pool| pool.key.clone());
    let initial_catalog = with_positions.then(|| discover_pools(node, programs, &admitted_keys, None)).transpose()?;
    let first_quote = sources.opening(node, programs, initial_catalog.as_ref())?.quote(&operations)?;
    if initial_catalog.is_some() {
        compare_quote(&sources.opening(node, programs, None)?.quote(&operations)?, &first_quote)?;
    }
    ensure!(first_quote.freshness(&node.rpc)? == QuoteFreshness::Current, "multi-pool quote was stale at discovery");
    let (refreshed_catalog, quote, replaced, catalog_evidence) = if let Some(donor) = donor_funding {
        let (candidate, _) =
            multiple_positions::donation_candidate(node, programs, &pools[0], &positions[0], (&mut issuer_c, &donor), DONATION)?;
        let initial = initial_catalog.as_ref().context("missing original position catalog")?;
        let (catalog, quote, successors, evidence) =
            reorg_donation(node, programs, &sources, &admitted_keys, initial, &first_quote, &candidate)?;
        for spent in first_quote.inputs().take(3) {
            let cell = node.rpc.get_live_cell_with_include_tx_pool(spent.clone().into(), true, true)?;
            ensure!(cell.status != "live", "competing donation left a quoted pool Cell live");
        }
        (Some(catalog), quote, Some(successors), Some(evidence))
    } else {
        node.node.generate_block()?;
        (None, sources.opening(node, programs, None)?.rebuild(&first_quote)?, None, None)
    };
    let changed = first_quote.freshness(&node.rpc)?;
    ensure!(matches!(changed, QuoteFreshness::TipChanged(_)), "multi-pool quote accepted an advanced tip: {changed:?}");
    if refreshed_catalog.is_some() {
        compare_quote(&sources.opening(node, programs, None)?.rebuild(&first_quote)?, &quote)?;
    }
    if let Some(successors) = &replaced {
        ensure!(
            quote.inputs().take(3).eq(&successors[..3])
                && quote.inputs().skip(3).eq(first_quote.inputs().skip(3))
                && first_quote.pool_roots == quote.pool_roots
                && quote.execution.tape != first_quote.execution.tape
                && quote.execution.positions[0].account.owed > first_quote.execution.positions[0].account.owed,
            "competing donation did not reprice Position fees under the original commands"
        );
    } else {
        ensure!(
            first_quote.origin.height.checked_add(1) == Some(quote.origin.height)
                && first_quote.inputs().eq(quote.inputs())
                && first_quote.execution.tape == quote.execution.tape,
            "tip refresh changed the live opening or tape"
        );
    }
    let opening = &quote.opening;
    let claims = &quote.claims;
    let plan = &quote.execution;
    let inputs = quote.inputs().cloned().collect::<Vec<_>>();
    let mut early = operations;
    let early_row = usize::from(with_positions);
    early.swap(early_row, early_row + 1);
    let reason = sources.opening(node, programs, refreshed_catalog.as_ref())?.quote(&early).err();
    ensure!(
        reason.is_some_and(|error| error.to_string() == "unquotable ordered settlement from the live inputs"),
        "multi-pool quote accepted future credit"
    );

    let mut outputs = Vec::new();
    let receipt_code = programs.swap.script(&[]).code_hash();
    for (index, market) in plan.markets.iter().enumerate() {
        outputs.extend(pool_cells(programs, &pools[index], market.balances)?);
        outputs.push(cell(
            locks[0].clone(),
            Some(receipt_script(market.pool, &inputs[index * 3], receipt_code.clone())),
            programs.swap.data(
                "SwapReceipt",
                &batch::receipt_fields(market.pool, script_hash(&locks[0]), opening.len(), operations.len(), plan.mode),
            )?,
        ));
    }
    outputs.extend(wallet_cells(node, &plan.closing)?);
    let claim_output = outputs.len();
    if let Some(custody) = &custody {
        for ((claim, opening), removed) in funded_claims.iter().zip(claims).zip(&plan.redeemed) {
            let vault = &claim.vault;
            outputs.extend(custody.vault_cells(
                &vault.layout,
                &vault.asset,
                opening.backing - removed,
                opening.revision.checked_add(1).context("Claim revision overflow")?,
            )?);
            let remaining = opening.ticket - removed;
            outputs.push(if remaining == 0 {
                cell(locks[0].clone(), None, vec![])
            } else {
                custody.ticket(node, &vault.layout, keys[0], remaining)?
            });
        }
    }
    let position_output = outputs.len();
    for (live, successor) in positions.iter().zip(&plan.positions) {
        let (output, _) = node.refresh(&live.cells[3])?;
        let data = programs.position.data("PositionState", &successor.opening.fields_with_fees(successor.account))?;
        outputs.push((output, data.into()));
    }
    let expected = outputs.clone();
    outputs.push(cell(locks[0].clone(), None, vec![]));
    let claim_input = pools.len() * 3 + wallet_count;
    let position_input = claim_input + funded_claims.len() * 3;
    let position_count = plan.positions.len();
    let build = |node: &Backend, outputs: Vec<Cell>, proof: &[u8]| -> Result<TransactionView> {
        let mut witnesses = vec![packed::WitnessArgs::default(); outputs.len()];
        for index in 0..pools.len() {
            witnesses[3 * index] = programs.pool.witness(&[Arg::U64(3 * index as u64), Arg::U64(4 * index as u64)])?;
        }
        if let Some(custody) = &custody {
            let slots = (0..funded_claims.len())
                .flat_map(|lane| {
                    let i = claim_input + 3 * lane;
                    let o = claim_output + 3 * lane;
                    [(i, i as u64, o as u64), (i + 2, i as u64, o as u64)]
                })
                .collect::<Vec<_>>();
            let claim_witnesses = custody.witness(&slots)?;
            for (slot, ..) in slots {
                witnesses[slot] = claim_witnesses[slot].clone();
            }
        }
        for (lane, witness) in witnesses.iter_mut().skip(position_input).take(position_count).enumerate() {
            *witness =
                programs.position.witness(&[Arg::U64((position_input + lane) as u64), Arg::U64((position_output + lane) as u64)])?;
        }
        witnesses.push(packed::WitnessArgs::new_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build());
        node.build(&inputs, outputs, expected.len(), witnesses)
    };
    let claim_header = if with_claims { 8 + claims.len() * 16 } else { 0 };
    let position_header = if with_positions { 8 + position_count * 16 + 160 } else { 0 };
    let table = batch::HEADER_BYTES + 3 * 32 + pools.len() * 16 + opening.len() * 3 * 16 + claim_header + position_header;
    let mut verifiers: Vec<&Program> = vec![&programs.swap];
    verifiers.extend(programs.claims.iter());
    let mut early = plan.tape.clone();
    let early_row = table + early_row * batch::ROW_BYTES;
    let (a, b) = early[early_row..early_row + 2 * batch::ROW_BYTES].split_at_mut(batch::ROW_BYTES);
    a.swap_with_slice(b);
    node.reject_one_of(&build(node, outputs.clone(), &early)?, &verifiers, "multi-batch-rejects-future-credit", 5)?;
    let mut bad_peer = outputs.clone();
    let mut data = bad_peer[7].1.to_vec();
    data[32..64].copy_from_slice(&script_hash(&locks[1]));
    bad_peer[7].1 = data.into();
    node.reject_one_of(&build(node, bad_peer, &plan.tape)?, &verifiers, "multi-batch-rejects-peer-statement", 5)?;
    let mut bad_curve = plan.tape.clone();
    let tick = table
        + (if with_positions {
            5
        } else if with_claims {
            4
        } else {
            2
        }) * batch::ROW_BYTES
        + 64;
    let closing = u64::from_le_bytes(bad_curve[tick..tick + 8].try_into()?);
    bad_curve[tick..tick + 8].copy_from_slice(&(closing + 1).to_le_bytes());
    node.reject(&build(node, outputs.clone(), &bad_curve)?, &programs.swap, "multi-batch-rejects-peer-curve", 5)?;
    if with_claims {
        let mut extra_claim = outputs.clone();
        extra_claim[claim_output + 5].1 = (claims[1].ticket - plan.redeemed[1] + 1).to_le_bytes().to_vec().into();
        node.reject_one_of(&build(node, extra_claim, &plan.tape)?, &verifiers, "multi-batch-rejects-extra-claim-residual", 5)?;
    }

    if with_positions {
        let mut wrong_proof = plan.tape.clone();
        let first = table + operations.len() * batch::ROW_BYTES;
        wrong_proof[first] ^= 1;
        node.reject(&build(node, outputs.clone(), &wrong_proof)?, &programs.swap, "multi-batch-rejects-position-proof", 5)?;
        let mut wrong_position = outputs.clone();
        let mut data = wrong_position[position_output].1.to_vec();
        data[80] ^= 1;
        wrong_position[position_output].1 = data.into();
        node.reject(&build(node, wrong_position, &plan.tape)?, &programs.swap, "multi-batch-rejects-position-successor", 5)?;
    }

    let reference = build(node, outputs, &plan.tape)?;
    let recipe = recipe::compose(node, programs, &quote, &expected, keys[0])?;
    let candidate = &recipe.transaction;
    if replaced.is_some() {
        let retired_tape = packed::WitnessArgs::new_builder()
            .output_type(Some(Bytes::copy_from_slice(&first_quote.execution.tape)).pack())
            .build()
            .as_bytes()
            .pack();
        let mut witnesses = candidate.witnesses().into_iter().collect::<Vec<_>>();
        *witnesses.last_mut().context("missing terminal batch witness")? = retired_tape;
        let stale = candidate.as_advanced_builder().set_witnesses(witnesses).build();
        let error = quote.verify_candidate(&stale, &node.rpc).err().context("rebuilt quote accepted the retired transcript")?;
        ensure!(error.to_string() == "multi-pool candidate differs from the quoted transcript", "unexpected stale tape diagnostic");
    }
    quote.verify_candidate(candidate, &node.rpc)?;
    let installed = programs.all();
    let prepared = recipe.prepare(node, &installed, &reference)?;
    let bundle_hash = prepared.report["offline_report"]["bundle_hash"].clone();
    let (signed, signing) = Candidate::sign_compared(node, &installed, &prepared, &reference)?;
    let (signed, admission) = submit_signed(node, prepared, signed, signing, &BUDGET)?;
    let points = node.complete_submitted(&signed, "multi-batch-settle-two-pools", admission)?;
    recipe.record_settlement(node, bundle_hash)?;
    let reference = |origin: ChainSnapshot| {
        json!({"genesis":prefixed(&origin.genesis),"block_hash":prefixed(&origin.tip),
        "block_number":origin.height,"confirmed":origin.confirmed})
    };
    let mut observation = json!({
        "reference":reference(quote.origin), "stale_reference":reference(first_quote.origin),
        "refresh":if replaced.is_some() { "pool-replaced" } else { "tip-changed" },
        "inputs":quote.inputs().map(|point| prefixed(point.as_slice())).collect::<Vec<_>>(),
        "code_dependencies":quote.dependencies().map(|point| prefixed(point.as_slice())).collect::<Vec<_>>(),
        "tick_roots":quote.pool_roots.iter().map(|root| prefixed(root)).collect::<Vec<_>>(),
        "tape_hash":prefixed(&ckb_hash::blake2b_256(&quote.execution.tape)),
    });
    if replaced.is_some() {
        observation["retired"] = json!({
            "inputs":first_quote.inputs().map(|point| prefixed(point.as_slice())).collect::<Vec<_>>(),
            "tape":prefixed(&first_quote.execution.tape),
        });
    }
    if let Some(evidence) = catalog_evidence {
        observation["catalog"] = evidence;
    }
    node.records.last_mut().context("missing committed multi-pool settlement evidence")?["live_batch_quote"] = observation;

    for (point, output) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == output, "committed multi-pool Cell differs from signed transaction");
    }
    let mut pool_states = Vec::new();
    for (index, market) in plan.markets.iter().enumerate() {
        let observed = observe_ticks(node, programs, &pools[index], current_tip(node)?, TickRead::Cold)?;
        ensure!(
            observed.state == points[recipe.layout.output_index(&recipe::market_name(index), "pool")?]
                && observed.balances == market.balances
                && observed.index.initialized().eq(market.index.initialized()),
            "committed pool differs from ordered replay"
        );
        pool_states.push(json!({"price": observed.balances.price,"tick":observed.balances.tick,"revision":observed.balances.revision,
            "principal":observed.balances.principal,"lp":observed.balances.position_fees,"surplus":observed.balances.surplus}));
    }
    let mut claim_states = Vec::new();
    for (index, (claim, removed)) in funded_claims.into_iter().zip(plan.redeemed.iter().copied()).enumerate() {
        let output = recipe.layout.output_index(&recipe::claim_name(index), "vault")?;
        let mut vault = claim.vault;
        let backing = claims[index].backing - removed;
        vault.continue_at(&points[output..], backing);
        ensure!(observe_vault(node, &vault)?.balances.claim_backing == backing, "released Claim differs from its live backing");
        claim_states.push(json!({"released":removed,"supply":backing,"residual":claims[index].ticket-removed}));
    }
    let position_states = plan
        .positions
        .iter()
        .map(|position| {
            json!({"liquidity":position.opening.liquidity, "checkpoint":position.account.checkpoint,
            "owed":position.account.owed, "fraction":position.account.fraction})
        })
        .collect::<Vec<_>>();
    Ok(json!({"operations":operations.len(),"opening_wallets":opening,"closing_wallets":plan.closing,
        "pool_states":pool_states,"claims":claim_states,"positions":position_states}))
}
