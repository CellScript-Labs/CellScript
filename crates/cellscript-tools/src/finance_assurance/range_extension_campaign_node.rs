//! Replay the generated mixed extension history from signed node transactions.

use super::*;
use crate::crypto::ckb_blake2b256;
use crate::finance_assurance::solvency::range_campaign::{field_pair, position_account, tick_price, tick_root, wide};

const PAIRS: usize = 8;
const CLAIM_STOCK: u128 = 4000;
const LIMITS: [u64; 3] = [12_000_000, 12_288, 8192];
const METRICS: [&str; 3] = ["cycles", "transaction_bytes", "witness_bytes"];
const SEED_HOLDER: &str = "range-extension-seed-claim-holder";
const OPENING: &str = "range-extension-campaign-opening";
const POSTING: &str = "range-extension-campaign-posting";
const CLOSING: &str = "range-extension-campaign-closing";

fn integer(value: &Value) -> Result<u64> {
    value.as_u64().context("missing campaign integer")
}

fn check_orders(command: &Value, signed_case: &Value) -> Result<[Vec<u64>; 2]> {
    let tx = signed(signed_case)?;
    let receipt = tx.raw().outputs_data().get(7).context("missing mixed receipt")?.raw_data();
    let proof = tape(&tx, 19)?;
    let count = usize::try_from(word(&proof, 0)?)?;
    let (first, second) = proof[HEADER..].split_at(count * STEP);
    let before = resolved_inputs(signed_case, &tx.raw())?;
    let pool = &before.get(3).context("missing predecessor pool")?.1;
    let mut root = pool.get(240..272).context("missing predecessor tick root")?;
    let mut crossings = [Vec::new(), Vec::new()];
    let claim_order = integer(&command["claim_order"])?;
    for (index, (fields, offset, steps)) in [(&receipt[..], 64, first), (&proof[..], 16, second)].into_iter().enumerate() {
        let order = &command["orders"][index];
        let left = order["left"].as_bool().context("missing order direction")?;
        let exact = order["exact_input"].as_bool().context("missing order amount mode")?;
        let adjustment = match order["adjustment"].as_str() {
            Some("charge") => 1,
            Some("rebate") => 2,
            _ => anyhow::bail!("unknown generated extension adjustment"),
        };
        let mode = u64::from(!left) + 2 * u64::from(!exact) + if index == 0 { 64 + 4 * u64::from(claim_order == 0) } else { 0 };
        let adjustment_at = 160 + 32 * index;
        ensure!(
            word(fields, offset)? == mode
                && word(fields, offset + 8)? == integer(&order["amount"])?
                && word(fields, offset + 16)? == integer(&order["cap"])?
                && u128::from(word(fields, offset + 24)?) == tick_price(integer(&order["limit"])?)?
                && word(&proof, adjustment_at)? == adjustment
                && word(&proof, adjustment_at + 8)? == integer(&order["value"])?
                && word(&proof, adjustment_at + 16)? == 200,
            "generated command differs from signed order intent"
        );
        for step in steps.chunks_exact(STEP) {
            let after = &step[STEP - 32..];
            if after != root {
                crossings[index].push(word(step, 0)?);
            }
            root = after;
        }
        ensure!(crossings[index] == [4156], "order did not cross the shared Position boundary");
    }
    Ok(crossings)
}

struct Scope {
    assets: [String; 2],
    pool: packed::Byte32,
    wallets: [String; 4],
    claims: [String; 2],
    positions: [(String, Vec<u8>); 2],
}

