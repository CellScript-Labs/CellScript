//! Independently reconcile the ordered wallet and custody effects of each signed pair.

use super::*;

#[path = "range_extension_campaign_node.rs"]
mod campaign;
pub(in crate::finance_assurance) use campaign::check as check_campaign;

const SEED_SECOND: &str = "range-extension-seed-second-trader";
const OPPOSITE: &str = "range-extension-pair-opposite";
const ORDERED: &str = "range-extension-pair-ordered-backing";
const WALLET_FIRST: &str = "range-mixed-extension-wallet-first";
const CLAIM_FIRST: &str = "range-mixed-extension-claim-first";
const HEADER: usize = 224;
const STEP: usize = 1066;
const LIMIT: u128 = 1_000_000_000_000;

const REJECTIONS: [(&str, &[&str], i64); 6] = [
    ("range-extension-pair-rejects-second-cap", &["concentrated-swap", "concentrated-extension"], 5),
    ("range-extension-pair-rejects-second-rate", &["concentrated-swap"], 5),
    ("range-extension-pair-rejects-diverted-payout", &["concentrated-swap"], 47),
    ("range-extension-pair-rejects-early-rebate", &["concentrated-extension"], 5),
    ("range-fee-rejects-governor-change", &["concentrated-fee-policy"], 47),
    ("range-treasury-rejects-excess-collection", &["concentrated-swap"], 5),
];

const MIXED_REJECTIONS: [(&str, &[&str], i64); 6] = [
    ("range-mixed-extension-rejects-claim-cap", &["concentrated-swap", "concentrated-extension"], 5),
    ("range-mixed-extension-rejects-diverted-rebate", &["concentrated-extension"], 47),
    ("range-mixed-extension-rejects-second-rate", &["concentrated-swap", "concentrated-extension"], 5),
    ("range-mixed-extension-rejects-early-rebate", &["concentrated-extension"], 5),
    ("range-fee-rejects-governor-change", &["concentrated-fee-policy"], 47),
    ("range-treasury-rejects-excess-collection", &["concentrated-swap"], 5),
];

fn tape(tx: &packed::Transaction, index: usize) -> Result<ckb_types::bytes::Bytes> {
    let proof = witness_args(tx, index)?.output_type().to_opt().context("missing two-owner extension proof")?.raw_data();
    ensure!(proof.len() > HEADER && (proof.len() - HEADER).is_multiple_of(STEP), "invalid pair witness extent");
    let first_steps = usize::try_from(word(&proof, 0)?)?;
    let slots = (proof.len() - HEADER) / STEP;
    ensure!((1..=8).contains(&first_steps) && slots > first_steps && slots - first_steps <= 8, "invalid pair step partition");
    Ok(proof)
}

