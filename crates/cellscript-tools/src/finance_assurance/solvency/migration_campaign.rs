//! Check generated Position migrations against signed cells and an independent ledger.

use super::super::ordered_settlement::{SIGNING_CODE, STEP_BYTES};
use super::{
    range_campaign::{field_pair, position_account, tick_price, tick_root, wide},
    *,
};
use std::{io::Write, path::PathBuf, process::Stdio};

const MODEL: &str = "tests/support/finance_position_migration_campaign.mjs";
const MATH: &str = "tests/support/finance_concentrated_reference_math.mjs";
const STEPS: usize = 10;
const FEE: u64 = 100_000_000;
const CAPACITY_DEBIT: u64 = 100_000_000_000;
const METRICS: [&str; 3] = ["cycles", "transaction_bytes", "witness_bytes"];
const LIMITS: [u64; 3] = [12_000_000, 16_384, 8_192];
const FUNDING_LIMITS: [u64; 3] = [6_000_000, 12_288, 4_096];

pub(super) fn deployment(name: &str) -> bool {
    [
        "deploy-concentrated-position-migration-shared-code",
        "deploy-concentrated-position-export-policy",
        "deploy-concentrated-position-import-policy",
    ]
    .iter()
    .any(|prefix| {
        name == *prefix
            || name
                .strip_prefix(prefix)
                .and_then(|tail| tail.strip_prefix("-part-"))
                .is_some_and(|part| part.parse::<usize>().is_ok_and(|part| part > 1))
    })
}

fn value_hash(value: &Value) -> Result<packed::Byte32> {
    let hex = value.as_str().and_then(|value| value.strip_prefix("0x")).context("missing signed identity")?;
    Ok(packed::Byte32::from_slice(&hex::decode(hex)?)?)
}

fn hashes(row: &Value, name: &str) -> Result<[packed::Byte32; 2]> {
    let [a, b] = [value_hash(&row[name][0])?, value_hash(&row[name][1])?];
    ensure!(a != b, "repeated migration identity in {name}");
    Ok([a, b])
}

fn live_type<'a>(live: &'a Live, identity: &packed::Byte32) -> Result<(&'a packed::OutPoint, &'a Cell)> {
    let mut matching = live.iter().filter(|(_, cell)| cell.0.type_().to_opt().is_some_and(|ty| ty.calc_script_hash() == *identity));
    let result = matching.next().context("missing migration Type")?;
    ensure!(matching.next().is_none(), "duplicate live migration Type");
    Ok(result)
}

fn point(row: &Value, name: &str) -> Result<packed::OutPoint> {
    Ok(packed::OutPoint::from_slice(&hex_field(row, name)?)?)
}

fn points(row: &Value, name: &str) -> Result<[packed::OutPoint; 2]> {
    let read = |index| -> Result<_> {
        let raw = row[name].get(index).and_then(Value::as_str).and_then(|v| v.strip_prefix("0x")).context("missing stale OutPoint")?;
        Ok(packed::OutPoint::from_slice(&hex::decode(raw)?)?)
    };
    Ok([read(0_usize)?, read(1)?])
}

fn witness(tx: &packed::Transaction, index: usize) -> Result<packed::WitnessArgs> {
    let data = tx.witnesses().get(index).context("missing migration witness")?.raw_data();
    Ok(packed::WitnessArgs::from_slice(&data)?)
}

struct Scope {
    pools: [packed::Byte32; 2],
    positions: [packed::Byte32; 2],
    owners: [packed::Byte32; 2],
    assets: [packed::Byte32; 2],
    permit: packed::OutPoint,
    policy_type: packed::Byte32,
}

impl Scope {
    fn open(row: &Value, live: &Live, programs: &Programs, network: &[u8]) -> Result<Self> {
        let pools = hashes(row, "pools")?;
        let positions = hashes(row, "positions")?;
        let owners = hashes(row, "owners")?;
        let assets = hashes(row, "assets")?;
        let permit = point(row, "permit")?;
        let (output, data) = live.get(&permit).context("missing published permit Cell")?;
        let policy_type = output.type_().to_opt().context("missing native permit Type")?.calc_script_hash();
        ensure!(
            programs.role(&output.lock()) == Some("minimum")
                && data.len() == 168
                && &data[..8] == b"CSPP-V01"
                && &data[8..40] == network,
            "unexpected migration permit layout or immutable Lock"
        );
        for (index, hash) in pools.iter().chain(&positions).enumerate() {
            ensure!(&data[40 + 32 * index..72 + 32 * index] == hash.as_slice(), "published permit binds different participants");
        }
        Ok(Self { pools, positions, owners, assets, permit, policy_type })
    }