impl Scope {
    fn check(&self, case: &Value, slot: usize, sheet: &Value, vault: [u128; 2], observed: &Value) -> Result<()> {
        let tx = signed(case)?.raw();
        let state = tx.outputs_data().get(slot).context("missing generated pool account")?.raw_data();
        let ty = tx.outputs().get(slot).and_then(|cell| cell.type_().to_opt()).context("missing generated pool Type")?;
        ensure!(state.len() == 504 && ty.calc_script_hash() == self.pool, "wrong generated pool identity or account layout");
        ensure!(self.assets.iter().all(|asset| sheet["assets"][asset] == 1_000_000), "incorrect enforced asset supply");
        let wallet = |owner: &str| -> Result<[u64; 2]> {
            let amount = |asset: &str| {
                let entry = &sheet["wallet_assets"][asset][owner];
                if entry.is_null() {
                    Ok(0)
                } else {
                    integer(entry)
                }
            };
            Ok([amount(&self.assets[0])?, amount(&self.assets[1])?])
        };
        let rows = observed["ticks"].as_array().context("missing campaign tick accounts")?;
        let leaves = [(4036, 7000, 7000), (4156, 11000, -3000), (4216, 4000, -4000)];
        ensure!(rows.len() == leaves.len(), "incomplete campaign tick index");
        let mut ticks = Vec::new();
        for (row, (tick, gross, net)) in rows.iter().zip(leaves) {
            ensure!(row["tick"] == tick, "unexpected campaign tick index");
            ticks.push(json!({"tick":tick,"gross":gross.to_string(),"net":net.to_string(),"outside":row["outside"]}));
        }
        let (root, ticks) = tick_root(self.pool.as_slice(), &json!(ticks))?;
        ensure!(root == state[240..272], "tick growth does not reconstruct the signed pool root");
        let current = word(&state, 216)?;
        let growth = field_pair(&state, 432)?;
        let mut claimable = Vec::new();
        for (index, (identity, data)) in self.positions.iter().enumerate() {
            let bounds = [[4036, 4156], [4156, 4216]][index];
            let shares = [7000, 4000][index];
            let live = &sheet["positions"][identity];
            ensure!(
                data.len() == 176
                    && data[..32] == *self.pool.as_slice()
                    && [word(data, 64)?, word(data, 72)?] == bounds
                    && wide(data, 80)? == shares
                    && live["owner_lock_hash"] == self.wallets[0]
                    && live["range"] == json!(bounds)
                    && live["liquidity"] == json!(shares)
                    && live["crystallized_fees"] == json!(field_pair(data, 128)?),
                "unexpected signed Position scope"
            );
            let account = position_account(data, bounds, current, growth, &ticks)?;
            let amount = |asset: usize| -> Result<u64> {
                Ok(account["claimable"][asset].as_str().context("missing Position entitlement")?.parse()?)
            };
            claimable.push([amount(0)?, amount(1)?]);
        }
        let lp = field_pair(&state, 304)?;
        for asset in 0..2 {
            ensure!(u128::from(claimable[0][asset] + claimable[1][asset]) <= lp[asset], "unbacked Position entitlement");
        }
        let backing = |asset: usize| -> Result<u64> {
            let claim = &sheet["claim_vaults"][&self.claims[asset]];
            ensure!(claim["asset_type_hash"] == self.assets[asset], "wrong campaign Claim backing asset");
            integer(&claim["supply"])
        };
        let expected = json!({
            "price":wide(&state,200)?.to_string(),"tick":current,"revision":word(&state,496)?,"liquidity":wide(&state,224)?,
            "principal":field_pair(&state,272)?,"lp":lp,"protocol":field_pair(&state,336)?,"growth":growth.map(|v| v.to_string()),
            "orders_wallet":wallet(&self.wallets[0])?,"claim_holder":wallet(&self.wallets[1])?,
            "authority":wallet(&self.wallets[2])?,"beneficiary":wallet(&self.wallets[3])?,
            "backing":[backing(0)?,backing(1)?],"extension":vault,"claimable":claimable,"ticks":rows,
        });
        ensure!(observed == &expected, "generated extension accounts differ from signed Cells");
        Ok(())
    }
}