fn trade(
    case: &Value,
    previous: &Value,
    previous_wallets: (&Value, [usize; 4]),
    policy: &Policy,
    ledger: &mut extension::Ledger,
    report: &Value,
) -> Result<Value> {
    let tx = signed(case)?;
    let raw = tx.raw();
    require_policy(&raw, policy)?;
    ensure!(raw.inputs().len() == 11 && raw.outputs().len() == 12 && raw.outputs_data().len() == 12, "unexpected pair layout");
    let before = signed(previous)?.raw();
    let (wallet_case, slots) = previous_wallets;
    let wallet = signed(wallet_case)?.raw();
    let inputs = resolved_inputs(case, &raw)?;
    for (index, (predecessor, slot)) in
        [(&before, 0), (&before, 1), (&before, 2)].into_iter().chain(slots.into_iter().map(|slot| (&wallet, slot))).enumerate()
    {
        ensure!(
            raw.inputs()
                .get(index)
                .is_some_and(|input| input.previous_output() == packed::OutPoint::new(predecessor.calc_tx_hash(), slot as u32))
                && predecessor.outputs().get(slot).as_ref() == Some(&inputs[index].0)
                && predecessor.outputs_data().get(slot).is_some_and(|data| data.raw_data().as_ref() == inputs[index].1),
            "pair did not spend the live pool and both separately funded wallets"
        );
    }
    let tx_data = |index| -> Result<_> { Ok(raw.outputs_data().get(index).context("missing pair output data")?.raw_data()) };
    let [owner_a, owner_b] = [inputs[3].0.lock(), inputs[5].0.lock()];
    let receipt = raw.outputs().get(3).context("missing pair receipt output")?;
    let command = tx_data(3)?;
    ensure!(
        command.len() == 104
            && command[..32] == *ledger.pool.as_slice()
            && command[32..64] == *owner_a.calc_script_hash().as_slice()
            && receipt.lock() == owner_a
            && owner_a != owner_b,
        "pair receipt failed to bind two distinct owner scopes"
    );
    let proof = tape(&tx, 12)?;
    let modes = [word(&command, 64)?, word(&proof, 16)?];
    ensure!((60..=63).contains(&modes[0]) && modes[1] <= 3, "unexpected pair mode");
    let sold = modes.map(|mode| usize::from(!mode.is_multiple_of(2)));
    let rates = [word(&proof, 128)?, word(&proof, 136)?];
    let treasury = policy.treasury.context("missing pair treasury terms")?;
    ensure!(
        word(&proof, 120)? == policy.revision
            && word(&proof, 144)? == treasury.share
            && rates == modes.map(|mode| policy.rates[usize::from(mode % 4 >= 2)]),
        "each order must use its authenticated rate and common treasury revision"
    );
    let opening_vault = ledger.balance;
    let (upfront, rebates) = ledger.pair(&tx, &inputs, sold, &proof, (0, 3, 7, 8))?;
    let mut opening_wallets = [[0; 2]; 2];
    let mut closing_wallets = [[0; 2]; 2];
    let mut amounts = [[0; 2]; 2];
    for (order, owner) in [owner_a, owner_b].iter().enumerate() {
        let start = 3 + order * 2;
        ensure!(
            owner.hash_type().as_slice() == [4]
                && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
                && witness_args(&tx, start)?.lock().to_opt().is_some_and(|signature| signature.raw_data().len() == 65),
            "pair order lacks its own standard wallet signature"
        );
        for (asset, script) in ledger.assets.iter().enumerate() {
            let (opening, data) = &inputs[start + asset];
            let closing = raw.outputs().get(start + asset + 1).context("missing pair wallet output")?;
            let paid = tx_data(start + asset + 1)?;
            ensure!(
                opening.lock() == *owner
                    && closing.lock() == *owner
                    && (asset != sold[order] || opening.capacity() == closing.capacity())
                    && opening.type_().to_opt().as_ref() == Some(script)
                    && data.len() == 16
                    && if paid.is_empty() {
                        closing.type_().is_none()
                    } else {
                        closing.type_().to_opt().as_ref() == Some(script) && paid.len() == 16
                    },
                "pair wallet exchanged ownership or asset"
            );
            let open = reserve_amount(data)?;
            let close = if paid.is_empty() { 0 } else { reserve_amount(&paid)? };
            let opening_word = if order == 0 { 56 } else { 88 };
            ensure!(
                open == reserve_amount(&proof[opening_word + 16 * asset..])? && open <= LIMIT && close <= LIMIT,
                "signed wallet amounts differ from the ordered opening"
            );
            opening_wallets[order][asset] = open;
            closing_wallets[order][asset] = close;
        }
        let side = sold[order];
        let [debit, payment] = [
            u128::from(word(&proof, 184 + 32 * order)?),
            closing_wallets[order][1 - side].checked_sub(opening_wallets[order][1 - side]).context("pair purchased asset fell")?,
        ];
        let (specified, limit) =
            if order == 0 { (word(&command, 72)?, word(&command, 80)?) } else { (word(&proof, 24)?, word(&proof, 32)?) };
        ensure!(
            opening_wallets[order][side].checked_sub(upfront[order]).and_then(|value| value.checked_add(rebates[order]))
                == Some(closing_wallets[order][side])
                && payment > 0
                && if modes[order] % 4 < 2 {
                    debit <= u128::from(specified) && payment >= u128::from(limit)
                } else {
                    payment == u128::from(specified) && debit <= u128::from(limit)
                },
            "pair funding cannot draw on the other wallet or relax the signed trade limits"
        );
        amounts[order] = [debit, payment];
    }
    let root = pool_accounting(&raw, &inputs, (0, 0), &ledger.assets, sold, amounts, &proof, report)?;
    Ok(json!({"revision":policy.revision,"rates":rates,"amounts":amounts,"upfront":upfront,"rebates":rebates,
        "opening_wallets":opening_wallets,"closing_wallets":closing_wallets,"opening_vault":opening_vault,
        "closing_vault":ledger.balance,"protocol":report["protocol"],"lp_fee":report["lp_fee"],"tick_root":root}))
}