    fn snapshot(&self, live: &Live, sheet: &Value, programs: &Programs) -> Result<Value> {
        let mut pools = Vec::new();
        for (index, (pool, position)) in self.pools.iter().zip(&self.positions).enumerate() {
            let (_, (state_output, state)) = live_type(live, pool)?;
            let (_, (position_output, position)) = live_type(live, position)?;
            ensure!(
                state_output.type_().to_opt().is_some_and(|ty| programs.role(&ty) == Some("concentrated-pool"))
                    && position_output.type_().to_opt().is_some_and(|ty| programs.role(&ty) == Some("concentrated-position"))
                    && state.len() == 504
                    && position.len() == 176
                    && &state[..32] == self.assets[0].as_slice()
                    && &state[32..64] == self.assets[1].as_slice()
                    && &position[..32] == pool.as_slice()
                    && &position[32..64] == self.owners[0].as_slice()
                    && position_output.lock().calc_script_hash() == self.owners[0],
                "signed migration pool or Position changed scope"
            );
            let bounds = [word(position, 64)?, word(position, 72)?];
            let shares = wide(position, 80)?;
            let tick = word(state, 216)?;
            ensure!(
                bounds == [[3976, 4216], [4036, 4156]][index]
                    && shares == wide(state, 224)?
                    && (shares == 0 || (bounds[0]..bounds[1]).contains(&tick))
                    && [336, 368, 400, 464].into_iter().all(|at| field_pair(state, at).is_ok_and(|v| v == [0; 2])),
                "unexpected funded range, active shares or non-position liability"
            );
            let growth = field_pair(state, 432)?;
            let inventory = field_pair(state, 304)?;
            let owed = field_pair(position, 128)?;
            let claimable = if shares == 0 {
                ensure!(state[240..272] == [0; 32], "empty Position left initialized ticks");
                owed.map(|v| v.to_string())
            } else {
                let liquidity = i128::try_from(shares)?;
                let rows = json!(bounds
                    .into_iter()
                    .enumerate()
                    .map(|(side, tick)| {
                        let net = if side == 0 { liquidity } else { -liquidity };
                        json!({"tick":tick,"gross":shares.to_string(),"net":net.to_string(),"outside":["0","0"]})
                    })
                    .collect::<Vec<_>>());
                let (root, ticks) = tick_root(pool.as_slice(), &rows)?;
                ensure!(root == state[240..272], "migration tick leaves do not match the signed root");
                let account = position_account(position, bounds, tick, growth, &ticks)?;
                serde_json::from_value::<[String; 2]>(account["claimable"].clone())?
            };
            for side in 0..2 {
                ensure!(claimable[side].parse::<u128>()? <= inventory[side], "unbacked migrated Position fee entitlement");
            }
            pools.push(
                json!({"bounds":bounds,"price":wide(state,200)?.to_string(),"tick":tick,"liquidity":shares,"revision":word(state,496)?,
                "principal":field_pair(state,272)?.map(|v|v.to_string()),"inventory":inventory.map(|v|v.to_string()),
                "growth":growth.map(|v|v.to_string()),"checkpoint":field_pair(position,96)?.map(|v|v.to_string()),
                "owed":owed.map(|v|v.to_string()),"fraction":[word(position,160)?.to_string(),word(position,168)?.to_string()],
                "claimable":claimable}),
            );
        }
        let [a, b] = self.assets.each_ref().map(|asset| hex0x(asset.as_slice()));
        ensure!(
            sheet["assets"].as_object().is_some_and(|values| values.len() == 2)
                && sheet["assets"][&a] == 1_000_000
                && sheet["assets"][&b] == 1_000_000,
            "migration changed authentic asset supplies"
        );
        let wallets = self.owners.each_ref().map(|owner| -> Result<_> {
            let owner = hex0x(owner.as_slice());
            Ok([number(&sheet["wallet_assets"][&a][&owner])?.to_string(), number(&sheet["wallet_assets"][&b][&owner])?.to_string()])
        });
        let [holder, trader] = wallets;
        Ok(json!({"pools":pools,"wallets":[holder?,trader?]}))
    }

