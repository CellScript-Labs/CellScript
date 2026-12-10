//! Independently reconcile the ordered wallet and custody effects of each signed pair.

use super::*;

const SEED_SECOND: &str = "range-extension-seed-second-trader";
const OPPOSITE: &str = "range-extension-pair-opposite";
const ORDERED: &str = "range-extension-pair-ordered-backing";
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

fn tape(tx: &packed::Transaction) -> Result<ckb_types::bytes::Bytes> {
    let proof = witness_args(tx, 12)?.output_type().to_opt().context("missing two-owner extension proof")?.raw_data();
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
    let proof = tape(&tx)?;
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
    let (upfront, rebates) = ledger.pair(&tx, &inputs, sold, &proof)?;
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
    let prior = &inputs[0].1;
    let next = tx_data(0)?;
    ensure!(
        prior.len() == 504
            && next.len() == 504
            && raw.outputs().get(0).as_ref() == Some(&inputs[0].0)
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
    for (asset, script) in ledger.assets.iter().enumerate() {
        let reserve = tx_data(1 + asset)?;
        let start = &inputs[1 + asset];
        let prefix = |data: &[u8], offset| reserve_amount(&data[offset + 16 * asset..]);
        let curve_in: u128 = sold.iter().zip(&amounts).filter(|(side, _)| **side == asset).map(|(_, amounts)| amounts[0]).sum();
        let curve_payout: u128 = sold.iter().zip(&amounts).filter(|(side, _)| **side != asset).map(|(_, amounts)| amounts[1]).sum();
        protocol[asset] = protocols_close[asset].checked_sub(protocols_open[asset]).context("pair protocol inventory fell")?;
        lp_total[asset] = prefix(&next, 304)?.checked_sub(prefix(prior, 304)?).context("pair LP fee inventory fell")?;
        ensure!(
            reserve.len() == 112
                && start.1.len() == 112
                && reserve[16..] == start.1[16..]
                && raw.outputs().get(1 + asset).as_ref() == Some(&start.0)
                && start.0.type_().to_opt().as_ref() == Some(script)
                && reserve_amount(&start.1)?.checked_add(curve_in).and_then(|value| value.checked_sub(curve_payout))
                    == Some(reserve_amount(&reserve)?)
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
    Ok(json!({"revision":policy.revision,"rates":rates,"amounts":amounts,"upfront":upfront,"rebates":rebates,
        "opening_wallets":opening_wallets,"closing_wallets":closing_wallets,"opening_vault":opening_vault,
        "closing_vault":ledger.balance,"protocol":report["protocol"],"lp_fee":report["lp_fee"],"tick_root":hex0x(&next[240..272])}))
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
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
    for (name, programs, exit) in REJECTIONS {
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
    let quotes = &developer["concentrated_pools"]["extension_pairs"];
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
    ensure!(
        second["rebates"][1].as_u64().context("missing ordered rebate")?
            > second["opening_vault"][1].as_u64().context("missing B opening backing")?,
        "ordered rebate did not depend on the first charge"
    );
    let withdrawal = ledger.manage(committed(WITHDRAW)?, opening, [3, 4], [0; 2])?;
    let collected = collection(committed(FINAL_COLLECTION)?, committed(ORDERED)?, &updated, None)?;
    for report in [developer, architect] {
        let observed = &report["concentrated_pools"];
        ensure!(
            observed["extension_pairs"] == json!([first, second])
                && observed["extension_management"] == json!([prefund, withdrawal])
                && observed["protocol_collections"] == json!([collected]),
            "reported pair accounting differs from actual signed settlements"
        );
    }
    qualify_pair(developer_dir, architect_dir, developer, architect, &replay, cellc, DeveloperReplay::Shared)
}

pub(super) fn compare(type_route: &Value, child: &Value) -> Result<()> {
    for field in crate::finance_assurance::RUN_IDENTITY_FIELDS {
        ensure!(type_route[*field] == child[*field], "pair routes use different {field}");
    }
    for program in ["asset", "reserve", "concentrated-state-lock", "concentrated-position", "concentrated-fee-policy"] {
        ensure!(
            type_route["protocol_elf_hashes"][program] == child["protocol_elf_hashes"][program],
            "pair routes use different {program} artifacts"
        );
    }
    for (field, normalize_tick) in [("extension_pairs", true), ("extension_management", false), ("protocol_collections", true)] {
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
    for name in [GENESIS, PREFUND, OPPOSITE, ORDERED, WITHDRAW, FINAL_COLLECTION] {
        let a = case(type_route, name)?;
        let b = case(child, name)?;
        if matches!(name, OPPOSITE | ORDERED) {
            let [a, b] = [signed(a)?, signed(b)?];
            let read = |raw: &packed::RawTransaction, index| -> Result<_> {
                Ok(raw.outputs_data().get(index).context("missing matched pair output data")?.raw_data())
            };
            let [a_raw, b_raw] = [a.raw(), b.raw()];
            let [a_state, b_state] = [read(&a_raw, 0)?, read(&b_raw, 0)?];
            ensure!(
                tape(&a)?[..HEADER] == tape(&b)?[..HEADER]
                    && a_state[200..240] == b_state[200..240]
                    && a_state[272..] == b_state[272..]
                    && read(&a_raw, 3)?[64..] == read(&b_raw, 3)?[64..],
                "{name}: architectures used different signed terms, price, principal or LP accounting"
            );
            for slot in 4..8 {
                ensure!(
                    a_raw.outputs().get(slot) == b_raw.outputs().get(slot) && read(&a_raw, slot)? == read(&b_raw, slot)?,
                    "{name}: architecture changed an actual wallet output"
                );
            }
        }
        println!("{name}\t{:?}\t{:?}", measurements(a)?, measurements(b)?);
    }
    Ok(())
}