#[allow(clippy::too_many_arguments)]
fn mixed_trade(
    case: &Value,
    pool_predecessor: (&Value, usize),
    wallet_predecessor: (&Value, [usize; 2]),
    policy: &Policy,
    ledger: &mut extension::Ledger,
    claims: &mut claims::Ledger,
    report: &Value,
    claim_slot: usize,
) -> Result<Value> {
    let tx = signed(case)?;
    let raw = tx.raw();
    require_policy(&raw, policy)?;
    ensure!(raw.inputs().len() == 12 && raw.outputs().len() == 15 && raw.outputs_data().len() == 15, "unexpected mixed pair layout");
    let previous = signed(pool_predecessor.0)?.raw();
    let wallet = signed(wallet_predecessor.0)?.raw();
    let inputs = resolved_inputs(case, &raw)?;
    for (offset, (transaction, slot)) in (pool_predecessor.1..pool_predecessor.1 + 3)
        .map(|slot| (&previous, slot))
        .chain(wallet_predecessor.1.into_iter().map(|slot| (&wallet, slot)))
        .enumerate()
    {
        let (output, data) = &inputs[3 + offset];
        ensure!(
            raw.inputs().get(3 + offset).context("missing mixed input")?.previous_output()
                == packed::OutPoint::new(transaction.calc_tx_hash(), slot as u32)
                && transaction.outputs().get(slot).as_ref() == Some(output)
                && transaction.outputs_data().get(slot).is_some_and(|bytes| bytes.raw_data().as_ref() == data),
            "mixed batch used a different live pool or wallet predecessor"
        );
    }
    let [claim_owner, wallet_owner] = [inputs[2].0.lock(), inputs[6].0.lock()];
    let first_owner = if claim_slot == 0 { &claim_owner } else { &wallet_owner };
    let tx_data = |index| -> Result<_> { Ok(raw.outputs_data().get(index).context("missing mixed pair output data")?.raw_data()) };
    let command = tx_data(7)?;
    let receipt = raw.outputs().get(7).context("missing mixed pair receipt")?;
    ensure!(
        command.len() == 104
            && command[..32] == *ledger.pool.as_slice()
            && command[32..64] == *first_owner.calc_script_hash().as_slice()
            && receipt.lock() == *first_owner
            && wallet_owner != claim_owner,
        "mixed receipt did not bind the signed first order's owner"
    );
    for (slot, owner) in [(2, &claim_owner), (6, &wallet_owner)] {
        ensure!(
            owner.hash_type().as_slice() == [4]
                && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
                && witness_args(&tx, slot)?.lock().to_opt().is_some_and(|signature| signature.raw_data().len() == 65),
            "mixed order lacks its own standard signing group"
        );
    }
    extension::coordinates(&tx, 3, 3, 4)?;
    extension::coordinates(&tx, 7, 3, 4)?;
    let proof = tape(&tx, 19)?;
    let modes = [word(&command, 64)?, word(&proof, 16)?];
    let first_modes = if claim_slot == 0 { 68..=71 } else { 64..=67 };
    ensure!(first_modes.contains(&modes[0]) && modes[1] <= 3, "mixed receipt changed funding order");
    let sold = modes.map(|mode| usize::from(!mode.is_multiple_of(2)));
    let rates = [word(&proof, 128)?, word(&proof, 136)?];
    let treasury = policy.treasury.context("missing mixed pair treasury terms")?;
    ensure!(
        word(&proof, 120)? == policy.revision
            && word(&proof, 144)? == treasury.share
            && rates == modes.map(|mode| policy.rates[usize::from(mode % 4 >= 2)]),
        "mixed pair used an incorrect live rate"
    );
    let opening_vault = ledger.balance;
    let (upfront, rebates) = ledger.pair(&tx, &inputs, sold, &proof, (3, 7, 8, 11))?;
    let claim_paid = claims.spend_extension(&tx, &inputs, sold[claim_slot], upfront[claim_slot], rebates[claim_slot], true)?;
    let ticket = reserve_amount(&inputs[2].1)?;
    let claim_opening_offset = if claim_slot == 0 { 56 } else { 88 };
    ensure!(
        reserve_amount(&proof[claim_opening_offset + 16 * sold[claim_slot]..])? == ticket
            && reserve_amount(&proof[claim_opening_offset + 16 * (1 - sold[claim_slot])..])? == 0,
        "signed Claim opening differs from the backed ticket"
    );
    let payout = raw.outputs().get(2).context("missing Claim purchase")?;
    ensure!(
        payout.lock() == claim_owner
            && payout.type_().to_opt().as_ref() == Some(&ledger.assets[1 - sold[claim_slot]])
            && tx_data(2)?.len() == 16,
        "Claim purchase was diverted or paid in the wrong asset"
    );
    let claim_payout = reserve_amount(&tx_data(2)?)?;
    let order = 1 - claim_slot;
    let wallet_opening_offset = if order == 0 { 56 } else { 88 };
    let mut opening = [0; 2];
    let mut closing = [0; 2];
    for (asset, script) in ledger.assets.iter().enumerate() {
        let (input, input_data) = &inputs[6 + asset];
        let output = raw.outputs().get(8 + asset).context("missing mixed wallet output")?;
        let data = tx_data(8 + asset)?;
        let amount = |cell: &packed::CellOutput, data: &[u8]| -> Result<u128> {
            if cell.type_().is_none() && data.is_empty() {
                return Ok(0);
            }
            ensure!(cell.type_().to_opt().as_ref() == Some(script) && data.len() == 16, "incorrect mixed wallet asset");
            reserve_amount(data)
        };
        opening[asset] = amount(input, input_data)?;
        closing[asset] = amount(&output, &data)?;
        ensure!(
            opening[asset] <= LIMIT
                && closing[asset] <= LIMIT
                && opening[asset] == reserve_amount(&proof[wallet_opening_offset + 16 * asset..])?
                && input.lock() == wallet_owner
                && output.lock() == wallet_owner
                && (asset != sold[order] || (input.type_().is_some() && input.capacity() == output.capacity())),
            "mixed order changed a signed wallet opening, owner or sold capacity"
        );
    }
    ensure!(
        opening[sold[order]].checked_sub(upfront[order]).and_then(|v| v.checked_add(rebates[order])) == Some(closing[sold[order]]),
        "mixed wallet did not fund its own upfront debit and receive its rebate"
    );
    let wallet_payout = closing[1 - sold[order]].checked_sub(opening[1 - sold[order]]).context("wallet purchased balance fell")?;
    let mut amounts = [[0; 2]; 2];
    amounts[claim_slot][1] = claim_payout;
    amounts[order][1] = wallet_payout;
    for (index, row) in amounts.iter_mut().enumerate() {
        row[0] = u128::from(word(&proof, 184 + 32 * index)?);
        let [gross, payout] = *row;
        let (specified, limit) =
            if index == 0 { (word(&command, 72)?, word(&command, 80)?) } else { (word(&proof, 24)?, word(&proof, 32)?) };
        let (specified, limit) = (u128::from(specified), u128::from(limit));
        ensure!(
            payout > 0
                && payout <= LIMIT
                && if modes[index] % 4 < 2 { gross <= specified && payout >= limit } else { payout == specified && gross <= limit },
            "mixed order exceeded a signed curve limit"
        );
    }
    let root = pool_accounting(&raw, &inputs, (3, 4), &ledger.assets, sold, amounts, &proof, report)?;
    Ok(json!({"revision":policy.revision,"claim_order":claim_slot,"rates":rates,"amounts":amounts,
        "upfront":upfront,"rebates":rebates,"opening_wallet":opening,"closing_wallet":closing,
        "opening_claim":[claim_paid["opening"],claim_paid["backing_opening"]],
        "closing_claim":[claim_paid["closing"],claim_paid["backing_closing"]],
        "claim_payout":claim_payout,"claim_rebate":rebates[claim_slot],"opening_vault":opening_vault,
        "closing_vault":ledger.balance,"protocol":report["protocol"],"lp_fee":report["lp_fee"],"tick_root":root}))
}

