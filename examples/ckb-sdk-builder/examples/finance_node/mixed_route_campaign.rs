//! Differential mixed-route histories using confirmed pool and wallet Cells.

use super::*;
use serde::Deserialize;
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub(crate) const ORACLE: &str = include_str!("../../../../tests/support/finance_mixed_route_campaign.mjs");
const SECOND_STOCK: u128 = 20_000;

#[derive(Clone, Copy, Deserialize)]
struct Order {
    signer: usize,
    reverse: bool,
    exact_input: bool,
    amount: u64,
    limit: u64,
}

impl Order {
    fn trade(self, label: &str) -> TradeCase<'_> {
        let endpoints = if self.reverse { [2, 0] } else { [0, 2] };
        let trade = if self.exact_input {
            Trade::ExactInput { gross: self.amount, minimum_output: self.limit }
        } else {
            Trade::ExactOutput { output: self.amount, maximum_input: self.limit }
        };
        TradeCase { endpoints, trade, label }
    }
}

fn reference(entry: &Path, input: &Value) -> Result<Value> {
    let mut process = Command::new("node").arg(entry).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut stdin = process.stdin.take().context("missing mixed route model input")?;
    stdin.write_all(&serde_json::to_vec(input)?)?;
    drop(stdin);
    let output = process.wait_with_output()?;
    ensure!(output.status.success(), "mixed route model: {}", String::from_utf8_lossy(&output.stderr));
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn fund_peer(
    node: &mut Backend,
    programs: &Deployments<'_>,
    wallet: &mut Wallet,
    book: &mut Holdings,
    peer: &Wallet,
) -> Result<Holdings> {
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();
    for (slot, points) in book.points.iter().enumerate() {
        let [point] = points.as_slice() else { anyhow::bail!("campaign owner funding must start from one Cell per asset") };
        let opening = book.amount_at(node, wallet.key, slot, point)?;
        let rest = opening.checked_sub(SECOND_STOCK).context("insufficient peer funding")?;
        inputs.push(point.clone());
        for (owner, amount) in [(wallet.key, rest), (peer.key, SECOND_STOCK)] {
            outputs.push(token_cell(&programs.fixed.asset, node, &book.scripts[slot], owner, amount)?);
        }
    }
    inputs.push(wallet.funding()?);
    outputs.push(cell(node.owner(wallet.key), None, vec![]));
    let tx = node.build(&inputs, outputs, 6, vec![])?;
    let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 4096, witness_bytes: 1024 };
    let points = bundle::submit_checked_with_budget(node, &programs.all(), &tx, "route-campaign-fund-second-holder", &budget)?;
    book.points = std::array::from_fn(|side| vec![points[2 * side].clone()]);
    Ok(Holdings { scripts: book.scripts.clone(), points: std::array::from_fn(|side| vec![points[2 * side + 1].clone()]) })
}

fn snapshot(
    node: &mut Backend,
    programs: &Deployments<'_>,
    pools: &mut Pools,
    traders: &[(Wallet, Holdings); 2],
    middle: usize,
) -> Result<Value> {
    let market = pool_discovery::observe(node, programs.fixed, &mut pools.fixed)?;
    let tip = BlockRef { hash: market.origin.tip, height: market.origin.height };
    let fixed = pools
        .fixed
        .iter()
        .map(|pool| {
            json!({"reserves":[pool.state.reserve_a.to_string(),pool.state.reserve_b.to_string()],
            "lp_supply":pool.state.total_lp.to_string(),"fee_bps":pool.state.fee_bps,"revision":pool.revision})
        })
        .collect::<Vec<_>>();
    let mut range = Vec::new();
    for pool in &pools.range {
        let state = observe_cached_ticks(node, programs.range, pool, tip)?.snapshot.balances;
        range.push(json!({"price":state.price.to_string(),"tick":state.tick,"liquidity":state.liquidity,
            "principal":state.principal.map(|value|value.to_string()),"fee_inventory":state.position_fees.map(|value|value.to_string()),
            "fee_growth":state.growth.map(|value|value.to_string()),"surplus":state.surplus.map(|value|value.to_string()),
            "revision":state.revision}));
    }
    let wallets = traders
        .iter()
        .map(|(wallet, book)| Ok(book.values(node, wallet.key)?.map(|amount| amount.to_string())))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"middle":middle,"fixed":fixed,"range":range,"wallets":wallets}))
}

