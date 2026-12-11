//! Replay a generated mixed range plan through a pinned CKB node.

use super::*;
use crate::concentrated_campaign::{self as plan, Command, Opening, Swap};
use crate::concentrated_pool::PositionCell;
use crate::concentrated_range_settlement::{prepare_range_swap, RangeSwapPlan};
use crate::concentrated_settlement::STEP_BYTES;
use crate::protocol::issue_asset_amount;
use range_settlement::RangeSpend;

const STOCK: u128 = 100_000;
const BUDGET: CommitBudget =
    CommitBudget { cycles: plan::CYCLES, transaction_bytes: plan::TX_BYTES, witness_bytes: plan::WITNESS_BYTES };

struct Position {
    owner: usize,
    script: packed::Script,
    point: packed::OutPoint,
    funding: PositionFunding,
}

struct Campaign {
    pool: Pool,
    points: [packed::OutPoint; 3],
    balances: PoolBalances,
    ticks: TickIndex,
    wallets: [Wallet; 2],
    positions: Vec<Position>,
}

fn points<const N: usize>(outputs: &[packed::OutPoint], offset: usize) -> [packed::OutPoint; N] {
    std::array::from_fn(|index| outputs[offset + index].clone())
}

fn strings(values: [u128; 2]) -> [String; 2] {
    values.map(|number| number.to_string())
}

impl Campaign {
    fn open(node: &mut Backend, programs: &Programs) -> Result<Self> {
        let plan = [(node.key_labels[0], 36), (node.key_labels[1], 34)];
        let [mut first, mut second] = deploy_and_fund(node, &programs.all(), plan)?;
        let a = issue_asset_amount(&programs.asset, node, first.key, first.key, first.funding()?, "range-campaign-issue-a", STOCK)?;
        let b = issue_asset_amount(&programs.asset, node, second.key, first.key, second.funding()?, "range-campaign-issue-b", STOCK)?;
        let mut issued = [a, b];
        issued.sort_by_key(|(asset, _)| script_hash(asset));
        let [(a, a_point), (b, b_point)] = issued;
        let key = PoolKey {
            assets: [a, b],
            network: node.network_domain,
            deployment: programs.settlement().committed,
            fee: 30,
            fee_policy: None,
            spacing: 60,
        };
        let mut outputs = Vec::new();
        for owner in [first.key, second.key] {
            for asset in &key.assets {
                outputs.push(token_cell(&programs.asset, node, asset, owner, STOCK / 2)?);
            }
        }
        outputs.push(cell(node.owner(first.key), None, vec![]));
        let tx = node.build(&[a_point, b_point, first.funding()?], outputs, 4, vec![])?;
        let distributed = node.commit(&node.sign(&tx)?, "range-campaign-fund-two-owners")?;
        let pool = genesis_from_assets(node, programs, &mut first, 0, key, points(&distributed, 0), "range-campaign-genesis")?;
        [first.a, first.b] = pool.assets.clone();
        [second.a, second.b] = points(&distributed, 2);
        let balances = PoolBalances {
            price: range::price_at_tick(4096).context("range campaign opening price")?,
            tick: 4096,
            root: [0; 32],
            liquidity: 0,
            principal: [0; 2],
            position_fees: [0; 2],
            protocol_fees: [0; 2],
            growth: [0; 2],
            surplus: [0; 2],
            revision: 0,
        };
        let ticks = TickIndex::reconstruct(script_hash(&pool.identity), balances.root, [])
            .map_err(|error| anyhow::anyhow!("range campaign opening index: {error:?}"))?;
        let points = [0, 1, 2].map(|slot| packed::OutPoint::new(pool.state.tx_hash(), slot));
        Ok(Self { pool, points, balances, ticks, wallets: [first, second], positions: Vec::new() })
    }