#[allow(clippy::too_many_arguments)]
fn pool_accounting(
    raw: &packed::RawTransaction,
    inputs: &[(packed::CellOutput, Vec<u8>)],
    (pool_input, pool_output): (usize, usize),
    assets: &[packed::Script; 2],
    sold: [usize; 2],
    amounts: [[u128; 2]; 2],
    proof: &[u8],
    report: &Value,
) -> Result<String> {
    let tx_data = |index| -> Result<_> { Ok(raw.outputs_data().get(index).context("missing pair output data")?.raw_data()) };
    let prior = &inputs[pool_input].1;
    let next = tx_data(pool_output)?;
    ensure!(
        prior.len() == 504
            && next.len() == 504
            && raw.outputs().get(pool_output).as_ref() == Some(&inputs[pool_input].0)
            && prior[..200] == next[..200]
            && prior[368..432] == next[368..432]
            && prior[464..496] == next[464..496]
            && word(prior, 496)?.checked_add(1) == Some(word(&next, 496)?)
            && proof[proof.len() - 32..] == next[240..272],
        "pair modified unrelated pool state or advanced multiple revisions"
    );
    let protocols_open = protocols(prior)?;
    let protocols_close = protocols(&next)?;
    let mut protocol = [0; 2];
    let mut lp_total = [0; 2];
    for (asset, script) in assets.iter().enumerate() {
        let reserve = tx_data(pool_output + 1 + asset)?;
        let start = &inputs[pool_input + 1 + asset];
        let prefix = |data: &[u8], offset| reserve_amount(&data[offset + 16 * asset..]);
        let curve_in: u128 = sold.iter().zip(&amounts).filter(|(side, _)| **side == asset).map(|(_, amounts)| amounts[0]).sum();
        let curve_payout: u128 = sold.iter().zip(&amounts).filter(|(side, _)| **side != asset).map(|(_, amounts)| amounts[1]).sum();
        let reserve_closing =
            sold.iter().zip(&amounts).try_fold(reserve_amount(&start.1)?, |balance, (&side, &[gross, payout])| {
                let closing = if side == asset { balance.checked_add(gross) } else { balance.checked_sub(payout) };
                closing.filter(|amount| *amount <= LIMIT).context("pair exceeded a reserve bound before settlement")
            })?;
        protocol[asset] = protocols_close[asset].checked_sub(protocols_open[asset]).context("pair protocol inventory fell")?;
        lp_total[asset] = prefix(&next, 304)?.checked_sub(prefix(prior, 304)?).context("pair LP fee inventory fell")?;
        ensure!(
            reserve.len() == 112
                && start.1.len() == 112
                && reserve[16..] == start.1[16..]
                && raw.outputs().get(pool_output + 1 + asset).as_ref() == Some(&start.0)
                && start.0.type_().to_opt().as_ref() == Some(script)
                && reserve_closing == reserve_amount(&reserve)?
                && prefix(prior, 272)?
                    .checked_add(curve_in)
                    .and_then(|v| v.checked_sub(curve_payout + lp_total[asset] + protocol[asset]))
                    == Some(prefix(&next, 272)?),
            "pair extension moved curve principal or confused LP, protocol and extension liabilities"
        );
    }
    let totals = |field| -> Result<[u128; 2]> {
        let orders = report[field].as_array().context("missing ordered fee credits")?;
        ensure!(orders.len() == 2, "missing fee credit per order");
        let mut credits = [0; 2];
        for (&asset, amount) in sold.iter().zip(orders) {
            credits[asset] += u128::from(amount.as_u64().context("invalid ordered fee credit")?);
        }
        Ok(credits)
    };
    ensure!(
        totals("protocol")? == protocol && totals("lp_fee")? == lp_total,
        "per-order LP and protocol credits differ from actual liability growth"
    );
    Ok(hex0x(&next[240..272]))
}

