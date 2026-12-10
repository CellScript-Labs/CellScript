//! Compare receipt architectures on the same two-pool signed transcript.

use super::*;
use crate::{
    backed_claims::{observe_vault, ClaimPrograms, Position as ClaimVault},
    concentrated_multi_batch::{self as batch, Action, ClaimCredit, Market, Operation, PositionInputs, PositionLane},
    concentrated_pool::PositionCell,
    concentrated_range_settlement::PositionFunding,
    concentrated_settlement::{receipt_script, STEPS},
};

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
    let mut position_lanes = Vec::new();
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
        position_lanes.extend(positions.iter().enumerate().map(|(index, live)| PositionLane {
            owner: index,
            pool: index,
            identity: script_hash(&live.script),
            state: PositionFunding { opening: live.position, account: live.account },
        }));
    }
    let snapshots = [
        observe_ticks(node, programs, &pools[0], current_tip(node)?, TickRead::Cold)?,
        observe_ticks(node, programs, &pools[1], current_tip(node)?, TickRead::Cold)?,
    ];
    let markets = || -> Result<Vec<_>> {
        pools
            .iter()
            .zip(&positions)
            .zip(&snapshots)
            .map(|((pool, position), snapshot)| {
                ensure!(snapshot.state == position.cells[0], "multi-pool predecessor changed");
                let pool_hash = script_hash(&pool.identity);
                let index = TickIndex::reconstruct(pool_hash, snapshot.balances.root, snapshot.index.initialized())
                    .map_err(|error| anyhow::anyhow!("multi-batch tick index: {error:?}"))?;
                Ok(Market {
                    pool: pool_hash,
                    assets: pool.key.assets.each_ref().map(script_hash),
                    fee: pool.key.fee,
                    spacing: pool.key.spacing,
                    deployment: pool.key.deployment,
                    balances: snapshot.balances,
                    index,
                })
            })
            .collect()
    };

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
    if let Some(custody) = &custody {
        let first_origin = seed_assets[0].take().context("missing A for Claim backing")?;
        let second_origin = seed_assets[1].take().context("missing B for Claim backing")?;
        let (first, _) = fund_claim(node, programs, custody, &mut trader, (&assets[0], first_origin), 22, "first")?;
        let (second, change) = fund_claim(node, programs, custody, &mut trader, (&assets[1], second_origin), 10, "second")?;
        seed_assets[1] = Some(change);
        funded_claims.extend([first, second]);
    }
    let claims = funded_claims
        .iter()
        .map(|claim| -> Result<_> {
            Ok(ClaimCredit {
                owner: 0,
                asset: script_hash(&claim.vault.asset),
                vault: script_hash(&claim.vault.layout.vault_type),
                ticket: value(node, &claim.ticket)?,
                supply: claim.vault.supply,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let seed_balance = |slot: usize| seed_assets[slot].as_ref().map_or(Ok(0), |point| value(node, point));
    let opening =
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
    let mut wallets = wallet_cells(node, &opening)?;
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
    let with_claims = !claims.is_empty();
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
    let prepare = |operations: &[Operation]| -> Result<Option<batch::Execution>> {
        Ok(if with_positions {
            batch::prepare_batch(
                markets()?,
                opening.clone(),
                operations,
                &claims,
                Some(PositionInputs { positions: &position_lanes, codes: programs.deployment_codes() }),
            )
        } else if with_claims {
            batch::prepare_with_claims(markets()?, opening.clone(), operations, &claims)
        } else {
            batch::prepare(markets()?, opening.clone(), operations)
        })
    };
    let plan = prepare(&operations)?.context("unquotable multi-pool settlement")?;
    let mut early = operations;
    let early_row = usize::from(with_positions);
    early.swap(early_row, early_row + 1);
    ensure!(prepare(&early)?.is_none(), "multi-pool quote accepted future credit");

    let mut outputs = Vec::new();
    let receipt_code = programs.swap.script(&[]).code_hash();
    for (index, market) in plan.markets.iter().enumerate() {
        outputs.extend(pool_cells(programs, &pools[index], market.balances)?);
        outputs.push(cell(
            locks[0].clone(),
            Some(receipt_script(market.pool, &positions[index].cells[0], receipt_code.clone())),
            programs.swap.data(
                "SwapReceipt",
                &batch::receipt_fields(market.pool, script_hash(&locks[0]), opening.len(), operations.len(), plan.mode),
            )?,
        ));
    }
    outputs.extend(wallet_cells(node, &plan.closing)?);
    let claim_output = outputs.len();
    if let Some(custody) = &custody {
        for (claim, removed) in funded_claims.iter().zip(&plan.redeemed) {
            let vault = &claim.vault;
            outputs.extend(custody.vault_cells(&vault.layout, &vault.asset, vault.supply - removed, vault.revision + 1)?);
            let remaining = value(node, &claim.ticket)? - removed;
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
    let mut inputs = positions.iter().flat_map(|position| position.cells[..3].iter().cloned()).collect::<Vec<_>>();
    inputs.extend_from_slice(&seed[..wallet_count]);
    let claim_input = inputs.len();
    for claim in &funded_claims {
        inputs.extend(claim.vault.points.clone());
        inputs.push(claim.ticket.clone());
    }
    let position_input = inputs.len();
    for live in &positions[..position_lanes.len()] {
        inputs.push(live.cells[3].clone());
    }
    inputs.push(seed[wallet_count].clone());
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
        for (lane, witness) in witnesses.iter_mut().skip(position_input).take(position_lanes.len()).enumerate() {
            *witness =
                programs.position.witness(&[Arg::U64((position_input + lane) as u64), Arg::U64((position_output + lane) as u64)])?;
        }
        witnesses.push(packed::WitnessArgs::new_builder().output_type(Some(Bytes::copy_from_slice(proof)).pack()).build());
        node.build(&inputs, outputs, expected.len(), witnesses)
    };
    let claim_header = if with_claims { 8 + claims.len() * 16 } else { 0 };
    let position_header = if with_positions { 8 + position_lanes.len() * 16 + 160 } else { 0 };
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

    let candidate = build(node, outputs, &plan.tape)?;
    let (signed, admission) = submit_with_budget(node, programs, &candidate, BUDGET)?;
    let points = node.complete_submitted(&signed, "multi-batch-settle-two-pools", admission)?;
    for (point, output) in points.iter().zip(expected) {
        ensure!(node.refresh(point)? == output, "committed multi-pool Cell differs from signed transaction");
    }
    let mut pool_states = Vec::new();
    for (index, market) in plan.markets.into_iter().enumerate() {
        let observed = observe_ticks(node, programs, &pools[index], current_tip(node)?, TickRead::Cold)?;
        ensure!(
            observed.state == points[4 * index]
                && observed.balances == market.balances
                && observed.index.initialized().eq(market.index.initialized()),
            "committed pool differs from ordered replay"
        );
        pool_states.push(json!({"price": observed.balances.price,"tick":observed.balances.tick,"revision":observed.balances.revision,
            "principal":observed.balances.principal,"lp":observed.balances.position_fees,"surplus":observed.balances.surplus}));
    }
    let mut claim_states = Vec::new();
    for (index, (claim, removed)) in funded_claims.into_iter().zip(plan.redeemed).enumerate() {
        let output = claim_output + 3 * index;
        let mut vault = claim.vault;
        let backing = vault.supply - removed;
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