fn inspect_routes(
    pools: &Pools,
    report: &Value,
    command: Order,
    owners: &[String; 2],
    (entry, state, raw_command): (&Path, &Value, &Value),
) -> Result<Value> {
    let paths = report["paths"].as_array().context("missing generated split paths")?;
    let mut allocations = Vec::new();
    for path in paths {
        let legs = path["legs"].as_array().context("missing generated route legs")?;
        ensure!(legs.len() == 2 && path["crossings"].as_array().is_some_and(Vec::is_empty), "unexpected route scope");
        let [fixed, range] = [usize::from(command.reverse), usize::from(!command.reverse)];
        let fixed_index = pools
            .fixed
            .iter()
            .position(|pool| legs[fixed]["pool"] == prefixed(&script_hash(&pool.identity)))
            .context("unknown constant-product route pool")?;
        let range_index = pools
            .range
            .iter()
            .position(|pool| legs[range]["pool"] == prefixed(&script_hash(&pool.identity)))
            .context("unknown concentrated route pool")?;
        let share = if command.exact_input { &legs[0]["amounts"][0] } else { &legs[1]["amounts"][1] };
        allocations.push(json!({"fixed":fixed_index,"range":range_index,"share":share}));
    }
    let result = reference(entry, &json!({"state":state,"command":raw_command,"allocations":allocations}))?;
    ensure!(
        result["amounts"] == report["amounts"]
            && result["intermediate"] == report["intermediate_required"]
            && report["wallet_before"] == state["wallets"][command.signer]
            && report["wallet_after"] == result["state"]["wallets"][command.signer]
            && report["search"]["examined"] == 2 * (command.amount - 1)
            && report["search"]["sampled_partitions"] == false
            && report["search"]["budget_exhausted"] == false
            && report["search"]["path_discovery_truncated"] == false,
        "generated route aggregate, holder balance or exhaustive search differs from the reference"
    );
    for (actual, expected) in paths.iter().zip(result["paths"].as_array().context("missing model route paths")?) {
        let legs = [&actual["legs"][0]["amounts"], &actual["legs"][1]["amounts"]];
        ensure!(
            expected["legs"] == json!(legs)
                && actual["constant_product_successor"] == expected["fixed_after"]
                && actual["concentrated_successor"] == expected["range_after"],
            "committed leg differs from the independent integer model"
        );
    }
    Ok(json!({"holder":owners[command.signer], "model":result}))
}