struct QuoteDeployments {
    policy: packed::OutPoint,
    extension: packed::OutPoint,
    child: Option<packed::OutPoint>,
}

impl QuoteDeployments {
    fn from_reports(cases: &BTreeMap<&str, &Value>, codes: &Value) -> Result<Self> {
        let (extension, child) = extension_executables(cases, codes)?;
        let policy_hash = codes["concentrated-fee-policy"].as_str().context("missing fee policy executable hash")?;
        let policy = bootstrap_executables(cases, &[policy_hash])?.remove(policy_hash).context("missing fee policy executable")?;
        Ok(Self { policy, extension, child })
    }

    fn check(&self, case: &Value, policy: &Policy, observed: &Value, mixed: bool) -> Result<()> {
        let quote = &case["live_pair_quote"];
        ensure!(quote.is_object(), "missing authenticated ordered extension quote");
        let tx = signed(case)?;
        let raw = tx.raw();
        let inputs = resolved_inputs(case, &raw)?;
        let (pool_input, vault_input, proof_slot) = if mixed { (3, 8, 19) } else { (0, 7, 12) };
        let proof = tape(&tx, proof_slot)?;
        let ext = &quote["extension"];
        let vault = &inputs[vault_input].1;
        let dependency = |point: &packed::OutPoint| {
            raw.cell_deps().into_iter().any(|dep| dep.out_point() == *point && dep.dep_type().as_slice() == [0])
        };
        ensure!(
            hex_field(quote, "policy")? == policy.tip.as_slice()
                && hex_field(quote, "policy_executable")? == self.policy.as_slice()
                && hex_field(ext, "executable")? == self.extension.as_slice()
                && ext["child"] == json!(self.child.as_ref().map(|point| hex0x(point.as_slice())))
                && dependency(&self.policy)
                && dependency(&self.extension)
                && self.child.as_ref().is_none_or(dependency),
            "ordered extension quote names different signed dependencies"
        );
        let points = raw
            .inputs()
            .into_iter()
            .take(raw.inputs().len() - 1)
            .map(|cell| hex0x(cell.previous_output().as_slice()))
            .collect::<Vec<_>>();
        ensure!(
            quote["inputs"] == json!(points)
                && hex_field(quote, "tick_root")? == inputs[pool_input].1[240..272]
                && quote["revision"] == word(&proof, 120)?
                && quote["share_bps"] == word(&proof, 144)?
                && ext["revision"] == word(vault, 240)?
                && ext["caps"] == json!([word(vault, 224)?, word(vault, 232)?])
                && ext["opening"] == observed["opening_vault"]
                && ext["closing"] == observed["closing_vault"]
                && quote["commands"] == json!([hex0x(&proof[160..184]), hex0x(&proof[192..216])]),
            "ordered extension quote differs from the signed opening, amounts or command"
        );
        let first_receipt = raw.outputs_data().get(if mixed { 7 } else { 3 }).context("missing first quoted order")?.raw_data();
        let sold = usize::from(!word(&first_receipt, 64)?.is_multiple_of(2));
        let mut after_first = [reserve_amount(&vault[248..])?, reserve_amount(&vault[264..])?];
        let pool_debit = word(&proof, 184)?;
        let buyer_debit = observed["upfront"][0].as_u64().context("missing first signed upfront debit")?;
        let rebate = observed["rebates"][0].as_u64().context("missing first signed rebate")?;
        after_first[sold] = after_first[sold]
            .checked_add(u128::from(buyer_debit.checked_sub(pool_debit).context("invalid first signed charge")?))
            .and_then(|balance| balance.checked_sub(u128::from(rebate)))
            .context("invalid first signed reserve movement")?;
        ensure!(ext["after_first"] == json!(after_first), "ordered extension quote differs from the first signed vault movement");
        check_quote_reference(case, &quote["reference"], &policy.network)
    }
}