    fn mint(&mut self, node: &mut Backend, programs: &Programs, opening: Opening, label: &str) -> Result<()> {
        let wallet = &mut self.wallets[opening.owner];
        let owner = node.owner(wallet.key);
        let position = PositionOpening {
            pool: script_hash(&self.pool.identity),
            owner: script_hash(&owner),
            boundaries: opening.bounds,
            liquidity: 0,
        };
        let funding = prepare_funding(
            self.pool.key.spacing,
            self.balances,
            &self.ticks,
            PositionFunding { opening: position, account: FeeAccount::default() },
            FundingChange::Add,
            opening.liquidity,
        )
        .context("generated range mint quote")?;
        let next = PoolBalances { revision: self.balances.revision + 1, ..funding.balances };
        let script = position.script(programs.position.script(&[]).code_hash(), &self.points[0]);
        let data = programs.position.data("PositionState", &funding.position.opening.fields_with_fees(funding.position.account))?;
        let mut outputs = pool_cells(programs, &self.pool, next)?;
        outputs.push(cell(owner, Some(script.clone()), data));
        let wallet_assets = [wallet.a.clone(), wallet.b.clone()];
        for (index, asset) in wallet_assets.iter().enumerate() {
            let change = value(node, asset)?.checked_sub(funding.principal[index]).context("range mint wallet funding")?;
            outputs.push(token_cell(&programs.asset, node, &self.pool.key.assets[index], wallet.key, change)?);
        }
        let mut inputs = self.points.to_vec();
        inputs.extend(wallet_assets);
        inputs.push(wallet.funding()?);
        let proof = funding.update.position_funding_proof();
        let proof = if self.positions.is_empty() { &[][..] } else { &proof };
        let outputs = multiple_positions::position_transaction(
            node,
            programs,
            wallet,
            &inputs,
            outputs,
            proof,
            (range_recipe::PositionOperation::Open, label, 4608, 1536),
        )?;
        let position = Position { owner: opening.owner, script, point: outputs[3].clone(), funding: funding.position };
        self.positions.push(position);
        self.ticks = self.ticks.clone().apply_range_update(&funding.update).context("generated range mint tick update")?;
        self.balances = next;
        self.points = points(&outputs, 0);
        [wallet.a, wallet.b] = points(&outputs, 4);
        Ok(())
    }

    fn swap(&mut self, node: &mut Backend, programs: &Programs, swap: Swap, expected: &Value, label: &str) -> Result<()> {
        let position = &mut self.positions[swap.position];
        let wallet = &mut self.wallets[position.owner];
        let funding = [wallet.a.clone(), wallet.b.clone()];
        let plan = RangeSwapPlan {
            position: position.funding,
            owner: position.funding.opening.owner,
            opening_wallet: [value(node, &funding[0])?, value(node, &funding[1])?],
            withdraw: swap.withdraw,
            swap: swap.request(),
            deposit: swap.deposit,
        };
        let execution =
            prepare_range_swap(script_hash(&self.pool.identity), self.pool.key.spacing, self.balances, self.ticks.clone(), plan)
                .context("generated mixed settlement quote")?;
        let mut root = execution.withdrawal.as_ref().map_or(self.balances.root, |step| step.balances.root);
        let crossings = execution
            .swap_tape
            .chunks_exact(STEP_BYTES)
            .filter_map(|step| {
                let next = step[STEP_BYTES - 32..].try_into().expect("fixed tick proof root");
                (std::mem::replace(&mut root, next) != next)
                    .then(|| u64::from_le_bytes(step[..8].try_into().expect("fixed tick proof index")))
            })
            .collect::<Vec<_>>();
        let effect = json!({
            "gross":execution.swap_amounts[0].to_string(),"receive":execution.swap_amounts[1].to_string(),"crossings":crossings,
            "withdrawal":strings(execution.withdrawal.as_ref().map_or([0; 2], |step| step.principal)),
            "deposit":strings(execution.deposit.principal),
        });
        ensure!(&effect == expected, "generated mixed settlement amounts or authenticated crossings differ from oracle: {effect}");
        let custody = [self.points[0].clone(), self.points[1].clone(), self.points[2].clone(), position.point.clone()];
        let spend = RangeSpend { custody: &custody, funding, script: &position.script, plan, execution: &execution };
        let (outputs, wallet_index) = range_settlement::commit(node, programs, &self.pool, wallet, spend, label, BUDGET)?;
        [wallet.a, wallet.b] = points(&outputs, wallet_index);
        self.points = points(&outputs, 0);
        self.ticks = execution.index;
        self.balances = execution.deposit.balances;
        position.point = outputs[3].clone();
        position.funding = execution.deposit.position;
        Ok(())
    }

