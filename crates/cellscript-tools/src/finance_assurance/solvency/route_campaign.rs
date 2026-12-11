//! Independently replay generated mixed-pool split routes and their wallet funding.

use super::{
    range_campaign::{field_pair, wide},
    *,
};
use std::{io::Write, path::PathBuf, process::Stdio};

const TRADES: usize = 8;
const METRICS: [&str; 3] = ["cycles", "transaction_bytes", "witness_bytes"];
const LIMITS: [u64; 3] = [22_000_000, 24_576, 8192];
const MODEL: &str = "tests/support/finance_mixed_route_campaign.mjs";
const MATH: &str = "tests/support/finance_concentrated_reference_math.mjs";

pub(super) fn deployment(name: &str) -> bool {
    ["mixed-route-pool-code", "mixed-route-receipt-code"].iter().any(|prefix| {
        name == *prefix
            || name
                .strip_prefix(prefix)
                .and_then(|suffix| suffix.strip_prefix("-part-"))
                .is_some_and(|part| part.parse::<usize>().is_ok_and(|n| n > 1))
    })
}

struct Scope {
    assets: [String; 3],
    wallets: [String; 2],
    fixed: [String; 2],
    range: [String; 2],
    middle: usize,
}

fn identities<const N: usize>(value: &Value, width: usize) -> Result<[String; N]> {
    let strings = serde_json::from_value::<Vec<String>>(value.clone()).context("invalid campaign identity list")?;
    ensure!(strings.iter().collect::<BTreeSet<_>>().len() == N, "duplicate campaign identity");
    ensure!(
        strings.iter().all(|id| id.strip_prefix("0x").is_some_and(|bytes| bytes.len() == 2 * width && hex::decode(bytes).is_ok())),
        "malformed campaign identity"
    );
    strings.try_into().map_err(|_| anyhow::anyhow!("wrong campaign identity count"))
}

fn token(script: &packed::Script) -> String {
    hex0x(script.calc_script_hash().as_slice())
}

fn lookup<'a>(live: &'a Live, identity: &str) -> Result<(&'a packed::OutPoint, &'a Cell)> {
    let mut cells = live.iter().filter(|(_, (output, _))| output.type_().to_opt().is_some_and(|ty| token(&ty) == identity));
    let cell = cells.next().context("missing signed route pool")?;
    ensure!(cells.next().is_none(), "duplicate signed route pool");
    Ok(cell)
}

impl Scope {
    fn from_opening(case: &Value, live: &Live) -> Result<Self> {
        let assets = identities(&case["assets"], 32)?;
        let range = identities(&case["range"], 32)?;
        let mut middle = None;
        for id in &range {
            let data = &lookup(live, id)?.1 .1;
            ensure!(data.len() == 504, "wrong concentrated opening size");
            let side = usize::from(hex0x(&data[32..64]) == assets[1]);
            ensure!(
                hex0x(&data[32 * side..32 * side + 32]) == assets[1]
                    && hex0x(&data[32 * (1 - side)..32 * (1 - side) + 32]) == assets[2]
                    && middle.is_none_or(|previous| previous == side),
                "wrong range pool assets"
            );
            middle = Some(side);
        }
        Ok(Self {
            assets,
            wallets: identities(&case["owners"], 32)?,
            fixed: identities(&case["fixed"], 32)?,
            range,
            middle: middle.context("missing route middle asset")?,
        })
    }