    fn authorize(&self, commit: &Commit, command: &Value, effect: &Value, unified: bool, network: &[u8]) -> Result<String> {
        let raw = commit.tx.raw();
        let rebalanced = !command["rebalance"].is_null();
        let refund = if rebalanced { 9 + usize::from(!unified) } else { 8 };
        ensure!(raw.inputs().len() == 9 && raw.outputs().len() == refund + 3, "migration changed custody, receipt or refund arity");
        for (index, base) in [0, 4].into_iter().enumerate() {
            commit.pool(base, &self.pools[index])?;
            commit.position(base + 3, &self.positions[index], &self.owners[0])?;
        }
        commit.signature(3, &self.owners[0])?;
        let funding = &commit.before[8];
        ensure!(
            funding.0.lock().calc_script_hash() == self.owners[0] && funding.0.type_().is_none() && funding.1.is_empty(),
            "migration was prefunded by an unexpected Cell"
        );

        let order = entry(&commit.tx, 3)?;
        let other = entry(&commit.tx, 7)?;
        ensure!(
            order == other
                && order.len() == 388
                && order[..8] == *b"CSARGv1\0"
                && order[8..24] == [0; 16]
                && word(&order, 24)? == 1
                && order[32..36] == 352u32.to_le_bytes(),
            "migration witnesses disagree on the canonical command"
        );
        let order = &order[36..];
        ensure!(&order[..8] == b"CSPR-V01" && &order[8..40] == network, "unexpected signed migration domain");
        for (index, hash) in self.pools.iter().chain(&self.positions).chain(&self.owners[..1]).chain([&self.policy_type]).enumerate() {
            ensure!(
                &order[40 + index * 32..72 + index * 32] == hash.as_slice(),
                "signed migration changed its authorized participants"
            );
        }
        let dep = raw.cell_deps().get(usize::try_from(word(order, 232)?)?).context("missing signed permit dependency")?;
        ensure!(
            dep.out_point() == self.permit && dep.dep_type().as_slice() == [0],
            "signed migration did not select its published permit"
        );
        let terms = [number(&command["withdraw"])?, number(&command["deposit"])?, 1, 1, 16, 16, FEE, CAPACITY_DEBIT];
        for (index, expected) in terms.into_iter().enumerate() {
            ensure!(word(order, 240 + 8 * index)? == expected, "migration changed signed quantity, fee or capacity terms");
        }
        if rebalanced {
            let trade = &command["rebalance"];
            let (mode, limit) = order_mode(trade)?;
            ensure!(
                word(order, 304)? == 1 + mode
                    && word(order, 312)? == number(&trade["amount"])?
                    && word(order, 320)? == number(&trade["limit"])?
                    && word(order, 328)? == 2
                    && wide(order, 336)? == limit,
                "signed migration changed its rebalance terms"
            );
        } else {
            ensure!(order[304..] == [0; 48], "signed skip contains swap terms");
        }
        for side in 0..2 {
            let amount = number(&effect["refund"][side])?;
            commit.payment(refund + side, &self.owners[0], &self.assets[side], amount)?;
        }
        let (change, digest) = output(&raw, refund + 2)?;
        let expected = ckb_blake2b256(order)?;
        ensure!(
            change.lock().calc_script_hash() == self.owners[0]
                && change.type_().is_none()
                && digest == expected
                && capacity(funding).saturating_sub(capacity(&(change, digest))) <= u128::from(CAPACITY_DEBIT),
            "signed native change did not commit the order or exceeded its capacity debit"
        );
        Ok(hex0x(&expected))
    }

