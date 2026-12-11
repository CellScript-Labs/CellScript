//! Check the generated lifecycle postings against their signed live Cells.

use super::*;
use accounts::{asset_amount, occupied};

#[derive(Default)]
pub(super) struct Campaign {
    plan: Option<Value>,
    next: usize,
    closed: usize,
    holders: Vec<Holder>,
    latest: Option<(String, packed::Transaction)>,
    closing: Option<[Cell; 2]>,
}

struct Holder {
    lock: packed::Script,
    native: Vec<packed::OutPoint>,
    token: Vec<packed::OutPoint>,
    tickets: [Option<packed::OutPoint>; 2],
    lp: Option<packed::OutPoint>,
    opening: [u128; 2],
}

impl Holder {
    fn new(lock: packed::Script, native: packed::OutPoint, ticket: packed::OutPoint) -> Self {
        Self { lock, native: vec![native], token: Vec::new(), tickets: [Some(ticket), None], lp: None, opening: [0; 2] }
    }

    fn observe(&self, live: &Live, programs: &Programs, label: u8) -> Result<Value> {
        let get = |point| -> Result<&Cell> {
            let cell = live.get(point).context("tracked wallet or Claim Cell was spent")?;
            ensure!(cell.0.lock() == self.lock, "tracked balance changed owner");
            Ok(cell)
        };
        let mut wallet = [0, 0];
        for point in &self.native {
            let cell = get(point)?;
            ensure!(cell.0.type_().is_none() && cell.1.is_empty(), "tracked native payment envelope differs");
            wallet[0] += capacity(cell) - occupied(cell)?;
        }
        for point in &self.token {
            let cell = get(point)?;
            ensure!(
                cell.1.len() == 16 && cell.0.type_().to_opt().as_ref().and_then(|ty| programs.role(ty)) == Some("asset"),
                "tracked token payment envelope differs"
            );
            wallet[1] += asset_amount(cell)?;
        }
        let ticket = |side: usize| -> Result<u128> {
            self.tickets[side].as_ref().map_or(Ok(0), |point| {
                let cell = get(point)?;
                ensure!(
                    cell.1.len() == 16 && cell.0.type_().to_opt().as_ref().and_then(|ty| programs.role(ty)) == Some("claims"),
                    "tracked Claim ticket envelope differs"
                );
                reserve_amount(&cell.1)
            })
        };
        let shares = self.lp.as_ref().map_or(Ok::<_, anyhow::Error>(0), |point| {
            let cell = get(point)?;
            ensure!(cell.0.type_().to_opt().as_ref().and_then(|ty| programs.role(ty)) == Some("lp"), "tracked LP share Type differs");
            reserve_amount(&cell.1)
        })?;
        let delta = [0, 1].map(|side| wallet[side] as i128 - self.opening[side] as i128);
        Ok(json!({"owner":label,"wallet":wallet,"wallet_delta":delta,"claim_backing":[ticket(0)?,ticket(1)?],"shares":shares}))
    }
}

impl Campaign {
    pub(super) fn committed(
        &mut self,
        name: &str,
        case: &Value,
        tx: &packed::Transaction,
        live: &Live,
        programs: &Programs,
    ) -> Result<()> {
        let raw = tx.raw();
        let hash = raw.calc_tx_hash();
        let point = |slot| packed::OutPoint::new(hash.clone(), slot);
        match name {
            "deposit-native-ckb-and-issue-claims" => {
                ensure!(self.holders.len() < 2, "unexpected additional native campaign Claim origin");
                let lock = live.get(&point(1)).context("missing issued native Claim ticket")?.0.lock();
                ensure!(self.holders.iter().all(|holder| holder.lock != lock), "two campaign holders share a Lock");
                self.holders.push(Holder::new(lock, point(2), point(1)));
            }
            "claims-deposit-real-asset-and-mint" => {
                let holder = self.holders.last_mut().context("typed Claim issuance preceded native issuance")?;
                ensure!(holder.tickets[1].is_none(), "duplicate typed Claim issuance");
                holder.token.push(point(3));
                holder.tickets[1] = Some(point(2));
                let row = holder.observe(live, programs, 0)?;
                holder.opening = pair(&row["wallet"])?;
                ensure!(pair(&row["claim_backing"])? == [25_000_000_000, 250_000], "signed opening Claim backing differs");
            }
            _ => {}
        }
        if name.starts_with("native-campaign-close-") {
            let holder = self.holders.get(self.closed).context("unexpected Claim closing transaction")?;
            let signed = observed_inputs(&raw, case)?;
            let claim = |side: usize, slot: usize| -> Result<Cell> {
                let point = raw.inputs().get(slot).context("missing closing Claim input")?.previous_output();
                ensure!(holder.tickets[side].as_ref() == Some(&point), "signed closure spends a different Claim");
                signed.get(slot).cloned().context("missing signed closing Claim")
            };
            self.closing = Some([claim(0, 1)?, claim(1, 5)?]);
        }
        if name.starts_with("native-campaign-") {
            ensure!(self.latest.is_none(), "generated transaction lacks its preceding posting");
            self.latest = Some((name.to_owned(), tx.clone()));
        }
        Ok(())
    }