pub(super) fn run(
    node: &mut Backend,
    programs: &Deployments<'_>,
    pools: &mut Pools,
    (mut first, mut book, mut peer): (Wallet, Holdings, Wallet),
    (root, seed, middle): (&Path, u64, usize),
) -> Result<()> {
    let support = root.join("tests/support");
    let entry = support.join("finance_mixed_route_campaign.mjs");
    ensure!(
        fs::read(&entry)? == ORACLE.as_bytes()
            && fs::read(support.join("finance_concentrated_reference_math.mjs"))?
                == crate::concentrated_campaign::REFERENCE_MATH.as_bytes(),
        "mixed route model source differs from the application"
    );
    let plan = reference(&entry, &json!({"seed":seed.to_string(),"middle":middle}))?;
    let commands = plan["commands"].as_array().context("missing generated route plan")?;
    ensure!(commands.len() == 8, "unexpected number of mixed route commands");
    let setup = commands.iter().cloned().map(serde_json::from_value::<Order>).collect::<std::result::Result<Vec<_>, _>>()?;
    let mut peer_book = fund_peer(node, programs, &mut first, &mut book, &peer)?;
    split_funding(node, programs, &mut first, &mut book)?;
    split_funding(node, programs, &mut peer, &mut peer_book)?;
    programs.select_route_dependencies(node)?;

    let mut traders = [(first, book), (peer, peer_book)];
    let mut state = snapshot(node, programs, pools, &traders, middle)?;
    ensure!(state == plan["state"], "mixed route opening differs from the independent ledger: {state}");
    let owners = traders.each_ref().map(|(wallet, _)| prefixed(&script_hash(&node.owner(wallet.key))));
    let assets = traders[0].1.scripts.each_ref().map(|asset| prefixed(&script_hash(asset)));
    let fixed = pools.fixed.iter().map(|pool| prefixed(&script_hash(&pool.identity))).collect::<Vec<_>>();
    let range = pools.range.iter().map(|pool| prefixed(&script_hash(&pool.identity))).collect::<Vec<_>>();
    node.records
        .push(json!({"case":"route-campaign-opening","status":"matched","seed":seed.to_string(),"commands":commands,"state":state,
        "owners":owners,"assets":assets,"fixed":fixed,"range":range}));

    let pending = {
        let retry = setup[1];
        ensure!(retry.signer != setup[0].signer && !retry.exact_input, "retry must preserve a distinct holder's exact-output intent");
        let (wallet, book) = &traders[retry.signer];
        let (_, _, quote) = observe_quote(node, programs, pools, book, retry.trade("route-campaign-trade-01"), true)?;
        let tx = materialize(node, programs, pools, wallet, book, &quote)?.transaction;
        let prepared = bundle::prepare(&node.run_dir.join("artifacts"), &programs.all(), node, &tx)?;
        ensure!(
            observe_freshness(&node.rpc, quote.origin, &prepared.observed_inputs)? == QuoteFreshness::Current,
            "original quote was never current"
        );
        (quote, prepared)
    };
    for (index, command) in setup.into_iter().enumerate() {
        let case = format!("route-campaign-trade-{index:02}");
        let (wallet, book) = &mut traders[command.signer];
        step(node, programs, pools, wallet, book, command.trade(&case), true).with_context(|| case.clone())?;
        let record = node.records.last().context("missing generated route commitment")?;
        ensure!(record["case"] == case, "mixed route commitment has a different case name");
        let posting = inspect_routes(pools, &record["mixed_split_route"], command, &owners, (&entry, &state, &commands[index]))?;
        state = snapshot(node, programs, pools, &traders, middle)?;
        ensure!(state == posting["model"]["state"], "confirmed route state differs from the reference at {case}: {state}");
        node.records.push(json!({"case":"route-campaign-posting","status":"matched","signed_case":case,
            "command":commands[index],"posting":posting}));

        if index == 0 {
            let (quote, prepared) = &pending;
            let QuoteFreshness::TipChanged(tip) = observe_freshness(&node.rpc, quote.origin, &prepared.observed_inputs)? else {
                anyhow::bail!("competing route did not invalidate the original quote")
            };
            let hash = prefixed(prepared.transaction.hash().as_slice());
            let status = node.node.rpc("get_transaction", vec![json!(hash)])?;
            ensure!(status.is_null() || status["tx_status"]["status"] == "unknown", "abandoned route was submitted");
            ensure!(
                quote.branches.iter().flat_map(|path| &path.legs).all(|leg| !node.live.contains_key(&leg.predecessor)),
                "competing route left an original pool predecessor live"
            );
            node.records.push(json!({"case":"route-campaign-stale","status":"matched","original_hash":hash,
                "old_amounts":quote.amounts,"old_predecessors":quote.branches.iter().flat_map(|path| &path.legs)
                    .map(|leg|prefixed(leg.predecessor.as_slice())).collect::<Vec<_>>(),
                "earlier_height":quote.origin.height,"later_height":tip.height,"original_signed":false,"original_submitted":false}));
        }
    }
    node.records.push(json!({"case":"route-campaign-closing","status":"matched","state":state}));
    Ok(())
}