fn check_coverage(report: &Value, mixed: bool) -> Result<()> {
    // Deployment may occupy multiple transactions. Only the named settlements
    // and refusals determine business coverage.
    let outcomes = settlement_outcomes(report)?;
    let common = [
        POLICY_OPEN,
        "range-fee-issue-a",
        "range-fee-issue-b",
        GENESIS,
        "range-fee-open-position",
        "range-fee-adjacent-position",
        "range-extension-seed-wallet",
        PREFUND,
        POLICY_UPDATE,
        WITHDRAW,
        FINAL_COLLECTION,
    ];
    let settlements: &[&str] = if mixed {
        &[
            "range-extension-seed-claim-holder",
            "range-extension-open-claim-a",
            "range-extension-fund-claim-a",
            "range-extension-open-claim-b",
            "range-extension-fund-claim-b",
            WALLET_FIRST,
            CLAIM_FIRST,
        ]
    } else {
        &[SEED_SECOND, OPPOSITE, ORDERED]
    };
    let refusals = if mixed { MIXED_REJECTIONS } else { REJECTIONS };
    for name in common.into_iter().chain(settlements.iter().copied()) {
        ensure!(outcomes.get(name).is_some_and(|status| status == "node-committed"), "missing committed settlement {name}");
    }
    for (name, _, _) in refusals {
        ensure!(outcomes.get(name).is_some_and(|status| status == "node-dry-run-rejected"), "missing rejected settlement {name}");
    }
    ensure!(outcomes.len() == common.len() + settlements.len() + refusals.len(), "unexpected paired settlement case");
    Ok(())
}