    pub(super) fn observe(&mut self, case: &Value, live: &Live, programs: &Programs, steps: &[Value]) -> Result<()> {
        match case["case"].as_str() {
            Some("native-campaign-plan") => {
                let plan = &case["plan"];
                ensure!(
                    self.plan.is_none()
                        && plan["seed"].as_u64().is_some()
                        && plan["commands"].as_array().is_some_and(|commands| commands.len() == 28),
                    "missing or invalid native campaign plan"
                );
                self.plan = Some(plan.clone());
            }
            Some("native-campaign-posting") => self.posting(case, live, programs, steps.last().context("missing signed posting")?)?,
            Some("native-campaign-closing") => {
                self.close(&case["closing"], live, programs, steps.last().context("missing signed closing accounts")?)?
            }
            _ => {}
        }
        Ok(())
    }

    fn posting(&mut self, case: &Value, live: &Live, programs: &Programs, step: &Value) -> Result<()> {
        let command = &case["command"];
        let plan = self.plan.as_ref().context("native posting precedes plan")?;
        ensure!(plan["commands"].get(self.next) == Some(command) && command["id"] == self.next, "native posting differs from plan");
        let tx = self.take_transaction(&format!("native-campaign-step-{:02}", self.next))?;
        let point = successors(&tx);
        let index = usize::try_from(number(&command["owner"])?)?;
        let holder = self.holders.get_mut(index).context("unknown generated campaign holder")?;
        let operation = command["operation"].as_str().context("missing generated operation")?;
        let selector = match operation {
            "exact_input" | "exact_output" => {
                if command["native_sold"].as_bool().context("missing generated swap direction")? {
                    holder.token.push(point(1));
                    holder.tickets[0] = Some(point(2));
                    (if operation == "exact_input" { 5 } else { 7 }, 2, 3)
                } else {
                    holder.native.push(point(2));
                    holder.tickets[1] = Some(point(3));
                    (if operation == "exact_input" { 6 } else { 8 }, 3, 4)
                }
            }
            "deposit" | "donate" => {
                *holder.native.first_mut().context("missing native wallet change")? = point(3);
                *holder.token.first_mut().context("missing token wallet change")? = point(4);
                if command["operation"] == "deposit" {
                    holder.lp = Some(point(5));
                    (3, 0, 0)
                } else {
                    (12, 0, 0)
                }
            }
            "withdraw" => {
                holder.native.push(point(3));
                holder.token.push(point(4));
                holder.lp = None;
                (4, 0, 0)
            }
            _ => anyhow::bail!("unsupported generated operation"),
        };
        check_witness(&tx, selector, command, &case["quote"], &holder.lock)?;
        let observed = &case["observed"];
        let sheet = &step["accounts"];
        let owners = self
            .holders
            .iter()
            .enumerate()
            .map(|(index, holder)| holder.observe(live, programs, 0x61 + index as u8))
            .collect::<Result<Vec<_>>>()?;
        let reserves = only_value(&sheet["legacy_pool_reserves"])?;
        let supply = only_value(&sheet["share_supply"])?;
        only_value(&sheet["assets"])?;
        let [native, token] = pair(reserves)?;
        let quote = &case["quote"];
        let matches_quote = |field: &str, amount: u128| quote[field].as_str().and_then(|text| text.parse().ok()) == Some(amount);
        ensure!(
            observed["owners"] == json!(owners)
                && observed["reserves"] == *reserves
                && observed["share_supply"] == *supply
                && u128::from(number(&sheet["native_pool_principal_shannons"])?) == native
                && matches_quote("a", native)
                && matches_quote("b", token)
                && matches_quote("supply", supply.as_u64().context("LP supply")?.into()),
            "signed pool or owner balances differ from generated posting"
        );
        self.next += 1;
        Ok(())
    }