    fn donate(&mut self, node: &mut Backend, programs: &Programs, amounts: [u64; 2], label: &str) -> Result<()> {
        let wallet = &mut self.wallets[0];
        let quote = quote_donation(self.balances.growth, self.balances.liquidity, amounts).context("generated donation quote")?;
        ensure!(quote.idle_surplus == [0; 2], "donation should accrue to the active ranges");
        let next = PoolBalances {
            growth: quote.growth,
            position_fees: std::array::from_fn(|i| self.balances.position_fees[i] + u128::from(quote.position_inventory[i])),
            revision: self.balances.revision + 1,
            ..self.balances
        };
        let mut outputs = pool_cells(programs, &self.pool, next)?;
        for (asset, point) in [&wallet.a, &wallet.b].into_iter().enumerate() {
            let change = value(node, point)?.checked_sub(u128::from(amounts[asset])).context("generated donor wallet balance")?;
            outputs.push(token_cell(&programs.asset, node, &self.pool.key.assets[asset], wallet.key, change)?);
        }
        let mut inputs = self.points.to_vec();
        inputs.extend([wallet.a.clone(), wallet.b.clone(), wallet.funding()?]);
        let candidate = range_recipe::donation(node, programs, wallet.key, &inputs, &outputs)?;
        outputs.push(cell(node.owner(wallet.key), None, vec![]));
        let reference = node.build(&inputs, outputs, 5, vec![programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?])?;
        let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 4096, witness_bytes: 512 };
        let outputs = range_recipe::submit(node, programs, candidate, &reference, label, budget)?;
        self.points = points(&outputs, 0);
        [wallet.a, wallet.b] = points(&outputs, 3);
        self.balances = next;
        Ok(())
    }

    fn collect(&mut self, node: &mut Backend, programs: &Programs, index: usize, expected: &Value, label: &str) -> Result<()> {
        let position = &mut self.positions[index];
        let wallet = &mut self.wallets[position.owner];
        let quote = quote_position_fees(node, programs, &self.pool, &position.script)?;
        let points_before = quote.predecessors.each_ref().map(|cell| cell.out_point.clone());
        ensure!(
            points_before[..3] == self.points && points_before[3] == position.point && quote.balances == self.balances,
            "generated position collection selected a stale predecessor"
        );
        let paid = quote.accrued.owed;
        ensure!(paid != [0; 2] && json!(strings(paid)) == expected["paid"], "generated Position fee payout differs");
        let settlement = quote.collection(paid)?;
        let mut outputs = pool_cells(programs, &self.pool, settlement.pool)?;
        let data = programs.position.data("PositionState", &quote.position.fields_with_fees(settlement.account))?;
        outputs.push((quote.predecessors[3].output.clone(), data.into()));
        for (asset, payout) in paid.into_iter().enumerate() {
            outputs.push(if payout == 0 {
                cell(node.owner(wallet.key), None, vec![])
            } else {
                token_cell(&programs.asset, node, &self.pool.key.assets[asset], wallet.key, payout)?
            });
        }
        let mut inputs = points_before.to_vec();
        inputs.push(wallet.funding()?);
        let outputs = multiple_positions::position_transaction(
            node,
            programs,
            wallet,
            &inputs,
            outputs,
            &quote.proof,
            (range_recipe::PositionOperation::Collect, label, 4352, 1280),
        )?;
        self.points = points(&outputs, 0);
        self.balances = settlement.pool;
        position.point = outputs[3].clone();
        position.funding.account = settlement.account;
        Ok(())
    }

    fn observe(&self, node: &mut Backend, programs: &Programs) -> Result<Value> {
        for (point, expected) in self.points.iter().zip(pool_cells(programs, &self.pool, self.balances)?) {
            ensure!(node.refresh(point)? == expected, "confirmed pool state or reserve differs from the quoted Cell");
        }
        let mut positions = Vec::new();
        for position in &self.positions {
            let (output, data) = node.refresh(&position.point)?;
            let observed =
                PositionCell::read(&programs.position.metadata, &output, &data, &position.script, script_hash(&self.pool.identity))
                    .context("invalid signed Position data")?;
            let (opening, account) = observed.fee_state().context("invalid signed Position account")?;
            ensure!(
                output.lock() == node.owner(self.wallets[position.owner].key)
                    && opening.boundaries == position.funding.opening.boundaries
                    && opening.liquidity == position.funding.opening.liquidity
                    && account == position.funding.account,
                "signed Position differs from the quoted account"
            );
            let [lower, upper] = opening.boundaries;
            let range = TickRange::new(lower, upper, self.pool.key.spacing).context("invalid signed Position bounds")?;
            let ticks = [lower, upper].map(|tick| {
                self.ticks
                    .initialized()
                    .find(|(index, _)| *index == tick)
                    .map(|(_, state)| state)
                    .with_context(|| format!("missing Position boundary {tick}"))
            });
            let [lower, upper] = ticks;
            let growth = self.balances.growth;
            let inside = range
                .inside_growth(self.balances.tick, growth, lower?.growth_outside, upper?.growth_outside)
                .context("invalid signed Position growth")?;
            let claimable = account.accrue(opening.liquidity, inside, growth).context("invalid signed Position accrual")?.owed;
            positions.push(json!({
                "liquidity":opening.liquidity.to_string(),"checkpoint":strings(account.checkpoint),"owed":strings(account.owed),
                "fraction":account.fraction.map(|number| number.to_string()),"claimable":strings(claimable),
            }));
        }
        let wallets = self.wallets.each_ref().map(|wallet| {
            let owner = node.owner(wallet.key);
            self.pool.key.assets.each_ref().map(|asset| {
                node.live
                    .values()
                    .filter(|(out, data)| out.lock() == owner && out.type_().to_opt().as_ref() == Some(asset) && data.len() == 16)
                    .map(|(_, data)| u128::from_le_bytes(data.as_ref().try_into().expect("fixed fungible amount")))
                    .sum::<u128>()
            })
        });
        let state = self.balances;
        ensure!(
            (0..2).all(|asset| wallets[0][asset] + wallets[1][asset] + state.principal[asset] + state.position_fees[asset] == STOCK),
            "node range campaign did not conserve its two issued assets"
        );
        let ticks = self
            .ticks
            .initialized()
            .map(|(index, leaf)| {
                json!({
                    "tick":index,"gross":leaf.gross.to_string(),"net":leaf.net.to_string(),"outside":strings(leaf.growth_outside),
                })
            })
            .collect::<Vec<_>>();
        Ok(json!({
            "price":state.price.to_string(),"liquidity":state.liquidity.to_string(),"tick":state.tick,"revision":state.revision,
            "principal":strings(state.principal),"inventory":strings(state.position_fees),"growth":strings(state.growth),
            "wallets":wallets.map(strings),"positions":positions,"ticks":ticks,
        }))
    }
}