pub(super) fn check(
    developer_dir: &Path,
    architect_dir: &Path,
    developer: &Value,
    architect: &Value,
    cellc: &Path,
    mixed: bool,
) -> Result<()> {
    let mut cases = BTreeMap::new();
    let mut replay = Vec::new();
    for (dev, arch) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("unnamed extension pair case")?;
        ensure!(
            execution_observation(dev.clone()) == execution_observation(arch.clone()),
            "{name}: paired signed node evidence differs"
        );
        ensure!(cases.insert(name, dev).is_none(), "duplicate pair case {name}");
        if compare_bundle(dev, arch, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: pair bundle lacks commitment");
            replay.push(dev);
        }
    }
    check_coverage(developer, mixed)?;
    check_coverage(architect, mixed)?;
    for (name, programs, exit) in if mixed { MIXED_REJECTIONS } else { REJECTIONS } {
        let rejected = cases.get(name).with_context(|| format!("missing {name}"))?;
        let reason = rejected["observation"]["reason"].as_str().context("missing actual pair rejection reason")?.to_ascii_lowercase();
        let hashes: Vec<_> = programs.iter().map(|program| &developer["protocol_elf_hashes"][*program]).collect();
        ensure!(
            rejected["status"] == "node-dry-run-rejected"
                && rejected["submitted"] == false
                && rejected["expected_verifiers"] == json!(programs)
                && rejected["expected_verifier_code_hashes"] == json!(hashes)
                && rejected["observation"]["matched_expected"] == true
                && rejected["observation"]["expected"]["error_code"] == exit
                && hashes.iter().any(|hash| hash
                    .as_str()
                    .and_then(|hash| hash.strip_prefix("0x"))
                    .is_some_and(|hash| hash.len() == 64 && reason.contains(hash))),
            "{name}: wrong executing verifier, error code or signed admission result"
        );
    }
    let committed = |name: &str| -> Result<&Value> {
        let value = cases.get(name).copied().with_context(|| format!("missing pair case {name}"))?;
        ensure!(replay.contains(&value), "{name}: missing paired committed report");
        Ok(value)
    };
    let codes = &developer["protocol_elf_hashes"];
    let initial = policy(committed(POLICY_OPEN)?, None, &codes["concentrated-fee-policy"], true)?;
    let updated = policy(committed(POLICY_UPDATE)?, Some(&initial), &codes["concentrated-fee-policy"], true)?;
    let mut ledger = extension::Ledger::open(committed(GENESIS)?, &initial, codes)?;
    let opening = committed(PREFUND)?;
    let prefund = ledger.manage(opening, committed("range-extension-seed-wallet")?, [1, 3], [8, 0])?;
    let (field, last, first, second) = if mixed {
        let field = "mixed_extension_pairs";
        let quotes = &developer["concentrated_pools"][field];
        let seed = committed("range-extension-seed-claim-holder")?;
        let seed_tx = signed(seed)?.raw();
        let claim_openings = [committed("range-extension-open-claim-a")?, committed("range-extension-open-claim-b")?];
        for (opening, slot) in claim_openings.into_iter().zip([1, 3]) {
            let raw = signed(opening)?.raw();
            let inputs = resolved_inputs(opening, &raw)?;
            ensure!(
                raw.inputs().get(0).context("missing Claim opening input")?.previous_output()
                    == packed::OutPoint::new(seed_tx.calc_tx_hash(), slot)
                    && seed_tx.outputs().get(slot as usize).as_ref() == Some(&inputs[0].0)
                    && seed_tx.outputs_data().get(slot as usize).is_some_and(|data| data.raw_data().as_ref() == inputs[0].1),
                "Claim opening did not spend the signed holder funding"
            );
        }
        let mut claims = claims::Ledger::open(claim_openings, committed(GENESIS)?, &initial, codes, true)?;
        claims.fund_extension(committed("range-extension-fund-claim-a")?, 0, 28, claim_openings[0])?;
        claims.fund_extension(committed("range-extension-fund-claim-b")?, 1, 40, claim_openings[1])?;
        let first = mixed_trade(
            committed(WALLET_FIRST)?,
            (committed("range-fee-adjacent-position")?, 0),
            (seed, [0, 2]),
            &initial,
            &mut ledger,
            &mut claims,
            &quotes[0],
            1,
        )?;
        let second = mixed_trade(
            committed(CLAIM_FIRST)?,
            (committed(WALLET_FIRST)?, 4),
            (committed(WALLET_FIRST)?, [8, 9]),
            &updated,
            &mut ledger,
            &mut claims,
            &quotes[1],
            0,
        )?;
        ensure!(
            first["closing_claim"] == json!([0, 0]) && second["closing_claim"] == json!([11, 11]),
            "mixed qualification must exercise both a full capacity refund and a continuing Claim"
        );
        (field, CLAIM_FIRST, first, second)
    } else {
        let field = "extension_pairs";
        let quotes = &developer["concentrated_pools"][field];
        let first = trade(
            committed(OPPOSITE)?,
            committed("range-fee-adjacent-position")?,
            (committed(SEED_SECOND)?, [0, 2, 1, 3]),
            &initial,
            &mut ledger,
            &quotes[0],
        )?;
        let second =
            trade(committed(ORDERED)?, committed(OPPOSITE)?, (committed(OPPOSITE)?, [4, 5, 6, 7]), &updated, &mut ledger, &quotes[1])?;
        (field, ORDERED, first, second)
    };
    ensure!(
        second["rebates"][1].as_u64().context("missing ordered rebate")?
            > second["opening_vault"][1].as_u64().context("missing B opening backing")?,
        "ordered rebate did not depend on the first charge"
    );
    if developer["application_compiled_source_hashes"]["finance_client/concentrated_pair_quotes.rs"].is_string() {
        let deployments = QuoteDeployments::from_reports(&cases, codes)?;
        let first_name = if mixed { WALLET_FIRST } else { OPPOSITE };
        deployments.check(committed(first_name)?, &initial, &first, mixed)?;
        deployments.check(committed(last)?, &updated, &second, mixed)?;
    }
    let withdrawal = ledger.manage(committed(WITHDRAW)?, opening, [3, 4], [0; 2])?;
    let collected = collection(committed(FINAL_COLLECTION)?, committed(last)?, &updated, None)?;
    for report in [developer, architect] {
        let observed = &report["concentrated_pools"];
        ensure!(
            observed[field] == json!([first, second])
                && observed["extension_management"] == json!([prefund, withdrawal])
                && observed["protocol_collections"] == json!([collected]),
            "reported pair accounting differs from actual signed settlements"
        );
    }
    qualify_pair(developer_dir, architect_dir, developer, architect, &replay, cellc, DeveloperReplay::Shared)
}

