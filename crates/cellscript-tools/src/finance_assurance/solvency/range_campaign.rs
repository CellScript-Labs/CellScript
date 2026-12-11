//! Bind the generated range observations to signed Cells and compare both receipts.

use super::*;
use accounts::asset_amount;

pub(super) const RECIPE_SOURCE: &str = "finance_node/concentrated_range_recipe.rs";

const STOCK: u128 = 100_000;
const POSITIONS: usize = 4;
const OPERATIONS: usize = 34;
const SWAPS: usize = 24;
use super::super::ordered_settlement::STEP_BYTES;
const FUNDING_BYTES: usize = 1364;
const HEADER_BYTES: usize = 184;

#[derive(Default)]
pub(super) struct Campaign {
    owners: Option<[packed::Script; 2]>,
    assets: Option<[packed::Script; 2]>,
    pool: Option<packed::Script>,
    state: Option<packed::OutPoint>,
    position_types: Vec<packed::Script>,
    plan: Option<Value>,
    opening: Option<Value>,
    postings: Vec<Value>,
    pending: Option<Commit>,
}

struct Commit {
    name: String,
    transaction: packed::Transaction,
    before: Vec<Cell>,
}

impl Campaign {
    pub(super) fn committed(&mut self, name: &str, case: &Value, tx: &packed::Transaction, programs: &Programs) -> Result<()> {
        let raw = tx.raw();
        let successor = packed::OutPoint::new(raw.calc_tx_hash(), 0);
        if name.starts_with("range-campaign-mint-") || name.starts_with("range-campaign-step-") {
            let predecessor = raw.inputs().get(0).context("missing signed pool predecessor")?.previous_output();
            ensure!(
                self.state.as_ref() == Some(&predecessor) && self.pool.as_ref() == output(&raw, 0)?.0.type_().to_opt().as_ref(),
                "generated range transition did not continue its own signed pool"
            );
            self.state = Some(successor.clone());
        }
        match name {
            "range-campaign-fund-two-owners" => {
                ensure!(self.owners.is_none(), "repeated campaign funding");
                let first = raw.outputs().get(0).context("missing first wallet")?;
                let second = raw.outputs().get(2).context("missing second wallet")?;
                ensure!(first.lock() != second.lock(), "range wallets share a Lock");
                self.owners = Some([first.lock(), second.lock()]);
                let (a, b) = (first.type_().to_opt().context("missing first asset")?, role(&output(&raw, 1)?.0, programs, "asset")?);
                ensure!(a != b && a.calc_script_hash().as_slice() < b.calc_script_hash().as_slice(), "range assets are out of order");
                for (index, owner) in self.owners.as_ref().unwrap().iter().enumerate() {
                    for (side, asset) in [&a, &b].into_iter().enumerate() {
                        let cell = output(&raw, index * 2 + side)?;
                        ensure!(
                            cell.0.lock() == *owner
                                && role(&cell.0, programs, "asset")? == *asset
                                && asset_amount(&cell)? == STOCK / 2,
                            "signed opening wallet funding differs"
                        );
                    }
                }
                self.assets = Some([a, b]);
            }
            "range-campaign-genesis" => {
                ensure!(self.pool.is_none(), "repeated campaign genesis");
                self.pool = Some(role(&output(&raw, 0)?.0, programs, "concentrated-pool")?);
                self.state = Some(successor);
            }
            _ if name.starts_with("range-campaign-mint-") => {
                ensure!(
                    self.position_types.len() < POSITIONS && name == format!("range-campaign-mint-{}", self.position_types.len()),
                    "unexpected Position opening order"
                );
                self.position_types.push(role(&output(&raw, 3)?.0, programs, "concentrated-position")?);
            }
            _ if name.starts_with("range-campaign-step-") => {
                ensure!(self.pending.is_none(), "consecutive generated commitments lack a posting");
                self.pending = Some(Commit { name: name.to_owned(), transaction: tx.clone(), before: observed_inputs(&raw, case)? });
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn check_recipe(&self, name: &str, dev: &Value, arc: &Value, unified: bool) -> Result<()> {
        let actions = &dev["recipe"]["definition"]["actions"];
        let role = |action: &str, port: &str| json!({"action":action, "port":port});
        let wallet_requires = |action, port| {
            ensure!(actions["wallet"]["requires"] == json!([role(action, port)]), "{name}: exact wallet result is missing");
            Ok(())
        };
        if name.starts_with("range-campaign-mint-") {
            claim_swap_batch::compare_recipe(dev, arc, name, 2, 0)?;
            ensure!(actions["open-position"]["entry"]["location"] == "output", "missing opening Position output projection");
            return wallet_requires("open-position", "position");
        }
        if !name.starts_with("range-campaign-step-") {
            return Ok(());
        }
        let command = self
            .plan
            .as_ref()
            .and_then(|plan| plan["commands"].get(self.postings.len()))
            .context("range Recipe has no command at this posting")?;
        match command["kind"].as_str() {
            Some("swap") => {
                claim_swap_batch::compare_recipe(dev, arc, name, if unified { 3 } else { 4 }, 0)?;
                let swap = role("swap", "receipt");
                let mut reinvest = vec![swap.clone()];
                if !unified {
                    reinvest.push(role("fund-reinvestment", "receipt"));
                    ensure!(actions["fund-reinvestment"]["requires"] == json!([swap]), "missing required swap receipt");
                }
                ensure!(actions["reinvest"]["requires"] == json!(reinvest), "range reinvestment changed required receipts");
                let withdrawals = if number(&command["withdraw"])? == 0 { Vec::new() } else { vec![role("withdraw", "principal")] };
                ensure!(actions["swap"]["requires"] == json!(withdrawals), "range swap changed its withdrawal dependency");
                wallet_requires("reinvest", "position")
            }
            Some("donate") => {
                claim_swap_batch::compare_recipe(dev, arc, name, 1, 0)?;
                wallet_requires("pool", "state")
            }
            Some("collect") => {
                claim_swap_batch::compare_recipe(dev, arc, name, 2, 0)?;
                ensure!(actions["collect-position-fees"]["entry"]["location"] == "input", "missing predecessor Position projection");
                wallet_requires("collect-position-fees", "position")
            }
            _ => anyhow::bail!("unknown generated range Recipe command"),
        }
    }

    pub(super) fn observed(&mut self, case: &Value, live: &Live, step: &Value, programs: &Programs, unified: bool) -> Result<()> {
        let accounts = &case["accounts"];
        match case["case"].as_str() {
            Some("range-campaign-opening") => {
                ensure!(self.plan.is_none() && self.pending.is_none(), "repeated or misplaced range opening");
                let plan = &case["plan"];
                ensure!(
                    plan["seed"].as_u64().is_some()
                        && plan["openings"].as_array().is_some_and(|rows| rows.len() == POSITIONS)
                        && plan["commands"].as_array().is_some_and(|rows| rows.len() == OPERATIONS),
                    "missing complete generated range plan"
                );
                let owners = self.owners.as_ref().context("missing signed holder setup")?;
                ensure!(self.position_types.len() == POSITIONS, "missing signed Position openings");
                for (index, position) in self.position_types.iter().enumerate() {
                    let declared = &plan["openings"][index];
                    let cell = signed_cell(live, position)?;
                    let owner = owners.get(usize::try_from(number(&declared["owner"])?)?).context("unknown holder")?;
                    ensure!(
                        cell.0.lock() == *owner
                            && [word(&cell.1, 64)?, word(&cell.1, 72)?]
                                == [number(&declared["bounds"][0])?, number(&declared["bounds"][1])?]
                            && wide(&cell.1, 80)? == u128::from(number(&declared["liquidity"])?),
                        "signed Position opening differs from generated bounds, owner or liquidity"
                    );
                }
                self.plan = Some(plan.clone());
                self.check_accounts(accounts, live, step)?;
                self.opening = Some(accounts.clone());
            }
            Some("range-campaign-posting") => {
                let plan = self.plan.as_ref().context("range posting precedes opening")?;
                let index = self.postings.len();
                let command = plan["commands"].get(index).context("extra generated range posting")?;
                let pending = self.pending.take().context("range posting lacks a signed transaction")?;
                ensure!(
                    command == &case["command"]
                        && case["signed_case"] == pending.name
                        && case["signed_case"] == step["case"]
                        && pending.name == format!("range-campaign-step-{index:02}"),
                    "signed range posting has the wrong command, case or order"
                );
                self.check_accounts(accounts, live, step)?;
                let effect = &case["effect"];
                match command["kind"].as_str() {
                    Some("swap") => self.check_swap(&pending, command, effect, programs, unified)?,
                    Some("donate") => {
                        let old = self.postings.last().map_or_else(|| self.opening.as_ref().unwrap(), |row| &row["accounts"]);
                        let [a, b] = [number(&command["amounts"][0])?, number(&command["amounts"][1])?];
                        let before = pair(&old["inventory"])?;
                        ensure!(
                            pair(&accounts["inventory"])? == [before[0] + u128::from(a), before[1] + u128::from(b)]
                                && accounts["principal"] == old["principal"]
                                && effect == &json!({}),
                            "signed donation altered the wrong account"
                        );
                    }
                    Some("collect") => self.check_payment(&pending, command, effect)?,
                    _ => anyhow::bail!("unknown generated range operation"),
                }
                self.postings.push(json!({
                    "command":command,"effect":effect,"accounts":accounts,
                    "signed_bytes_hash":step["signed_bytes_hash"],"cycles":step["cycles"],
                    "transaction_bytes":step["transaction_bytes"],"witness_bytes":step["witness_bytes"],
                }));
            }
            _ => anyhow::bail!("unexpected observation in generated range replay"),
        }
        Ok(())
    }

    fn check_accounts(&self, report: &Value, live: &Live, step: &Value) -> Result<()> {
        let pool = self.pool.as_ref().context("missing signed range pool")?;
        let id = pool.calc_script_hash();
        let (_, state) = signed_cell(live, pool)?;
        ensure!(state.len() == 504, "invalid signed range pool state size");
        let wallet_assets = &step["accounts"]["wallet_assets"];
        let [a, b] = self.assets.as_ref().context("missing signed assets")?;
        let assets = &step["accounts"]["assets"];
        ensure!(
            assets.as_object().is_some_and(|stocks| stocks.len() == 2)
                && u128::from(number(&assets[hex0x(a.calc_script_hash().as_slice())])?) == STOCK
                && u128::from(number(&assets[hex0x(b.calc_script_hash().as_slice())])?) == STOCK,
            "campaign supply differs from the two signed opening issuances"
        );
        let owners = self.owners.as_ref().context("missing signed owners")?;
        let owner_amount = |asset: &packed::Script, owner: &packed::Script| -> Result<u128> {
            let map = &wallet_assets[hex0x(asset.calc_script_hash().as_slice())];
            let entry = &map[hex0x(owner.calc_script_hash().as_slice())];
            if entry.is_null() {
                Ok(0)
            } else {
                Ok(number(entry)?.into())
            }
        };
        let wallets =
            owners.iter().map(|owner| Ok(strings([owner_amount(a, owner)?, owner_amount(b, owner)?]))).collect::<Result<Vec<_>>>()?;
        let growth = field_pair(state, 432)?;
        let current = word(state, 216)?;
        let (root, ticks) = tick_root(id.as_slice(), &report["ticks"])?;
        ensure!(root == state[240..272], "reported initialized ticks differ from the signed pool root");
        ensure!(
            [336, 368, 400, 464].into_iter().all(|offset| field_pair(state, offset).is_ok_and(|values| values == [0; 2])),
            "generated range pool has obligations outside its principal and Position fee accounts"
        );
        let plan = self.plan.as_ref().context("missing signed Position owner assignments")?;
        let mut positions = Vec::new();
        for (index, position) in self.position_types.iter().enumerate() {
            let (output, data) = signed_cell(live, position)?;
            let owner = owners.get(usize::try_from(number(&plan["openings"][index]["owner"])?)?).context("unknown Position owner")?;
            let bounds = [word(data, 64)?, word(data, 72)?];
            ensure!(
                output.lock() == *owner
                    && data[..32] == *id.as_slice()
                    && bounds == [number(&plan["openings"][index]["bounds"][0])?, number(&plan["openings"][index]["bounds"][1])?],
                "live Position differs from its signed owner, pool or bounds"
            );
            positions.push(position_account(data, bounds, current, growth, &ticks)?);
        }
        let expected = json!({
            "price":wide(state, 200)?.to_string(),"tick":current,"revision":word(state, 496)?,"liquidity":wide(state, 224)?.to_string(),
            "principal":strings(field_pair(state,272)?),"inventory":strings(field_pair(state,304)?),"growth":strings(growth),
            "wallets":wallets,"positions":positions,"ticks":report["ticks"],
        });
        ensure!(&expected == report, "generated range observation disagrees with independently decoded signed Cells");
        Ok(())
    }

    fn check_swap(&self, commit: &Commit, command: &Value, effect: &Value, programs: &Programs, unified: bool) -> Result<()> {
        let raw = commit.transaction.raw();
        ensure!(commit.before.len() == 7, "wrong input count for generated mixed settlement");
        let position = usize::try_from(number(&command["position"])?)?;
        self.check_position_input(commit, position)?;
        let receipt = output(&raw, 4)?;
        let owner = &commit.before[3].0.lock();
        let pool = self.pool.as_ref().context("missing signed pool")?.calc_script_hash();
        ensure!(
            role(&receipt.0, programs, "concentrated-swap").is_ok()
                && receipt.0.lock() == *owner
                && receipt.1.len() == 136
                && receipt.1[..32] == *pool.as_slice()
                && receipt.1[32..64] == *owner.calc_script_hash().as_slice(),
            "mixed settlement receipt differs from the signed holder or pool"
        );
        let left = command["left"].as_bool().context("missing signed direction")?;
        let exact_input = command["exact_input"].as_bool().context("missing signed amount mode")?;
        ensure!(word(&receipt.1, 64)? == 12 + u64::from(!left) + 2 * u64::from(!exact_input), "wrong signed mixed settlement mode");
        let wallet_slot = if unified { 5 } else { 6 };
        ensure!(raw.outputs().len() == wallet_slot + 3, "unexpected receipt architecture output count");
        if !unified {
            let (controller, data) = output(&raw, 5)?;
            ensure!(
                role(&controller, programs, "concentrated-range-funding").is_ok()
                    && controller.lock() == *owner
                    && data.len() == 104
                    && data[..32] == *pool.as_slice(),
                "split settlement lacks its own funding receipt"
            );
        }
        let witness_slot = raw.outputs().len().max(raw.inputs().len());
        let witness = commit.transaction.witnesses().get(witness_slot).context("missing trailing mixed settlement proof")?;
        let args = packed::WitnessArgs::from_slice(&witness.raw_data())?;
        let tape = args.output_type().to_opt().context("missing mixed settlement tape")?.raw_data();
        let withdrawn = word(&tape, 64)?;
        ensure!(
            word(&tape, 0)? == number(&command["amount"])?
                && word(&tape, 8)? == number(&command["cap"])?
                && withdrawn == number(&command["withdraw"])?
                && word(&tape, 72)? == number(&command["deposit"])?
                && wide(&tape, 16)? == tick_price(number(&command["limit"])?)?,
            "signed range terms differ from generated amount, price or funding limits"
        );
        let mut root: [u8; 32] = commit.before[0].1.get(240..272).context("missing signed opening tick root")?.try_into()?;
        let mut offset = HEADER_BYTES;
        let released = if withdrawn == 0 {
            [0; 2]
        } else {
            let principal = field_pair(&tape, offset)?;
            root = tape.get(offset + 48..offset + 80).context("missing withdrawal root")?.try_into()?;
            offset += FUNDING_BYTES;
            principal
        };
        let funded = field_pair(&tape, offset)?;
        offset += FUNDING_BYTES;
        let swaps = tape.get(offset..).context("missing signed swap steps")?;
        ensure!(!swaps.is_empty() && swaps.len().is_multiple_of(STEP_BYTES), "bad signed swap step width");
        let mut crossings = Vec::new();
        for step in swaps.chunks_exact(STEP_BYTES) {
            let next = step[STEP_BYTES - 32..].try_into()?;
            if std::mem::replace(&mut root, next) != next {
                crossings.push(word(step, 0)?);
            }
        }
        ensure!(tape.get(120..152) == Some(root.as_slice()), "signed swap roots do not reach the declared intermediate state");
        let assets = self.assets.as_ref().context("missing signed asset identities")?;
        let mut delta = [0i128; 2];
        for (index, asset) in assets.iter().enumerate() {
            let input = &commit.before[4 + index];
            let output = output(&raw, wallet_slot + index)?;
            ensure!(
                input.0.lock() == *owner
                    && output.0.lock() == *owner
                    && input.0.type_().to_opt().as_ref() == Some(asset)
                    && output.0.type_().to_opt().as_ref() == Some(asset),
                "mixed settlement changed a wallet owner or asset"
            );
            let initial = asset_amount(input)?;
            ensure!(initial == wide(&tape, 32 + 16 * index)?, "signed wallet differs from the funding tape");
            delta[index] = asset_amount(&output)? as i128 + funded[index] as i128 - initial as i128 - released[index] as i128;
        }
        let sold = usize::from(!left);
        ensure!(delta[sold] < 0 && delta[1 - sold] > 0 && !crossings.is_empty(), "signed mixed settlement did not cross and trade");
        ensure!(
            effect
                == &json!({
                    "gross":(-delta[sold]).to_string(),"receive":delta[1-sold].to_string(),"crossings":crossings,
                    "withdrawal":strings(released),"deposit":strings(funded),
                }),
            "generated range effects differ from signed wallet and proof"
        );
        Ok(())
    }

    fn check_position_input(&self, commit: &Commit, index: usize) -> Result<()> {
        let raw = commit.transaction.raw();
        let expected = self.position_types.get(index).context("unknown signed range Position")?;
        ensure!(
            commit.before.get(3).and_then(|cell| cell.0.type_().to_opt()).as_ref() == Some(expected)
                && output(&raw, 3)?.0.type_().to_opt().as_ref() == Some(expected),
            "generated operation changed a different Position"
        );
        Ok(())
    }

    fn check_payment(&self, commit: &Commit, command: &Value, effect: &Value) -> Result<()> {
        self.check_position_input(commit, usize::try_from(number(&command["position"])?)?)?;
        let mut paid = [0; 2];
        let assets = self.assets.as_ref().context("missing signed asset identities")?;
        for (index, asset) in assets.iter().enumerate() {
            let cell = output(&commit.transaction.raw(), 4 + index)?;
            ensure!(cell.0.lock() == commit.before[3].0.lock(), "Position fee redirected to a different Lock");
            match cell.0.type_().to_opt() {
                Some(ty) => {
                    ensure!(ty == *asset, "Position fee paid in a different asset");
                    paid[index] = asset_amount(&cell)?;
                }
                None => ensure!(cell.1.is_empty(), "nonempty untyped Position fee output"),
            }
        }
        ensure!(effect["paid"] == json!(strings(paid)) && paid != [0; 2], "generated Position payout differs from signed Cells");
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Value> {
        ensure!(
            self.pending.is_none() && self.postings.len() == OPERATIONS && self.opening.is_some(),
            "generated range archive is incomplete"
        );
        Ok(json!({"plan":self.plan,"opening":self.opening,"postings":self.postings}))
    }
}

fn role(output: &packed::CellOutput, programs: &Programs, expected: &str) -> Result<packed::Script> {
    let ty = output.type_().to_opt().context("missing expected signed Type Script")?;
    ensure!(programs.role(&ty) == Some(expected), "unexpected signed Type Script, expected {expected}");
    Ok(ty)
}

fn signed_cell<'a>(live: &'a Live, ty: &packed::Script) -> Result<&'a Cell> {
    let mut cells = live.values().filter(|cell| cell.0.type_().to_opt().as_ref() == Some(ty));
    let cell = cells.next().context("missing signed live campaign Cell")?;
    ensure!(cells.next().is_none(), "duplicate signed live campaign identity");
    Ok(cell)
}

pub(in crate::finance_assurance) fn wide(data: &[u8], offset: usize) -> Result<u128> {
    reserve_amount(data.get(offset..).context("truncated signed account")?)
}

pub(in crate::finance_assurance) fn field_pair(data: &[u8], offset: usize) -> Result<[u128; 2]> {
    Ok([wide(data, offset)?, wide(data, offset + 16)?])
}

fn strings(values: [u128; 2]) -> [String; 2] {
    values.map(|value| value.to_string())
}

fn pair(values: &Value) -> Result<[u128; 2]> {
    let read = |index| -> Result<u128> { Ok(values[index].as_str().context("missing campaign amount")?.parse()?) };
    Ok([read(0_usize)?, read(1_usize)?])
}

pub(in crate::finance_assurance) fn tick_price(tick: u64) -> Result<u128> {
    ensure!(tick <= 8192, "range price tick exceeds its domain");
    let mut distance = tick.abs_diff(4096);
    let mut price = 1u128 << 60;
    let mut factor = if tick < 4096 { 1_152_806_223_984_448_531 } else { 1_153_036_796_757_307_660 };
    while distance != 0 {
        if distance & 1 == 1 {
            price = (price * factor) >> 60;
        }
        distance >>= 1;
        if distance != 0 {
            factor = (factor * factor) >> 60;
        }
    }
    Ok(price >> 28)
}

pub(in crate::finance_assurance) type TickOutside = BTreeMap<u64, [u128; 2]>;

pub(in crate::finance_assurance) fn tick_root(pool: &[u8], ticks: &Value) -> Result<([u8; 32], TickOutside)> {
    let rows = ticks.as_array().context("missing generated tick index")?;
    ensure!(rows.len() <= 2 * POSITIONS, "too many signed range boundaries");
    let mut outside = BTreeMap::new();
    let mut leaves = BTreeMap::new();
    for tick in rows {
        let index = number(&tick["tick"])?;
        let gross: u128 = tick["gross"].as_str().context("missing tick gross")?.parse()?;
        let net: i64 = tick["net"].as_str().context("missing tick net")?.parse()?;
        let growth = pair(&tick["outside"])?;
        ensure!(index <= 8192 && (1..=MAX_AMOUNT).contains(&gross) && u128::from(net.unsigned_abs()) <= gross, "invalid tick leaf");
        ensure!(outside.insert(index, growth).is_none(), "duplicate tick leaf");
        let mut leaf = [0; 106];
        leaf[1..33].copy_from_slice(pool);
        leaf[33..41].copy_from_slice(&index.to_le_bytes());
        leaf[41..57].copy_from_slice(&gross.to_le_bytes());
        leaf[57..73].copy_from_slice(&u128::from(net.unsigned_abs()).to_le_bytes());
        leaf[73] = u8::from(net < 0);
        leaf[74..90].copy_from_slice(&growth[0].to_le_bytes());
        leaf[90..].copy_from_slice(&growth[1].to_le_bytes());
        leaves.insert(index, ckb_blake2b256(&leaf)?);
    }
    for _ in 0..14 {
        let mut children = BTreeMap::<u64, [[u8; 32]; 2]>::new();
        for (slot, digest) in leaves {
            children.entry(slot / 2).or_default()[(slot % 2) as usize] = digest;
        }
        leaves = children
            .into_iter()
            .map(|(slot, [left, right])| {
                let mut node = [1; 65];
                node[1..33].copy_from_slice(&left);
                node[33..].copy_from_slice(&right);
                Ok((slot, ckb_blake2b256(&node)?))
            })
            .collect::<Result<_>>()?;
    }
    Ok((leaves.get(&0).copied().unwrap_or_default(), outside))
}

pub(in crate::finance_assurance) fn position_account(
    data: &[u8],
    [lower, upper]: [u64; 2],
    current: u64,
    growth: [u128; 2],
    ticks: &TickOutside,
) -> Result<Value> {
    let low = ticks.get(&lower).context("missing lower tick")?;
    let high = ticks.get(&upper).context("missing upper tick")?;
    let liquidity = wide(data, 80)?;
    let checkpoint = field_pair(data, 96)?;
    let owed = field_pair(data, 128)?;
    let fraction = [word(data, 160)?, word(data, 168)?].map(u128::from);
    let claimable = |side: usize| -> Result<u128> {
        let total = growth[side];
        ensure!(low[side] <= total && high[side] <= total, "tick growth exceeds pool growth");
        let below = if current < lower { total - low[side] } else { low[side] };
        let above = if current < upper { high[side] } else { total - high[side] };
        let inside = (total - below).wrapping_sub(above);
        let accrued = inside.wrapping_sub(checkpoint[side]);
        ensure!(accrued <= total, "Position growth exceeds pool growth");
        Ok(owed[side]
            + (accrued
                .checked_mul(liquidity)
                .and_then(|value| value.checked_add(fraction[side]))
                .context("range campaign fee accrual overflow")?
                >> 64))
    };
    Ok(json!({"liquidity":liquidity.to_string(),"checkpoint":strings(checkpoint),"owed":strings(owed),
        "fraction":strings(fraction),"claimable":strings([claimable(0)?,claimable(1)?])}))
}

pub(crate) fn compare(split: &Path, unified: &Path, vm: &Path, destination: &Path) -> Result<()> {
    let inputs = [split, unified, vm].map(fs::read);
    let [split_data, unified_data, vm_data] = inputs;
    let data = [split_data?, unified_data?, vm_data?];
    let [split, unified, vm] = data.each_ref().map(|bytes| serde_json::from_slice::<Value>(bytes));
    let (split, unified, vm) = (split?, unified?, vm?);
    ensure!(vm["schema"] == "cellscript-concentrated-campaign-v1", "missing signed VM range campaign");
    let mut metrics = Vec::new();
    for (replay, architecture) in [(&split, "split"), (&unified, "unified")] {
        ensure!(
            replay["schema"] == "cellscript-finance-solvency-replay-v1"
                && replay["status"] == "passed"
                && replay["evidence_tier"] == "stateful-local-node"
                && replay["lane"] == format!("range-campaign-{architecture}"),
            "missing qualified {architecture} campaign"
        );
        let campaign = &replay["range_campaign"];
        ensure!(campaign["plan"] == vm["plan"] && campaign["opening"] == vm["opening"], "{architecture} opening differs from VM");
        let rows = campaign["postings"].as_array().context("missing signed range postings")?;
        let vm_rows = vm["postings"].as_array().context("missing VM range postings")?;
        ensure!(rows.len() == OPERATIONS && rows.len() == vm_rows.len(), "incomplete generated history");
        let mut swaps = Vec::new();
        for (node, vm) in rows.iter().zip(vm_rows) {
            for field in ["command", "accounts", "effect"] {
                ensure!(node[field] == vm[field], "{architecture} signed {field} differs from VM");
            }
            ensure!(
                number(&node["cycles"])? <= number(&replay["range_campaign_limits"]["cycles"])?
                    && number(&node["transaction_bytes"])? <= number(&replay["range_campaign_limits"]["transaction_bytes"])?
                    && number(&node["witness_bytes"])? <= number(&replay["range_campaign_limits"]["witness_bytes"])?,
                "{architecture} exceeded shared resource limits"
            );
            if node["command"]["kind"] == "swap" {
                swaps.push((number(&node["cycles"])?, number(&node["transaction_bytes"])?, number(&node["witness_bytes"])?));
            }
        }
        ensure!(swaps.len() == SWAPS, "incomplete generated swap measurements");
        metrics.push(json!({
            "architecture":architecture,"swaps":swaps.len(),"total_cycles":swaps.iter().map(|row| row.0).sum::<u64>(),
            "peak_cycles":swaps.iter().map(|row| row.0).max(),"peak_transaction_bytes":swaps.iter().map(|row| row.1).max(),
            "peak_witness_bytes":swaps.iter().map(|row| row.2).max(),
        }));
    }
    for field in ["ckb_binary_hash", "genesis_header_hash", "compiler_binary_hash", "application_binary_hash", "range_campaign_limits"]
    {
        ensure!(!split[field].is_null() && split[field] == unified[field], "paired architectures differ in {field}");
    }
    ensure!(
        split["range_campaign_limits"]
            == json!({"cycles":vm["cycle_ceiling"],"transaction_bytes":vm["transaction_byte_ceiling"],
            "witness_bytes":vm["witness_byte_ceiling"]}),
        "VM and node campaigns have different resource ceilings"
    );
    let input_hashes = data.each_ref().map(|bytes| ckb_blake2b256(bytes).map(|hash| hex0x(&hash)));
    let [split_hash, unified_hash, vm_hash] = input_hashes;
    let comparison = json!({"schema":"cellscript-finance-range-campaign-comparison-v1","status":"passed","seed":vm["plan"]["seed"],
        "split_replay":split_hash?,"unified_replay":unified_hash?,"vm_campaign":vm_hash?,"operations":OPERATIONS,"metrics":metrics});
    fs::write(destination, serde_json::to_vec_pretty(&comparison)?).with_context(|| format!("write {}", destination.display()))
}