    fn snapshot(&self, live: &Live, sheet: &Value, programs: &Programs) -> Result<Value> {
        let mut fixed = Vec::new();
        for id in &self.fixed {
            let (_, (cell, data)) = lookup(live, id)?;
            ensure!(
                programs.role(&cell.lock()) == Some("pool")
                    && data.len() == 264
                    && hex0x(&data[..32]) == *id
                    && hex0x(&data[32..64]) == self.assets[0]
                    && hex0x(&data[64..96]) == self.assets[1],
                "wrong signed constant-product account"
            );
            fixed.push(json!({"reserves":field_pair(data,208)?.map(|amount|amount.to_string()),
                "lp_supply":wide(data,240)?.to_string(),"fee_bps":word(data,192)?,"revision":word(data,256)?}));
        }
        let mut range = Vec::new();
        for id in &self.range {
            let (_, (cell, data)) = lookup(live, id)?;
            let ty = cell.type_().to_opt().context("missing range Type")?;
            ensure!(programs.role(&ty) == Some("concentrated-pool") && data.len() == 504, "wrong signed concentrated account");
            ensure!(
                [336, 368, 400].into_iter().all(|at| field_pair(data, at).is_ok_and(|v| v == [0; 2])),
                "unexpected liabilities outside the signed route fixture scope"
            );
            range.push(json!({"price":wide(data,200)?.to_string(),"tick":word(data,216)?,"liquidity":wide(data,224)?,
                "principal":field_pair(data,272)?.map(|v|v.to_string()),"fee_inventory":field_pair(data,304)?.map(|v|v.to_string()),
                "fee_growth":field_pair(data,432)?.map(|v|v.to_string()),"surplus":field_pair(data,464)?.map(|v|v.to_string()),
                "revision":word(data,496)?}));
        }
        ensure!(
            self.assets.iter().all(|asset| sheet["assets"][asset] == 1_000_000)
                && sheet["assets"].as_object().is_some_and(|assets| assets.len() == 3),
            "route assets differ from authenticated issuance"
        );
        let wallets = self
            .wallets
            .iter()
            .map(|owner| {
                self.assets
                    .iter()
                    .map(|asset| number(&sheet["wallet_assets"][asset][owner]).map(|amount| amount.to_string()))
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(json!({"middle":self.middle,"fixed":fixed,"range":range,"wallets":wallets}))
    }

    fn allocations(
        &self,
        commit: &Commit,
        command: &Value,
        live: &Live,
        programs: &Programs,
    ) -> Result<(Vec<Value>, BTreeSet<String>)> {
        let reverse = command["reverse"].as_bool().context("missing direction")?;
        let exact = command["exact_input"].as_bool().context("missing amount mode")?;
        let signer = usize::try_from(number(&command["signer"])?)?;
        let holder = self.wallets.get(signer).context("wrong route signer index")?;
        let tx = &commit.tx;
        let raw = tx.raw();
        let mut parents = BTreeSet::new();
        let mut payments = BTreeSet::new();
        let mut allocations = Vec::new();
        let axis = if reverse { [2, 1, 0] } else { [0, 1, 2] };
        let paths = commit.report["paths"].as_array().context("missing signed split paths")?;
        ensure!(paths.len() == 2 && commit.report["fresh_input_count"] == raw.inputs().len(), "invalid route shape or input count");
        let signature =
            commit.before.iter().position(|cell| token(&cell.0.lock()) == *holder).context("missing wallet signing input")?;
        let witness = tx.witnesses().get(signature).context("missing holder signature witness")?.raw_data();
        ensure!(
            hex0x(commit.before[signature].0.lock().code_hash().as_slice()) == super::super::ordered_settlement::SIGNING_CODE
                && packed::WitnessArgs::from_slice(&witness)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
            "route lacks the selected holder's standard signature"
        );

        for path in paths {
            let legs = path["legs"].as_array().context("missing signed route legs")?;
            ensure!(legs.len() == 2 && path["crossings"] == json!([]), "wrong signed route topology");
            let mut slots = [0; 2];
            let mut range_input = None;
            for (index, leg) in legs.iter().enumerate() {
                let fixed = (index == 0) != reverse;
                ensure!(
                    leg["currencies"] == json!([self.assets[axis[index]], self.assets[axis[index + 1]]]),
                    "broken route currency continuity"
                );
                let pool = leg["pool"].as_str().context("missing route pool")?;
                let family = if fixed { &self.fixed } else { &self.range };
                slots[usize::from(!fixed)] = family.iter().position(|id| id == pool).context("unknown route pool")?;
                let parent = packed::OutPoint::from_slice(&hex_field(leg, "predecessor")?)?;
                ensure!(parents.insert(hex0x(parent.as_slice())), "duplicate signed route predecessor");
                let at = raw
                    .inputs()
                    .into_iter()
                    .position(|input| input.previous_output() == parent)
                    .context("route predecessor is absent from signed inputs")?;
                let (input, old) = &commit.before[at];
                let ty = input.type_().to_opt().context("route has an untyped predecessor")?;
                let (next, (output, new)) = lookup(live, pool)?;
                ensure!(
                    token(&ty) == pool && input == output && next.tx_hash() == raw.calc_tx_hash(),
                    "reported pool identity is inconsistent with signed input or successor"
                );
                let sold = if fixed {
                    usize::from(reverse)
                } else if reverse {
                    1 - self.middle
                } else {
                    self.middle
                };
                let amounts = if fixed {
                    let move_at = |data, axis| wide(data, 208 + axis * 16);
                    let witness = tx.witnesses().get(at).context("missing composed pool witness")?.raw_data();
                    let args = packed::WitnessArgs::from_slice(&witness)?
                        .input_type()
                        .to_opt()
                        .context("missing composed swap entry")?
                        .raw_data();
                    ensure!(
                        args.starts_with(b"CSARGv1\0")
                            && word(&args, 8)? == 5 + u64::try_from(sold)? + 2 * u64::from(!exact)
                            && word(&args, 16)? == u64::try_from(at)?
                            && word(&args, 24)? == u64::from(u32::from(next.index())),
                        "signed composed swap uses a different mode or coordinates"
                    );
                    let amounts = [
                        move_at(new, sold)?.checked_sub(move_at(old, sold)?),
                        move_at(old, 1 - sold)?.checked_sub(move_at(new, 1 - sold)?),
                    ];
                    let [charged, output] = amounts;
                    let [a, b] = field_pair(&args, 32)?;
                    let ordered = if sold == 0 { [a, b] } else { [b, a] };
                    let minimum = field_pair(&args, 80)?;
                    ensure!(
                        Some(ordered[0]) == charged
                            && if exact {
                                ordered[1] == 0 && minimum[sold] == 0 && Some(minimum[1 - sold]) == output
                            } else {
                                Some(ordered[1]) == output && minimum == [0; 2]
                            },
                        "signed composed swap amount bounds differ from the settled leg"
                    );
                    amounts
                } else {
                    ensure!(
                        old.len() == 504
                            && new.len() == 504
                            && old[240..272] == new[240..272]
                            && leg["tick_root"] == hex0x(&old[240..272])
                            && path["tick_successor"] == leg["tick_root"],
                        "signed in-range swap changed its tick root"
                    );
                    let reserve = |data, axis| -> Result<u128> { Ok(wide(data, 272 + 16 * axis)? + wide(data, 304 + 16 * axis)?) };
                    let amounts = [
                        reserve(new, sold)?.checked_sub(reserve(old, sold)?),
                        reserve(old, 1 - sold)?.checked_sub(reserve(new, 1 - sold)?),
                    ];
                    let receipt = raw
                        .outputs()
                        .into_iter()
                        .zip(raw.outputs_data())
                        .filter(|(output, _)| {
                            output.type_().to_opt().is_some_and(|ty| programs.role(&ty) == Some("concentrated-swap"))
                        })
                        .map(|(output, data)| (output, data.raw_data()))
                        .filter(|(_, data)| data.len() == 104 && &data[..32] == ty.calc_script_hash().as_slice())
                        .collect::<Vec<_>>();
                    ensure!(
                        receipt.len() == 1 && token(&receipt[0].0.lock()) == *holder,
                        "receipt does not belong to the route signer"
                    );
                    let data = &receipt[0].1;
                    let specified = if exact { 0 } else { 1 };
                    ensure!(
                        hex0x(&data[32..64]) == *holder
                            && word(data, 64)? == u64::try_from(sold)? + 2 * u64::from(!exact)
                            && Some(u128::from(word(data, 72)?)) == amounts[specified]
                            && Some(u128::from(word(data, 80)?)) == amounts[1 - specified]
                            && wide(data, 88)? == [2_851_554_886, 6_469_012_454][sold],
                        "signed range receipt differs from its settled terms"
                    );
                    range_input = Some((at, axis[index], amounts[0].context("negative signed range input")?));
                    amounts
                };
                let [paid, got] = amounts;
                ensure!(
                    leg["amounts"]
                        == json!([paid.context("negative signed pool input")?, got.context("negative signed pool output")?]),
                    "reported leg amounts differ from signed reserve movements"
                );
            }
            ensure!(legs[0]["amounts"][1] == legs[1]["amounts"][0], "signed route did not settle all intermediate units");
            let (at, asset, gross) = range_input.context("missing range funding role")?;
            let payment = raw.inputs().get(at + 3).context("missing separate range wallet input")?.previous_output();
            let funding = &commit.before[at + 3];
            let observation = &path["range_funding"];
            let amount = wide(&funding.1, 0)?;
            ensure!(
                payments.insert(payment.clone())
                    && token(&funding.0.lock()) == *holder
                    && funding.1.len() == 16
                    && funding.0.type_().to_opt().is_some_and(|ty| token(&ty) == self.assets[asset])
                    && amount >= gross
                    && observation["out_point"] == hex0x(payment.as_slice())
                    && observation["asset"] == self.assets[asset]
                    && observation["value"].as_str().and_then(|value| value.parse().ok()) == Some(amount)
                    && observation["gross_input"] == json!(gross),
                "route funded a concentrated leg from the wrong wallet Cell"
            );
            let share = if exact { &legs[0]["amounts"][0] } else { &legs[1]["amounts"][1] };
            allocations.push(json!({"fixed":slots[0],"range":slots[1],"share":share}));
        }
        Ok((allocations, parents))
    }
}

struct Commit {
    name: String,
    tx: packed::Transaction,
    before: Vec<Cell>,
    report: Value,
}

pub(super) struct Campaign {
    model: PathBuf,
    seed: Option<String>,
    commands: Vec<Value>,
    opening: Value,
    scope: Option<Scope>,
    state: Value,
    pending: Option<Commit>,
    parents: BTreeSet<String>,
    signed: BTreeSet<String>,
    stale: Option<Value>,
    postings: Vec<Value>,
    closed: bool,
}

impl Campaign {
    pub(super) fn new(root: &Path, report: &Value) -> Result<Self> {
        for (source, bytes) in [
            (MODEL, include_bytes!("../../../../../tests/support/finance_mixed_route_campaign.mjs").as_slice()),
            (MATH, include_bytes!("../../../../../tests/support/finance_concentrated_reference_math.mjs").as_slice()),
        ] {
            ensure!(
                report["application_compiled_source_hashes"][source] == hex0x(&ckb_blake2b256(bytes)?)
                    && fs::read(root.join(source))? == bytes,
                "mixed-route oracle source differs from archived application"
            );
        }
        Ok(Self {
            model: root.join(MODEL),
            seed: None,
            commands: vec![],
            opening: Value::Null,
            scope: None,
            state: Value::Null,
            pending: None,
            parents: BTreeSet::new(),
            signed: BTreeSet::new(),
            stale: None,
            postings: vec![],
            closed: false,
        })
    }

    fn oracle(&self, input: &Value) -> Result<Value> {
        let mut node =
            Command::new("node").arg(&self.model).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let mut pipe = node.stdin.take().context("missing route reference stdin")?;
        pipe.write_all(&serde_json::to_vec(input)?)?;
        drop(pipe);
        let output = node.wait_with_output()?;
        ensure!(output.status.success(), "independent route oracle: {}", String::from_utf8_lossy(&output.stderr));
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    pub(super) fn committed(&mut self, name: &str, dev: &Value, arc: &Value, tx: &packed::Transaction) -> Result<()> {
        let id = hex0x(tx.raw().calc_tx_hash().as_slice());
        ensure!(self.signed.insert(id.clone()), "duplicate route campaign transaction");
        if self.scope.is_none() {
            ensure!(!name.starts_with("route-campaign-trade-"), "settlement precedes campaign opening");
            return Ok(());
        }
        ensure!(
            self.pending.is_none() && name == format!("route-campaign-trade-{:02}", self.postings.len()) && !self.closed,
            "unexpected route campaign commitment"
        );
        ensure!(self.stale.as_ref().is_none_or(|stale| stale["original_hash"] != id), "abandoned quote was submitted");
        let economics = |case: &Value| {
            let mut route = case["mixed_split_route"].clone();
            if let Some(fields) = route.as_object_mut() {
                fields.remove("reference_block");
            }
            for path in route["paths"].as_array_mut().into_iter().flatten() {
                if let Some(fields) = path.as_object_mut() {
                    fields.remove("checkpoint_recovery");
                    fields.remove("successor_checkpoint_recovery");
                }
            }
            route
        };
        ensure!(economics(dev) == economics(arc), "paired signed route projections differ");
        for case in [dev, arc] {
            let reference = &case["mixed_split_route"]["reference_block"];
            ensure!(
                hex_field(reference, "hash")?.len() == 32
                    && number(&reference["height"])? < number(&case["commitment"]["block_number"])?,
                "route quote has no earlier confirmed reference"
            );
        }
        self.pending = Some(Commit {
            name: name.to_owned(),
            tx: tx.clone(),
            before: observed_inputs(&tx.raw(), dev)?,
            report: dev["mixed_split_route"].clone(),
        });
        Ok(())
    }

    pub(super) fn observe(&mut self, dev: &Value, arc: &Value, live: &Live, step: &Value, programs: &Programs) -> Result<()> {
        ensure!(dev == arc && !self.closed, "paired route campaign observations differ or follow closure");
        let sheet = &step["accounts"];
        match dev["case"].as_str() {
            Some("route-campaign-opening") => {
                ensure!(self.scope.is_none() && step["case"] == "mixed-split-wallet-funding", "campaign opening is out of order");
                let scope = Scope::from_opening(dev, live)?;
                let state = scope.snapshot(live, sheet, programs)?;
                let seed = dev["seed"].as_str().context("missing route seed")?.parse::<u64>()?.to_string();
                let plan = self.oracle(&json!({"seed":seed,"middle":scope.middle}))?;
                ensure!(
                    plan["state"] == state && dev["state"] == state && plan["commands"] == dev["commands"],
                    "wrong generated route opening"
                );
                self.commands = plan["commands"].as_array().context("missing generated route commands")?.clone();
                ensure!(self.commands.len() == TRADES, "wrong campaign plan extent");
                self.seed = Some(seed);
                self.opening = state.clone();
                self.state = state;
                self.scope = Some(scope);
            }
            Some("route-campaign-posting") => {
                let scope = self.scope.as_ref().context("route posting precedes opening")?;
                let pending = self.pending.take().context("missing current signed route commitment")?;
                let index = self.postings.len();
                let command = self.commands.get(index).context("unknown generated route command")?;
                ensure!(
                    dev["signed_case"] == pending.name && dev["command"] == *command && step["case"] == pending.name,
                    "posting is bound to a different command or commitment"
                );
                let (allocations, parents) = scope.allocations(&pending, command, live, programs)?;
                let result = self.oracle(&json!({"state":self.state,"command":command,"allocations":allocations}))?;
                let state = scope.snapshot(live, sheet, programs)?;
                let signer = usize::try_from(number(&command["signer"])?)?;
                let holder = scope.wallets.get(signer).context("unknown generated signer")?;
                ensure!(
                    result["state"] == state
                        && dev["posting"] == json!({"holder":holder,"model":result})
                        && pending.report["amounts"] == result["amounts"]
                        && pending.report["intermediate_required"] == result["intermediate"]
                        && pending.report["wallet_before"] == self.state["wallets"][signer]
                        && pending.report["wallet_after"] == state["wallets"][signer],
                    "signed route posting differs from independently computed state"
                );
                let amount = number(&command["amount"])?;
                let limit = number(&command["limit"])?;
                let [max, min] = if command["exact_input"] == true { [amount, limit] } else { [limit, amount] };
                let search = &pending.report["search"];
                ensure!(
                    pending.report["maximum_input"] == max
                        && pending.report["minimum_output"] == min
                        && search["examined"] == 2 * (amount - 1)
                        && search["sampled_partitions"] == false
                        && search["budget_exhausted"] == false
                        && search["path_discovery_truncated"] == false,
                    "signed route changed order bounds or lacked exhaustive partition evidence"
                );
                ensure!(index != 1 || self.stale.is_some(), "replayed route omitted the stale original");
                for (metric, limit) in METRICS.into_iter().zip(LIMITS) {
                    ensure!(number(&step[metric])? <= limit, "signed route exceeded {metric} limit");
                }
                self.postings.push(json!({"command":command,"effect":result,"cycles":step["cycles"],
                    "transaction_bytes":step["transaction_bytes"],"witness_bytes":step["witness_bytes"]}));
                self.parents = parents;
                self.state = state;
            }
            Some("route-campaign-stale") => {
                ensure!(
                    self.postings.len() == 1 && self.pending.is_none() && self.stale.is_none(),
                    "misplaced stale route observation"
                );
                let old = identities::<4>(&dev["old_predecessors"], packed::OutPoint::TOTAL_SIZE)?;
                ensure!(
                    BTreeSet::from(old) == self.parents
                        && hex_field(dev, "original_hash")?.len() == 32
                        && !self.signed.contains(dev["original_hash"].as_str().context("missing abandoned hash")?)
                        && number(&dev["earlier_height"])? < number(&dev["later_height"])?
                        && dev["original_signed"] == false
                        && dev["original_submitted"] == false
                        && dev["old_amounts"][1] == self.commands[1]["amount"]
                        && number(&dev["old_amounts"][0])? <= number(&self.commands[1]["limit"])?,
                    "abandoned route did not bind the spent predecessors or original terms"
                );
                self.stale = Some(dev.clone());
            }
            Some("route-campaign-closing") => {
                ensure!(
                    self.postings.len() == TRADES && self.state == dev["state"] && self.pending.is_none(),
                    "incomplete signed route closure"
                );
                self.closed = true;
            }
            _ => anyhow::bail!("unexpected generated route observation"),
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<Value> {
        ensure!(self.closed, "missing generated route closure");
        let stale = self.stale.context("missing stale quote retirement")?;
        Ok(json!({"seed":self.seed,"opening":self.opening,"postings":self.postings,"closing":self.state,
            "abandoned":stale,"limits":METRICS.into_iter().zip(LIMITS).collect::<BTreeMap<_,_>>(),
            "reader_blake2b":hex0x(&ckb_blake2b256(include_bytes!("route_campaign.rs"))?)}))
    }
}

fn canonical(history: &Value) -> Result<String> {
    let mut variants = Vec::new();
    for fixed in 0..2 {
        for range in 0..2 {
            let normalize = |state: &Value| {
                json!({"fixed":[state["fixed"][fixed],state["fixed"][1-fixed]],
                    "range":[state["range"][range],state["range"][1-range]],"middle":state["middle"],"wallets":state["wallets"]})
            };
            let mut postings = Vec::new();
            for posting in history["postings"].as_array().context("missing route postings")? {
                let effect = &posting["effect"];
                let mut branches = Vec::new();
                for path in effect["paths"].as_array().context("missing route paths")? {
                    branches
                        .push(json!({"fixed":number(&path["fixed"])? ^ fixed as u64,"range":number(&path["range"])? ^ range as u64,
                        "legs":path["legs"]}));
                }
                branches.sort_by_key(|path| path["fixed"].as_u64());
                postings.push(json!({"command":posting["command"],"amounts":effect["amounts"],"intermediate":effect["intermediate"],
                    "paths":branches,"state":normalize(&effect["state"])}));
            }
            variants.push(serde_json::to_string(&json!({"opening":normalize(&history["opening"]),"postings":postings,
                "closing":normalize(&history["closing"]),"abandoned_amounts":history["abandoned"]["old_amounts"]}))?);
        }
    }
    variants.into_iter().min().context("missing route economics")
}

pub(crate) fn compare(split: &Path, unified: &Path, destination: &Path) -> Result<()> {
    let [split, unified] = [split, unified].map(fs::read);
    let bytes = [split?, unified?];
    let [split, unified] = bytes.each_ref().map(|data| serde_json::from_slice::<Value>(data));
    let [split, unified] = [split?, unified?];
    for field in ["genesis_header_hash", "ckb_binary_hash", "compiler_binary_hash", "application_binary_hash", "replay_blake2b"] {
        ensure!(split[field].is_string() && split[field] == unified[field], "route replay identities differ in {field}");
    }
    let x = &split["route_campaign"];
    let y = &unified["route_campaign"];
    for field in ["seed", "reader_blake2b", "limits"] {
        ensure!(!x[field].is_null() && x[field] == y[field], "route campaigns differ in {field}");
    }
    ensure!(canonical(x)? == canonical(y)?, "route architectures differ in their signed economic histories");
    let mut metrics = Vec::new();
    for (architecture, replay) in [("split", &split), ("unified", &unified)] {
        ensure!(
            replay["schema"] == "cellscript-finance-solvency-replay-v1"
                && replay["status"] == "passed"
                && replay["evidence_tier"] == "stateful-local-node"
                && replay["lane"] == format!("route-campaign-{architecture}"),
            "missing qualified {architecture} route campaign"
        );
        let campaign = &replay["route_campaign"];
        let rows = campaign["postings"].as_array().context("missing signed route postings")?;
        ensure!(rows.len() == TRADES, "incomplete signed route campaign");
        let mut sum = 0;
        let mut peaks = [0; 3];
        for row in rows {
            for (index, (metric, limit)) in METRICS.into_iter().zip(LIMITS).enumerate() {
                let value = number(&row[metric])?;
                ensure!(value <= limit && campaign["limits"][metric] == limit, "signed route exceeded shared {metric} limit");
                peaks[index] = peaks[index].max(value);
                if index == 0 {
                    sum += value;
                }
            }
        }
        metrics.push(json!({"architecture":architecture,"trades":rows.len(),"total_cycles":sum,
            "peak_cycles":peaks[0],"peak_transaction_bytes":peaks[1],"peak_witness_bytes":peaks[2]}));
    }
    let digests = bytes.each_ref().map(|data| ckb_blake2b256(data).map(|hash| hex0x(&hash)));
    let [split, unified] = digests;
    let report = json!({"schema":"cellscript-finance-route-campaign-comparison-v1","status":"passed","seed":x["seed"],
        "split_replay":split?,"unified_replay":unified?,"limits":x["limits"],"metrics":metrics});
    fs::write(destination, serde_json::to_vec_pretty(&report)?).with_context(|| format!("write {}", destination.display()))
}