pub(super) fn compare(type_route: &Value, child: &Value, mixed: bool) -> Result<()> {
    for field in crate::finance_assurance::RUN_IDENTITY_FIELDS {
        ensure!(type_route[*field] == child[*field], "pair routes use different {field}");
    }
    for program in ["asset", "reserve", "concentrated-state-lock", "concentrated-position", "concentrated-fee-policy"] {
        ensure!(
            type_route["protocol_elf_hashes"][program] == child["protocol_elf_hashes"][program],
            "pair routes use different {program} artifacts"
        );
    }
    let (trade_field, first, last) =
        if mixed { ("mixed_extension_pairs", WALLET_FIRST, CLAIM_FIRST) } else { ("extension_pairs", OPPOSITE, ORDERED) };
    for (field, normalize_tick) in [(trade_field, true), ("extension_management", false), ("protocol_collections", true)] {
        let rows = |report: &Value| -> Result<Vec<_>> {
            let rows = report["concentrated_pools"][field].as_array().context("missing extension pair ledger")?;
            rows.iter()
                .map(|row| {
                    let mut row = row.as_object().context("missing ordered settlement fields")?.clone();
                    if normalize_tick {
                        row.remove("tick_root");
                    }
                    Ok(row)
                })
                .collect()
        };
        ensure!(rows(type_route)? == rows(child)?, "pair architectures settled different {field}");
    }
    println!("case\tType (cycles, tx bytes, witness bytes, inputs, outputs)\tchild (same units)");
    for name in [GENESIS, PREFUND, first, last, WITHDRAW, FINAL_COLLECTION] {
        let a = case(type_route, name)?;
        let b = case(child, name)?;
        if name == first || name == last {
            let [a, b] = [signed(a)?, signed(b)?];
            let read = |raw: &packed::RawTransaction, index| -> Result<_> {
                Ok(raw.outputs_data().get(index).context("missing matched pair output data")?.raw_data())
            };
            let [a_raw, b_raw] = [a.raw(), b.raw()];
            let (state, receipt, tape_slot) = if mixed { (4, 7, 19) } else { (0, 3, 12) };
            let [a_state, b_state] = [read(&a_raw, state)?, read(&b_raw, state)?];
            ensure!(
                tape(&a, tape_slot)?[..HEADER] == tape(&b, tape_slot)?[..HEADER]
                    && a_state[200..240] == b_state[200..240]
                    && a_state[272..] == b_state[272..]
                    && read(&a_raw, receipt)?[64..] == read(&b_raw, receipt)?[64..],
                "{name}: architectures used different signed terms, price, principal or LP accounting"
            );
            let wallet_outputs = if mixed { [2, 8, 9, 10] } else { [4, 5, 6, 7] };
            for slot in wallet_outputs {
                ensure!(
                    a_raw.outputs().get(slot) == b_raw.outputs().get(slot) && read(&a_raw, slot)? == read(&b_raw, slot)?,
                    "{name}: architecture changed an actual wallet output"
                );
            }
            if mixed {
                let [a_ticket, b_ticket] = [
                    a_raw.outputs().get(3).context("missing Type route Claim residual")?,
                    b_raw.outputs().get(3).context("missing child route Claim residual")?,
                ];
                ensure!(
                    a_ticket.lock() == b_ticket.lock()
                        && a_ticket.capacity() == b_ticket.capacity()
                        && read(&a_raw, 3)? == read(&b_raw, 3)?
                        && read(&a_raw, 0)? == read(&b_raw, 0)?
                        && read(&a_raw, 1)?[..16] == read(&b_raw, 1)?[..16],
                    "{name}: architectures changed Claim reserves or the holder's residual and capacity"
                );
            }
        }
        println!("{name}\t{:?}\t{:?}", measurements(a)?, measurements(b)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deployment(name: &str, capacity: u64) -> Value {
        let output = packed::CellOutput::new_builder().capacity(capacity).build();
        let raw = packed::RawTransaction::new_builder().outputs(vec![output]).outputs_data(vec![packed::Bytes::default()]).build();
        let tx = packed::Transaction::new_builder().raw(raw.clone()).build();
        json!({
            "case":name, "status":"node-committed", "transaction":hex0x(tx.as_slice()),
            "raw_transaction_hash":hex0x(raw.calc_tx_hash().as_slice()),
        })
    }

    #[test]
    fn deployment_parts_cannot_replace_a_required_settlement() {
        let mut cases = vec![deployment(BOOTSTRAP, 100)];
        let committed = [
            POLICY_OPEN,
            "range-fee-issue-a",
            "range-fee-issue-b",
            GENESIS,
            "range-fee-open-position",
            "range-fee-adjacent-position",
            "range-extension-seed-wallet",
            PREFUND,
            SEED_SECOND,
            OPPOSITE,
            POLICY_UPDATE,
            ORDERED,
            WITHDRAW,
            FINAL_COLLECTION,
        ];
        cases.extend(committed.map(|name| json!({"case":name, "status":"node-committed"})));
        cases.extend(REJECTIONS.map(|(name, _, _)| json!({"case":name, "status":"node-dry-run-rejected"})));
        let check = |cases: &[Value]| check_coverage(&json!({"cases":cases}), false);
        check(&cases).unwrap();
        assert!(check(&cases[1..]).is_err());
        cases.insert(1, deployment(&format!("{BOOTSTRAP}-part-2"), 90));
        check(&cases).unwrap();
        cases[1]["case"] = json!(format!("{BOOTSTRAP}-part-3"));
        assert!(check(&cases).is_err());
        cases.remove(1);
        cases[1] = deployment(&format!("{BOOTSTRAP}-part-2"), 90);
        assert!(check(&cases).is_err());
        cases[1] = json!({"case":"unrelated", "status":"node-committed"});
        assert!(check(&cases).is_err());
        cases[1] = json!({"case":POLICY_OPEN, "status":"node-committed"});
        cases.last_mut().unwrap()["status"] = json!("node-committed");
        assert!(check(&cases).is_err());
    }
}