    fn close(&mut self, closing: &Value, live: &Live, programs: &Programs, step: &Value) -> Result<()> {
        ensure!(self.next == 28, "Claim closure occurred before the generated plan completed");
        let tx = self.take_transaction(&format!("native-campaign-close-{}", self.closed))?;
        let point = successors(&tx);
        let holder = self.holders.get_mut(self.closed).context("too many native campaign closures")?;
        ensure!(holder.lp.is_none(), "holder retained LP shares at Claim closure");
        let signed = self.closing.take().context("missing signed closing Claims")?;
        let mut refunds = [0, 0];
        let mut redeemed = [0, 0];
        for (index, (payment, refund)) in [(1, 2), (5, 6)].into_iter().enumerate() {
            let (ticket, data) = &signed[index];
            let identity = ticket.type_().to_opt().context("missing spent Claim Type")?.args().raw_data();
            let vault = &step["accounts"]["claim_vaults"][hex0x(&identity)];
            ensure!(vault["supply"] == 0, "signed closure did not zero its own Claim vault");
            let cell = live.get(&point(refund)).context("missing Claim storage refund")?;
            refunds[index] = capacity(cell);
            ensure!(
                cell.0.lock() == holder.lock
                    && cell.0.type_().is_none()
                    && cell.1.is_empty()
                    && refunds[index] == capacity(&signed[index]),
                "Claim storage refund differs from the spent ticket"
            );
            let payout = live.get(&point(payment)).context("missing signed closing payout")?;
            redeemed[index] = if index == 0 { capacity(payout) - occupied(payout)? } else { asset_amount(payout)? };
            ensure!(redeemed[index] == reserve_amount(data)?, "signed closing payout differs from the spent Claim");
            ensure!(holder.tickets[index].take().is_some(), "holder had no Claim to close");
            if index == 0 {
                holder.native.push(point(payment));
            } else {
                holder.token.push(point(payment));
            }
        }
        let owner = holder.observe(live, programs, 0x61 + self.closed as u8)?;
        ensure!(
            closing["wallet"] == owner["wallet"]
                && closing["owner"] == owner["owner"]
                && closing["wallet_delta"] == owner["wallet_delta"]
                && closing["claim_backing"] == owner["claim_backing"]
                && closing["redeemed"] == json!(redeemed)
                && closing["claim_storage_refunds"] == json!(refunds)
                && closing["retained_lp"] == owner["shares"],
            "signed closing balances differ from generated posting"
        );
        self.closed += 1;
        Ok(())
    }

    fn take_transaction(&mut self, expected: &str) -> Result<packed::Transaction> {
        let (name, tx) = self.latest.take().context("generated posting has no signed transaction")?;
        ensure!(name == expected, "generated posting identifies the wrong signed transaction");
        Ok(tx)
    }

    pub(super) fn finish(self) -> Result<Value> {
        ensure!(self.next == 28 && self.closed == 2 && self.latest.is_none(), "generated lifecycle archive is incomplete");
        Ok(json!({"plan":self.plan,"signed_postings":self.next,"signed_atomic_closures":self.closed}))
    }
}

fn successors(tx: &packed::Transaction) -> impl Fn(u32) -> packed::OutPoint + use<> {
    let hash = tx.raw().calc_tx_hash();
    move |slot| packed::OutPoint::new(hash.clone(), slot)
}

fn check_witness(
    tx: &packed::Transaction,
    (mode, input, output): (u64, u64, u64),
    command: &Value,
    quote: &Value,
    lock: &packed::Script,
) -> Result<()> {
    let witness = tx.witnesses().get(usize::try_from(input)?).context("missing pool Lock witness")?;
    let args = packed::WitnessArgs::from_slice(&witness.raw_data())?;
    let entry = args.input_type().to_opt().context("missing pool entry arguments")?.raw_data();
    ensure!(
        entry.len() == 144
            && entry.starts_with(b"CSARGv1\0")
            && (word(&entry, 8)?, word(&entry, 16)?, word(&entry, 24)?) == (mode, input, output),
        "signed pool entry selector differs from generated operation"
    );
    let requested = || number(&command["amount"]).map(u128::from);
    let terms = match mode {
        3 => [800_000_000, 20_000, 1, 0, 0],
        4 => [0, 0, quote["burned"].as_str().context("missing quoted share burn")?.parse()?, 1, 1],
        5 => [requested()?, 0, 0, 0, 1],
        6 => [0, requested()?, 0, 1, 0],
        7 => [1_600_000_000, requested()?, 0, 0, 0],
        8 => [requested()?, 20_000, 0, 0, 0],
        12 => [number(&command["native"])?.into(), number(&command["token"])?.into(), 0, 0, 0],
        _ => anyhow::bail!("unknown generated campaign entry mode"),
    };
    for (index, amount) in terms.into_iter().enumerate() {
        ensure!(reserve_amount(&entry[32 + index * 16..])? == amount, "signed pool entry amount differs from generated operation");
    }
    let owner = if input == 0 { lock.calc_script_hash() } else { packed::Byte32::default() };
    ensure!(&entry[112..] == owner.as_slice(), "signed pool entry owner differs from generated operation");
    Ok(())
}

fn pair(values: &Value) -> Result<[u128; 2]> {
    Ok([number(&values[0])?.into(), number(&values[1])?.into()])
}

fn only_value(map: &Value) -> Result<&Value> {
    let map = map.as_object().context("missing generated account map")?;
    ensure!(map.len() == 1, "generated campaign requires one pool and share class");
    map.values().next().context("missing generated account")
}