    fn pair(&self, commit: &Commit, command: &Value, state: &Value) -> Result<()> {
        let raw = commit.tx.raw();
        ensure!(raw.inputs().len() == 6 && raw.outputs().len() == 7, "unexpected ordered pair layout");
        commit.pool(0, &self.pools[1])?;
        commit.signature(3, &self.owners[1])?;
        let (receipt, data) = output(&raw, 3)?;
        let tape = witness(&commit.tx, 7)?.output_type().to_opt().context("missing ordered pair tape")?.raw_data();
        ensure!(
            receipt.lock().calc_script_hash() == self.owners[1]
                && data.len() == 104
                && &data[..32] == self.pools[1].as_slice()
                && &data[32..64] == self.owners[1].as_slice()
                && tape.len() == 136 + 2 * STEP_BYTES
                && word(&tape, 0)? == 1,
            "wrong signed wallet pair receipt or tape"
        );
        for (index, (bytes, offset)) in [(&data[..], 64), (&tape[..], 16)].into_iter().enumerate() {
            let order = &command["orders"][index];
            let (mode, price) = order_mode(order)?;
            ensure!(
                word(bytes, offset)? == mode + if index == 0 { 8 } else { 0 }
                    && word(bytes, offset + 8)? == number(&order["amount"])?
                    && word(bytes, offset + 16)? == number(&order["limit"])?
                    && wide(bytes, offset + 24)? == price,
                "ordered competing pair changed a signed swap term"
            );
        }
        for step in tape[136..].chunks_exact(STEP_BYTES) {
            ensure!(step[STEP_BYTES - 32..] == commit.before[0].1[240..272], "competing pair left its funded interval");
        }
        for side in 0..2 {
            let opening = string_quantity(&state["wallets"][1][side])?;
            let funding = &commit.before[3 + side];
            ensure!(
                funding.0.lock().calc_script_hash() == self.owners[1]
                    && funding.1.len() == 16
                    && funding.0.type_().to_opt().is_some_and(|ty| ty.calc_script_hash() == self.assets[side])
                    && wide(&funding.1, 0)? == opening
                    && wide(&tape, 56 + 16 * side)? == opening,
                "signed pair used the wrong wallet opening"
            );
            for interval in 0..3 {
                ensure!(
                    word(&tape, 88 + 16 * interval + 8 * side)? == number(&command["donations"][interval][side])?,
                    "signed pair reordered or changed a donation"
                );
            }
        }
        Ok(())
    }
}

fn order_mode(trade: &Value) -> Result<(u64, u128)> {
    let left = trade["left"].as_bool().context("missing signed trade direction")?;
    let exact = trade["exact_input"].as_bool().context("missing signed amount mode")?;
    Ok((u64::from(!left) + 2 * u64::from(!exact), tick_price(if left { 4036 } else { 4156 })?))
}

fn string_quantity(value: &Value) -> Result<u128> {
    Ok(value.as_str().context("missing quantity string")?.parse()?)
}

fn entry(tx: &packed::Transaction, slot: usize) -> Result<ckb_types::bytes::Bytes> {
    Ok(witness(tx, slot)?.input_type().to_opt().context("missing signed entry bytes")?.raw_data())
}

struct Commit {
    name: String,
    tx: packed::Transaction,
    before: Vec<Cell>,
}

impl Commit {
    fn input(&self, slot: usize) -> Result<packed::OutPoint> {
        Ok(self.tx.raw().inputs().get(slot).context("missing signed campaign input")?.previous_output())
    }

    fn pool(&self, base: usize, identity: &packed::Byte32) -> Result<()> {
        let before = self.before.get(base).context("missing signed migration pool")?;
        let after = output(&self.tx.raw(), base)?;
        ensure!(
            before.0 == after.0 && before.0.type_().to_opt().is_some_and(|ty| ty.calc_script_hash() == *identity),
            "operation changed a signed pool identity"
        );
        Ok(())
    }

    fn position(&self, slot: usize, identity: &packed::Byte32, owner: &packed::Byte32) -> Result<()> {
        let before = self.before.get(slot).context("missing signed migration Position")?;
        ensure!(
            output(&self.tx.raw(), slot)?.0 == before.0
                && before.0.type_().to_opt().is_some_and(|ty| ty.calc_script_hash() == *identity)
                && before.0.lock().calc_script_hash() == *owner,
            "operation changed Position owner, Type or capacity"
        );
        Ok(())
    }

    fn signature(&self, slot: usize, owner: &packed::Byte32) -> Result<()> {
        let lock = self.before.get(slot).context("missing signing input")?.0.lock();
        ensure!(
            lock.calc_script_hash() == *owner
                && lock.hash_type().as_slice() == [4]
                && hex0x(lock.code_hash().as_slice()) == SIGNING_CODE
                && witness(&self.tx, slot)?.lock().to_opt().is_some_and(|bytes| bytes.raw_data().len() == 65),
            "wrong migration campaign signer"
        );
        Ok(())
    }

    fn payment(&self, slot: usize, owner: &packed::Byte32, asset: &packed::Byte32, amount: u64) -> Result<()> {
        let (output, data) = output(&self.tx.raw(), slot)?;
        ensure!(
            output.lock().calc_script_hash() == *owner
                && if amount == 0 {
                    output.type_().is_none() && data.is_empty()
                } else {
                    output.type_().to_opt().is_some_and(|ty| ty.calc_script_hash() == *asset)
                        && data.len() == 16
                        && wide(&data, 0)? == u128::from(amount)
                },
            "refund or fee payout changed owner, asset or amount"
        );
        Ok(())
    }
}