pub(crate) fn run(node: &mut Backend, programs: &Programs, root: &Path, seed: u64) -> Result<Value> {
    let plan = plan::plan(seed);
    let reference = plan::independent(root, &plan)?;
    let mut campaign = Campaign::open(node, programs)?;
    for (index, opening) in plan.openings.into_iter().enumerate() {
        campaign.mint(node, programs, opening, &format!("range-campaign-mint-{index}"))?;
    }
    let opening = campaign.observe(node, programs)?;
    ensure!(opening == reference["opening"], "generated range opening differs from the independent model: {opening}");
    node.records.push(json!({"case":"range-campaign-opening","status":"matched","plan":plan,"accounts":opening}));
    let postings = reference["postings"].as_array().context("missing independent range history")?;
    ensure!(postings.len() == plan.commands.len(), "incomplete independent range history");
    for (index, (command, posting)) in plan.commands.iter().zip(postings).enumerate() {
        let label = format!("range-campaign-step-{index:02}");
        match *command {
            Command::Swap(swap) => campaign.swap(node, programs, swap, &posting["effect"], &label),
            Command::Donate { amounts } => campaign.donate(node, programs, amounts, &label),
            Command::Collect { position } => campaign.collect(node, programs, position, &posting["effect"], &label),
        }
        .with_context(|| label.clone())?;
        let observed = campaign.observe(node, programs)?;
        ensure!(observed == posting["accounts"], "{label} differs from independent range balances: {observed}");
        node.records.push(json!({
            "case":"range-campaign-posting","status":"matched","signed_case":label,
            "command":command,"effect":posting["effect"],"accounts":observed,
        }));
    }
    let tip = current_tip(node)?;
    let snapshot = observe_ticks(node, programs, &campaign.pool, tip, TickRead::Cold)?;
    ensure!(
        snapshot.state == campaign.points[0]
            && snapshot.balances == campaign.balances
            && snapshot.index.initialized().eq(campaign.ticks.initialized()),
        "replay from committed CKB blocks differs from final generated range state"
    );
    Ok(json!({"seed":seed,"operations":plan.commands.len(),"verified_tick_history":true}))
}