pub(in crate::finance_assurance) fn check(report: &Value, steps: &[Value]) -> Result<Value> {
    let records = report["cases"].as_array().context("missing extension campaign records")?;
    let opening_at = records.iter().position(|case| case["case"] == OPENING).context("missing extension campaign opening")?;
    let (setup, history) = records.split_at(opening_at);
    let mut cases = BTreeMap::new();
    for case in setup
        .iter()
        .filter(|case| case["status"] == "node-committed")
        .chain(history.iter().filter(|case| case["status"] == "node-committed" && case["case"] != POLICY_UPDATE))
    {
        let name = case["case"].as_str().context("missing signed campaign case")?;
        ensure!(cases.insert(name, case).is_none(), "duplicate signed campaign case {name}");
    }
    let committed = |name: &str| cases.get(name).copied().with_context(|| format!("missing signed campaign commitment {name}"));
    let step = |name: &str| steps.iter().find(|step| step["case"] == name).with_context(|| format!("missing ledger entry {name}"));
    let observation = |case: &Value, name: &str| {
        ensure!(case["case"] == name && case["status"] == "matched", "missing matched campaign observation {name}");
        Ok(())
    };
    let opening = &history[0];
    observation(opening, OPENING)?;
    let plan = opening["plan"].as_array().context("missing generated extension plan")?;
    let seed = opening["seed"].as_str().context("missing generating seed")?;
    ensure!(
        plan.len() == PAIRS && seed.parse::<u64>().is_ok() && report["concentrated_pools"]["seed"] == seed,
        "invalid extension campaign plan"
    );
    let codes = &report["protocol_elf_hashes"];
    let quote = QuoteDeployments::from_reports(&cases, codes)?;
    ensure!(
        quote.child.is_some() == (report["selected_lane"] == "extension-campaign-child"),
        "wrong extension deployment architecture"
    );
    let fee_code = &codes["concentrated-fee-policy"];
    let mut live_policy = policy(committed(POLICY_OPEN)?, None, fee_code, true)?;
    let genesis = committed(GENESIS)?;
    let mut extension = extension::Ledger::open(genesis, &live_policy, codes)?;
    let prefund = committed(PREFUND)?;
    extension.manage(prefund, committed("range-extension-seed-wallet")?, [1, 3], [20; 2])?;
    let origins = [committed("range-extension-open-claim-a")?, committed("range-extension-open-claim-b")?];
    let mut claims = claims::Ledger::open(origins, genesis, &live_policy, codes, true)?;
    let seeded = committed(SEED_HOLDER)?;
    let seeded_tx = signed(seeded)?.raw();
    let holder = seeded_tx.outputs().get(1).context("missing Claim holder Lock")?.lock();
    let claim_funding = ["range-extension-fund-claim-a", "range-extension-fund-claim-b"];
    let mut claim_ids = Vec::new();
    for (asset, origin) in origins.into_iter().enumerate() {
        let raw = signed(origin)?.raw();
        let input = raw.inputs().get(0).context("missing Claim funding predecessor")?;
        ensure!(
            input.previous_output() == packed::OutPoint::new(seeded_tx.calc_tx_hash(), 1 + 2 * u32::try_from(asset)?),
            "ClaimVault did not originate from the signed holder funding"
        );
        let ty = raw.outputs().get(0).and_then(|cell| cell.type_().to_opt()).context("missing ClaimVault identity")?;
        claim_ids.push(hex0x(ty.calc_script_hash().as_slice()));
        claims.fund_extension(committed(claim_funding[asset])?, asset, CLAIM_STOCK, origin)?;
    }
    let adjacent = committed("range-fee-adjacent-position")?;
    let position_cases = [committed("range-fee-open-position")?, adjacent];
    let position = |case: &Value| -> Result<_> {
        let raw = signed(case)?.raw();
        let cell = raw.outputs().get(3).context("missing campaign Position")?;
        let owner = cell.lock();
        ensure!(owner == seeded_tx.outputs().get(0).context("missing trader wallet")?.lock(), "wrong campaign Position owner");
        let ty = cell.type_().to_opt().context("missing campaign Position Type")?;
        let data = raw.outputs_data().get(3).context("missing campaign Position data")?.raw_data().to_vec();
        Ok((hex0x(ty.calc_script_hash().as_slice()), data))
    };
    let authority = signed(prefund)?.raw().outputs().get(3).context("missing authority wallet")?.lock();
    let trader = seeded_tx.outputs().get(0).context("missing trader wallet")?.lock();
    let treasury = live_policy.treasury.context("missing campaign treasury")?;
    let scope = Scope {
        assets: extension.assets.each_ref().map(|asset| hex0x(asset.calc_script_hash().as_slice())),
        pool: extension.pool.clone(),
        wallets: [
            hex0x(trader.calc_script_hash().as_slice()),
            hex0x(holder.calc_script_hash().as_slice()),
            hex0x(authority.calc_script_hash().as_slice()),
            hex0x(&treasury.beneficiary),
        ],
        claims: claim_ids.try_into().map_err(|_| anyhow::anyhow!("missing two campaign ClaimVaults"))?,
        positions: [position(position_cases[0])?, position(position_cases[1])?],
    };
    ensure!(scope.wallets.iter().collect::<std::collections::BTreeSet<_>>().len() == 4, "campaign shares signer identities");
    scope.check(adjacent, 0, &step(claim_funding[1])?["accounts"], extension.balance, &opening["accounts"])?;

    let mut previous_pool = (adjacent, 0);
    let mut previous_wallet = (seeded, [0, 2]);
    let mut history = history[1..].iter().filter(|record| record["status"] != "node-dry-run-rejected");
    let mut next = || history.next().context("incomplete signed extension campaign");
    let mut postings = Vec::new();
    for (index, command) in plan.iter().enumerate() {
        let rates = &command["update"];
        ensure!(rates.is_array() == matches!(index, 2 | 5), "unexpected policy update position");
        if rates.is_array() {
            let update = next()?;
            ensure!(
                update["case"] == POLICY_UPDATE && update["status"] == "node-committed",
                "policy update lacks a signed commitment"
            );
            live_policy = policy(update, Some(&live_policy), fee_code, true)?;
            ensure!(rates == &json!(live_policy.rates), "signed policy update differs from the generated plan");
        }
        let pair = next()?;
        let posted = next()?;
        let name = format!("range-extension-campaign-pair-{index:02}");
        ensure!(pair == committed(&name)?, "signed pair out of campaign order");
        observation(posted, POSTING)?;
        ensure!(posted["signed_case"] == name && posted["command"] == *command, "posting attributes a different signed order");
        let claim_order = usize::try_from(integer(&command["claim_order"])?)?;
        ensure!(claim_order < 2, "wrong generated Claim order");
        let crossings = check_orders(command, pair)?;
        let mut effect = mixed_trade(
            pair,
            previous_pool,
            previous_wallet,
            &live_policy,
            &mut extension,
            &mut claims,
            &posted["effect"],
            claim_order,
        )?;
        quote.check(pair, &live_policy, &effect, true)?;
        effect.as_object_mut().context("missing replayed effect")?.remove("tick_root");
        effect["after_first"] = pair["live_pair_quote"]["extension"]["after_first"].clone();
        effect["crossings"] = json!(crossings);
        ensure!(posted["effect"] == effect, "posting differs from signed mixed settlement");
        let ledger = step(&name)?;
        for (metric, limit) in METRICS.into_iter().zip(LIMITS) {
            ensure!(integer(&ledger[metric])? <= limit, "signed pair exceeded campaign {metric} limit");
        }
        scope.check(pair, 4, &ledger["accounts"], extension.balance, &posted["accounts"])?;
        postings.push(json!({"command":command,"effect":effect,"accounts":posted["accounts"],"cycles":ledger["cycles"],
            "transaction_bytes":ledger["transaction_bytes"],"witness_bytes":ledger["witness_bytes"]}));
        previous_pool = (pair, 4);
        previous_wallet = (pair, [8, 9]);
    }

    let withdrawal = committed(WITHDRAW)?;
    let final_collection = committed(FINAL_COLLECTION)?;
    ensure!(next()? == withdrawal && next()? == final_collection, "incorrect signed closure order");
    let withdrawn = extension.manage(withdrawal, prefund, [3, 4], [0; 2])?;
    let collected = collection(final_collection, previous_pool.0, &live_policy, None)?;
    let mut redeemed = Vec::new();
    let mut last = None;
    for asset in 0..2 {
        let name = format!("range-extension-campaign-redeem-{asset}");
        let redemption = committed(&name)?;
        ensure!(next()? == redemption, "incorrect signed redemption order");
        redeemed.push(claims.redeem_extension(redemption, asset, &holder)?["paid"].clone());
        last = Some(step(&name)?);
    }
    ensure!(claims.closed() && collected["closing"] == json!([0, 0]), "campaign has outstanding collected liabilities");
    let closing = next()?;
    observation(closing, CLOSING)?;
    ensure!(history.next().is_none(), "unexpected records after extension campaign closure");
    let accounts = &closing["closing"]["accounts"];
    scope.check(final_collection, 0, &last.context("missing final Claim ledger")?["accounts"], extension.balance, accounts)?;
    let terminal = json!({"withdrawn":withdrawn["opening"],"collected":collected["paid"],"redeemed":redeemed,"accounts":accounts});
    ensure!(terminal == closing["closing"], "signed extension closure differs from observation");
    let limits = METRICS.into_iter().zip(LIMITS).collect::<BTreeMap<_, _>>();
    Ok(json!({"seed":seed,"plan":plan,"opening":opening["accounts"],"postings":postings,"closing":terminal,
        "limits":limits,"reference_blake2b":report["application_compiled_source_hashes"]["tests/support/finance_extension_campaign.mjs"],
        "replay_blake2b":hex0x(&ckb_blake2b256(include_bytes!("range_extension_campaign_node.rs"))?)}))
}