pub(super) struct Campaign {
    model: PathBuf,
    network: Vec<u8>,
    unified: bool,
    reference: Option<Value>,
    scope: Option<Scope>,
    pending: Option<Commit>,
    stale: Option<Value>,
    spent_destination: Option<packed::OutPoint>,
    signed: BTreeSet<String>,
    postings: Vec<Value>,
    closed: bool,
}

impl Campaign {
    pub(super) fn new(root: &Path, report: &Value, network: &[u8]) -> Result<Self> {
        for (file, bytes) in [
            (MODEL, include_bytes!("../../../../../tests/support/finance_position_migration_campaign.mjs").as_slice()),
            (MATH, include_bytes!("../../../../../tests/support/finance_concentrated_reference_math.mjs").as_slice()),
        ] {
            ensure!(
                report["application_compiled_source_hashes"][file] == hex0x(&ckb_blake2b256(bytes)?)
                    && fs::read(root.join(file))? == bytes,
                "migration oracle source differs from the archived application"
            );
        }
        Ok(Self {
            model: root.join(MODEL),
            network: network.to_vec(),
            unified: report["selected_lane"] == "migration-campaign-unified",
            reference: None,
            scope: None,
            pending: None,
            stale: None,
            spent_destination: None,
            signed: BTreeSet::new(),
            postings: Vec::new(),
            closed: false,
        })
    }

    fn oracle(&self, seed: &str) -> Result<Value> {
        let mut node =
            Command::new("node").arg(&self.model).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        node.stdin.take().context("missing reference input")?.write_all(seed.as_bytes())?;
        let output = node.wait_with_output()?;
        ensure!(output.status.success(), "migration reference: {}", String::from_utf8_lossy(&output.stderr));
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    pub(super) fn committed(&mut self, name: &str, dev: &Value, arc: &Value, tx: &packed::Transaction) -> Result<()> {
        let hash = hex0x(tx.raw().calc_tx_hash().as_slice());
        ensure!(self.signed.insert(hash.clone()), "repeated signed transaction");
        if self.scope.is_none() {
            ensure!(!name.starts_with("migration-campaign-step-"), "migration step precedes opening");
            return Ok(());
        }
        ensure!(
            !self.closed && self.pending.is_none() && name == format!("migration-campaign-step-{:02}", self.postings.len()),
            "out-of-order migration commitment"
        );
        ensure!(self.stale.as_ref().is_none_or(|case| case["original_hash"] != hash), "abandoned migration was submitted");
        ensure!(dev["position_migration"] == arc["position_migration"], "paired migration quote effects differ");
        self.pending = Some(Commit { name: name.into(), tx: tx.clone(), before: observed_inputs(&tx.raw(), dev)? });
        Ok(())
    }

    pub(super) fn observe(&mut self, dev: &Value, arc: &Value, live: &Live, step: &Value, programs: &Programs) -> Result<()> {
        ensure!(dev == arc && !self.closed, "paired migration campaign observations differ or follow closure");
        match dev["case"].as_str() {
            Some("migration-campaign-opening") => {
                ensure!(
                    self.scope.is_none() && step["case"] == "publish-migration-campaign-permit",
                    "invalid migration opening order"
                );
                let scope = Scope::open(dev, live, programs, &self.network)?;
                let seed = number_from_seed(&dev["seed"])?;
                let plan = self.oracle(&seed)?;
                let commands = plan["records"].as_array().context("missing generated migration records")?;
                let state = scope.snapshot(live, &step["accounts"], programs)?;
                ensure!(
                    plan["seed"] == seed
                        && plan["opening"] == state
                        && dev["state"] == state
                        && dev["commands"] == json!(commands.iter().map(|row| &row["command"]).collect::<Vec<_>>())
                        && commands.len() == STEPS,
                    "invalid generated opening or migration plan"
                );
                self.reference = Some(plan);
                self.scope = Some(scope);
            }
            Some("migration-campaign-posting") => {
                let scope = self.scope.as_ref().context("migration posting precedes opening")?;
                let commit = self.pending.take().context("missing signed migration step")?;
                let plan = self.reference.as_ref().context("missing independent migration plan")?;
                let index = self.postings.len();
                let expected = plan["records"].get(index).context("extra reported migration step")?;
                ensure!(
                    dev["signed_case"] == commit.name
                        && step["case"] == commit.name
                        && dev["command"] == expected["command"]
                        && dev["state"] == expected["state"]
                        && dev["effect"] == expected["effect"],
                    "migration posting differs from the independent ledger"
                );
                let command = &expected["command"];
                let effect = &expected["effect"];
                let prior = if index == 0 { &plan["opening"] } else { &plan["records"][index - 1]["state"] };
                let limits = match command["kind"].as_str() {
                    Some("donate") => {
                        commit.pool(0, &scope.pools[0])?;
                        commit.signature(3, &scope.owners[0])?;
                        FUNDING_LIMITS
                    }
                    Some("pair") => {
                        scope.pair(&commit, command, prior)?;
                        self.spent_destination = Some(commit.input(0)?);
                        LIMITS
                    }
                    Some("migrate") => {
                        let digest = scope.authorize(&commit, command, effect, self.unified, &self.network)?;
                        if index == 2 {
                            let stale = self.stale.as_ref().context("first migration omitted its stale quote")?;
                            ensure!(
                                digest == stale["command_hash"]
                                    && [commit.input(0)?, commit.input(3)?] == points(stale, "source")?
                                    && commit.input(4)? != points(stale, "destination")?[0]
                                    && commit.input(7)? == points(stale, "destination")?[1],
                                "rebuilt order changed source, command or Position"
                            );
                        }
                        if command["rebalance"].is_null() {
                            FUNDING_LIMITS
                        } else {
                            LIMITS
                        }
                    }
                    Some("collect") => {
                        let index = usize::try_from(number(&command["pool"])?)?;
                        let pool = scope.pools.get(index).context("unknown fee collection pool")?;
                        commit.pool(0, pool)?;
                        commit.position(3, &scope.positions[index], &scope.owners[0])?;
                        commit.signature(3, &scope.owners[0])?;
                        for side in 0..2 {
                            commit.payment(4 + side, &scope.owners[0], &scope.assets[side], number(&effect["paid"][side])?)?;
                        }
                        FUNDING_LIMITS
                    }
                    _ => anyhow::bail!("unknown migration plan operation"),
                };
                for (metric, limit) in METRICS.into_iter().zip(limits) {
                    ensure!(number(&step[metric])? <= limit, "signed migration exceeded its {metric} ceiling");
                }
                ensure!(number(&step["fee_shannons"])? == FEE, "unexpected migration campaign network fee");
                ensure!(
                    scope.snapshot(live, &step["accounts"], programs)? == expected["state"],
                    "actual signed migration successor differs from the independent ledger"
                );
                self.postings.push(json!({"command":command,"effect":effect,"state":expected["state"],
                    "cycles":step["cycles"],"transaction_bytes":step["transaction_bytes"],"witness_bytes":step["witness_bytes"]}));
            }
            Some("migration-campaign-stale") => {
                let scope = self.scope.as_ref().context("stale record precedes opening")?;
                ensure!(
                    self.postings.len() == 2 && self.pending.is_none() && self.stale.is_none(),
                    "out-of-order stale migration record"
                );
                let [source_pool, source_position] = points(dev, "source")?;
                let [target_pool, target_position] = points(dev, "destination")?;
                ensure!(
                    live_type(live, &scope.pools[0])?.0 == &source_pool
                        && live_type(live, &scope.positions[0])?.0 == &source_position
                        && live_type(live, &scope.positions[1])?.0 == &target_position
                        && !live.contains_key(&target_pool)
                        && self.spent_destination.as_ref() == Some(&target_pool)
                        && number(&dev["earlier_height"])? < number(&dev["later_height"])?
                        && hex_field(dev, "command_hash")?.len() == 32
                        && hex_field(dev, "original_hash")?.len() == 32
                        && !self.signed.contains(dev["original_hash"].as_str().context("missing abandoned transaction hash")?)
                        && dev["original_signed"] == false
                        && dev["original_submitted"] == false,
                    "abandoned migration did not bind the competing predecessor and preserved Positions"
                );
                self.stale = Some(dev.clone());
            }
            Some("migration-campaign-closing") => {
                ensure!(
                    self.postings.len() == STEPS && self.pending.is_none() && dev["state"] == self.postings[STEPS - 1]["state"],
                    "incomplete migration and fee closure"
                );
                self.closed = true;
            }
            _ => anyhow::bail!("unexpected generated migration observation"),
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Value> {
        ensure!(self.closed && self.stale.is_some(), "missing signed migration closure or quote rebuild");
        let plan = self.reference.context("missing migration campaign plan")?;
        Ok(json!({"seed":plan["seed"],"opening":plan["opening"],"postings":self.postings,
            "closing":self.postings[STEPS-1]["state"],"stale_rebuilt":true,
            "limits":METRICS.into_iter().zip(LIMITS).collect::<BTreeMap<_,_>>(),
            "funding_limits":METRICS.into_iter().zip(FUNDING_LIMITS).collect::<BTreeMap<_,_>>(),
            "reader_blake2b":hex0x(&ckb_blake2b256(include_bytes!("migration_campaign.rs"))?)}))
    }
}

fn number_from_seed(value: &Value) -> Result<String> {
    Ok(value.as_str().context("missing campaign seed")?.parse::<u64>()?.to_string())
}

pub(crate) fn compare(split: &Path, unified: &Path, destination: &Path) -> Result<()> {
    let [split, unified] = [split, unified].map(fs::read);
    let bytes = [split?, unified?];
    let [split, unified] = bytes.each_ref().map(|data| serde_json::from_slice::<Value>(data));
    let [split, unified] = [split?, unified?];
    for field in ["genesis_header_hash", "ckb_binary_hash", "compiler_binary_hash", "application_binary_hash", "replay_blake2b"] {
        ensure!(split[field].is_string() && split[field] == unified[field], "migration replay differs in {field}");
    }
    let left = &split["migration_campaign"];
    let right = &unified["migration_campaign"];
    for field in ["seed", "opening", "closing", "reader_blake2b", "limits", "funding_limits", "stale_rebuilt"] {
        ensure!(!left[field].is_null() && left[field] == right[field], "migration history differs in {field}");
    }
    let rows = left["postings"].as_array().context("missing signed split migration postings")?;
    let peer = right["postings"].as_array().context("missing signed unified migration postings")?;
    ensure!(rows.len() == STEPS && rows.len() == peer.len(), "incomplete migration histories");
    for (a, b) in rows.iter().zip(peer) {
        for field in ["command", "effect", "state"] {
            ensure!(a[field] == b[field], "migration architectures differ in signed {field}");
        }
    }
    let mut metrics = Vec::new();
    for (arch, replay, steps) in [("split", &split, rows), ("unified", &unified, peer)] {
        ensure!(
            replay["schema"] == "cellscript-finance-solvency-replay-v1"
                && replay["status"] == "passed"
                && replay["evidence_tier"] == "stateful-local-node"
                && replay["lane"] == format!("migration-campaign-{arch}"),
            "missing qualified {arch} migration replay"
        );
        let mut cost = Vec::new();
        for row in steps {
            let kind = &row["command"]["kind"];
            let rebalanced = kind == "migrate" && !row["command"]["rebalance"].is_null();
            let limits = if rebalanced || kind == "pair" { LIMITS } else { FUNDING_LIMITS };
            let [cycles, transaction, witness] = METRICS.map(|metric| number(&row[metric]));
            let measured = [cycles?, transaction?, witness?];
            ensure!(
                measured.into_iter().zip(limits).all(|(amount, limit)| amount <= limit),
                "migration exceeded the shared resource ceiling"
            );
            if kind == "migrate" {
                cost.push(json!({"withdraw":row["command"]["withdraw"],"rebalance":rebalanced,
                    "cycles":measured[0],"transaction_bytes":measured[1],"witness_bytes":measured[2]}));
            }
        }
        ensure!(cost.len() == 4, "incomplete migration resource evidence");
        metrics.push(json!({"architecture":arch,"migrations":cost}));
    }
    let [split_digest, unified_digest] = bytes.each_ref().map(|data| ckb_blake2b256(data).map(|hash| hex0x(&hash)));
    let output = json!({"schema":"cellscript-finance-migration-campaign-comparison-v1","status":"passed","seed":left["seed"],
        "split_replay":split_digest?,"unified_replay":unified_digest?,"limits":left["limits"],"funding_limits":left["funding_limits"],"metrics":metrics});
    fs::write(destination, serde_json::to_vec_pretty(&output)?).with_context(|| format!("write {}", destination.display()))
}
