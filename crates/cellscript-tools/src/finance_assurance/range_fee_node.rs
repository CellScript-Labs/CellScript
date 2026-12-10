//! Compare the live policy, trader and LP accounting in signed range swaps.

use super::{
    super::{
        delegated_settlement::{reserve_amount, word},
        hex0x, hex_field,
    },
    *,
};
use ckb_types::{packed, prelude::*};

const INITIAL: &str = "range-fee-initial-base";
const OVERRIDE: &str = "range-fee-exact-output-override";
const UPDATED: &str = "range-fee-updated-base";
const POLICY_OPEN: &str = "range-fee-open-policy";
const POLICY_UPDATE: &str = "range-fee-update-policy";
const PARTIAL_COLLECTION: &str = "range-treasury-partial-collection";
const FINAL_COLLECTION: &str = "range-treasury-final-collection";
const SIGNING_CODE: &str = "0x709f3fda12f561cfacf92273c57a98fede188a3f1a59b1f888d113f9cce08649";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Treasury {
    share: u64,
    beneficiary: [u8; 32],
}

struct Policy {
    tip: packed::OutPoint,
    output: packed::CellOutput,
    network: [u8; 32],
    revision: u64,
    rates: [u64; 2],
    treasury: Option<Treasury>,
}

fn signed(case: &Value) -> Result<packed::Transaction> {
    let transaction = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    ensure!(hex_field(case, "raw_transaction_hash")? == transaction.raw().calc_tx_hash().as_slice(), "transaction identity differs");
    Ok(transaction)
}

fn policy(case: &Value, previous: Option<&Policy>, code: &Value, treasury: bool) -> Result<Policy> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let output = raw.outputs().get(0).context("missing successor policy")?;
    let script = output.type_().to_opt().context("missing fee policy Type")?;
    let owner = output.lock();
    let data = raw.outputs_data().get(0).context("missing fee policy data")?.raw_data();
    ensure!(
        data.len() == (if treasury { 96 } else { 56 })
            && *code == hex0x(script.code_hash().as_slice())
            && script.hash_type().as_slice() == [4]
            && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
            && owner.hash_type().as_slice() == [4],
        "incorrect live policy Type, data or governance Lock"
    );
    let witness = tx.witnesses().get(0).context("missing signing witness")?.raw_data();
    ensure!(
        packed::WitnessArgs::from_slice(&witness)?.lock().to_opt().is_some_and(|signature| signature.raw_data().len() == 65),
        "policy case lacks a standard signature witness"
    );
    let point = packed::OutPoint::new(raw.calc_tx_hash(), 0u32);
    let actual = Policy {
        tip: point,
        output,
        network: data[..32].try_into()?,
        revision: word(&data, 32)?,
        rates: [word(&data, 40)?, word(&data, 48)?],
        treasury: if treasury { Some(Treasury { share: word(&data, 56)?, beneficiary: data[64..96].try_into()? }) } else { None },
    };
    if let Some(previous) = previous {
        ensure!(
            raw.inputs().get(0).context("missing prior fee policy")?.previous_output() == previous.tip
                && actual.output == previous.output
                && actual.network == previous.network
                && actual.treasury == previous.treasury
                && previous.revision.checked_add(1) == Some(actual.revision),
            "policy update changes authority, identity, capacity, network or revision"
        );
    } else {
        ensure!(
            actual.revision == 0
                && actual.rates == (if treasury { [800, 900] } else { [0, 0] })
                && actual.treasury.is_none_or(|value| value.share == 7500
                    && value.beneficiary != [0; 32]
                    && value.beneficiary.as_slice() != actual.output.lock().calc_script_hash().as_slice()),
            "unexpected opening fee policy"
        );
    }
    Ok(actual)
}

fn resolved_inputs(case: &Value, raw: &packed::RawTransaction) -> Result<Vec<(packed::CellOutput, Vec<u8>)>> {
    let previous = case["inputs"].as_array().context("missing resolved range inputs")?;
    ensure!(previous.len() == raw.inputs().len(), "incomplete signed predecessor inventory");
    raw.inputs()
        .into_iter()
        .zip(previous)
        .map(|(input, previous)| {
            ensure!(hex_field(previous, "out_point")? == input.previous_output().as_slice(), "incorrect resolved predecessor");
            Ok((packed::CellOutput::from_slice(&hex_field(previous, "output")?)?, hex_field(previous, "data")?))
        })
        .collect()
}

fn protocols(pool_data: &[u8]) -> Result<[u128; 2]> {
    ensure!(pool_data.len() == 504, "unexpected PoolState length");
    Ok([reserve_amount(&pool_data[336..])?, reserve_amount(&pool_data[352..])?])
}

fn trade(case: &Value, policy: &Policy, expected_mode: u64) -> Result<Value> {
    let tx = signed(case)?;
    let raw = tx.raw();
    ensure!(
        raw.inputs().len() == 5
            && raw.outputs().len() == 7
            && raw.outputs_data().len() == 7
            && raw.cell_deps().into_iter().any(|dep| dep.out_point() == policy.tip && dep.dep_type().as_slice() == [0]),
        "missing signed trade layout or current policy CellDep"
    );
    let inputs = resolved_inputs(case, &raw)?;
    let outputs = raw.outputs().into_iter().zip(raw.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let (state, before) = &inputs[0];
    let (successor, after) = &outputs[0];
    let (funding, balance) = &inputs[3];
    let (receipt, order) = &outputs[3];
    let (payout, paid) = &outputs[4];
    let (refund, change) = &outputs[5];
    let owner = funding.lock();
    let pool = state.type_().to_opt().context("missing Pool Type")?.calc_script_hash();
    let policy_type = policy.output.type_().to_opt().context("missing authenticated fee policy Type")?;
    ensure!(
        *state == *successor
            && before.len() == 504
            && after.len() == 504
            && before[..200] == after[..200]
            && before[64..96] == policy.network
            && &before[128..160] == policy_type.calc_script_hash().as_slice()
            && word(before, 168)? == (if policy.treasury.is_some() { 2 } else { 1 })
            && word(before, 192)? == 1
            && before[368..432] == after[368..432]
            && before[464..496] == after[464..496]
            && word(before, 496)?.checked_add(1) == Some(word(after, 496)?),
        "range successor changes the immutable scope or unrelated balances"
    );
    ensure!(
        order.len() == 104
            && &order[..32] == pool.as_slice()
            && &order[32..64] == owner.calc_script_hash().as_slice()
            && word(order, 64)? == expected_mode
            && receipt.lock() == owner
            && payout.lock() == owner
            && *refund == *funding
            && balance.len() == 16
            && paid.len() == 16
            && change.len() == 16,
        "signed order or wallet binding differs"
    );
    let (sold, exact_output) = (usize::from(!expected_mode.is_multiple_of(2)), expected_mode % 4 >= 2);
    let cap = word(before, 176)?;
    let (specified, limit) = (u128::from(word(order, 72)?), u128::from(word(order, 80)?));
    let gross = reserve_amount(balance)?.checked_sub(reserve_amount(change)?).context("wallet balance increased")?;
    let amount_out = reserve_amount(paid)?;
    ensure!(
        gross > 0
            && amount_out > 0
            && if exact_output { amount_out == specified && gross <= limit } else { gross <= specified && amount_out >= limit },
        "settlement violates the signed limits"
    );
    let fees = |bytes: &[u8], asset: usize| reserve_amount(&bytes[304 + 16 * asset..]);
    let principal = |bytes: &[u8], asset: usize| reserve_amount(&bytes[272 + 16 * asset..]);
    let fee = fees(after, sold)?.checked_sub(fees(before, sold)?).context("accrued LP fees fell")?;
    let net = principal(after, sold)?.checked_sub(principal(before, sold)?).context("sold principal fell")?;
    let prior_protocol = protocols(before)?;
    let next_protocol = protocols(after)?;
    let accrued = next_protocol[sold].checked_sub(prior_protocol[sold]).context("protocol fee inventory fell during a swap")?;
    ensure!(
        net.checked_add(fee).and_then(|sum| sum.checked_add(accrued)) == Some(gross)
            && next_protocol[1 - sold] == prior_protocol[1 - sold]
            && principal(before, 1 - sold)?.checked_sub(principal(after, 1 - sold)?) == Some(amount_out)
            && fees(before, 1 - sold)? == fees(after, 1 - sold)?,
        "wallet and position accounting diverge"
    );
    for (asset, output) in [refund, payout].into_iter().enumerate() {
        let asset = if asset == 0 { sold } else { 1 - sold };
        let (prior, contents) = &inputs[1 + asset];
        let (next, result) = &outputs[1 + asset];
        let ty = prior.type_().to_opt().context("untyped pool reserve")?;
        let opening = reserve_amount(contents)?;
        ensure!(
            prior == next
                && contents.len() == 112
                && result.len() == 112
                && contents[16..] == result[16..]
                && output.type_().to_opt() == Some(ty.clone())
                && ty.calc_script_hash().as_slice() == &before[asset * 32..(asset + 1) * 32]
                && (if asset == sold { opening.checked_add(gross) } else { opening.checked_sub(amount_out) })
                    == Some(reserve_amount(result)?),
            "physical reserve transition differs from the signed wallet trade"
        );
    }
    let witness = tx.witnesses().get(7).context("missing governed tape")?.raw_data();
    let tape = packed::WitnessArgs::from_slice(&witness)?.output_type().to_opt().context("missing fee tape")?.raw_data();
    let rate = word(&tape, 8)?;
    let header = if policy.treasury.is_some() { 24 } else { 16 };
    ensure!(
        policy.revision == word(&tape, 0)?
            && rate == policy.rates[usize::from(exact_output)]
            && policy.rates.into_iter().all(|bps| bps <= cap)
            && tape.len() > header
            && (tape.len() - header).is_multiple_of(1066),
        "effective rate or revision differs from the signed policy dependency"
    );
    if let Some(terms) = policy.treasury {
        let max_cut = (fee + accrued) * u128::from(terms.share) / 10_000;
        let steps = (tape.len() - header) / 1066;
        ensure!(
            word(&tape, 16)? == terms.share && accrued <= max_cut && max_cut - accrued < steps as u128,
            "protocol accrual is outside the per-step rounding bounds"
        );
    } else {
        ensure!(accrued == 0, "ordinary governed swaps accrued protocol fees");
    }
    let mut bounds = [word(before, 216)?, word(after, 216)?];
    bounds.sort_unstable();
    let mut root = &before[240..272];
    let mut crossings = Vec::new();
    for step in tape[header..].chunks_exact(1066) {
        let next = &step[1034..];
        let tick = word(step, 0)?;
        // The fee-growth opening can be unchanged on a zero-fee crossing.
        if bounds[0] < tick && tick <= bounds[1] {
            crossings.push(tick);
        } else {
            ensure!(next == root, "tick root changed outside the crossed interval");
        }
        root = next;
    }
    ensure!(root == &after[240..272], "incorrect successor tick root");
    let mut observation = json!({"revision":policy.revision,"bps":rate,"gross":gross,"payout":amount_out,
        "lp_fee":fee,"crossings":crossings,"tick_root":hex0x(root)});
    if policy.treasury.is_some() {
        observation["protocol_fee"] = json!(accrued);
    }
    Ok(observation)
}

fn collection(case: &Value, previous: &Value, policy: &Policy) -> Result<Value> {
    let treasury = policy.treasury.context("missing treasury terms")?;
    let tx = signed(case)?;
    let raw = tx.raw();
    let predecessor = signed(previous)?.raw();
    ensure!(
        raw.inputs().len() == 4
            && raw.outputs().len() == 7
            && raw.outputs_data().len() == 7
            && raw.cell_deps().into_iter().any(|dep| dep.out_point() == policy.tip && dep.dep_type().as_slice() == [0]),
        "unexpected collection layout or policy CellDep"
    );
    for (index, input) in raw.inputs().into_iter().take(3).enumerate() {
        ensure!(
            input.previous_output() == packed::OutPoint::new(predecessor.calc_tx_hash(), index as u32),
            "collection spends a different pool successor"
        );
    }
    let inputs = resolved_inputs(case, &raw)?;
    let outputs = raw.outputs().into_iter().zip(raw.outputs_data().into_iter().map(|data| data.raw_data())).collect::<Vec<_>>();
    let (state, before) = &inputs[0];
    let (next_state, after) = &outputs[0];
    let (funding, funding_data) = &inputs[3];
    let (receipt, command) = &outputs[3];
    let owner = funding.lock();
    let pool = state.type_().to_opt().context("missing collected pool Type")?.calc_script_hash();
    let opening = protocols(before)?;
    let closing = protocols(after)?;
    ensure!(
        *state == *next_state
            && before[..336] == after[..336]
            && before[368..496] == after[368..496]
            && word(before, 496)?.checked_add(1) == Some(word(after, 496)?),
        "collection changed principal, positions, tick history or another liability"
    );
    ensure!(
        funding.type_().is_none()
            && funding_data.is_empty()
            && owner.calc_script_hash().as_slice() == treasury.beneficiary
            && owner.hash_type().as_slice() == [4]
            && hex0x(owner.code_hash().as_slice()) == SIGNING_CODE
            && receipt.lock() == owner
            && command.len() == 104
            && &command[..32] == pool.as_slice()
            && command[32..64] == treasury.beneficiary
            && word(command, 64)? == 44
            && command[88..104] == [0; 16],
        "collection changed beneficiary or used the wrong receipt"
    );
    let witness = tx.witnesses().get(3).context("missing collection signature")?.raw_data();
    ensure!(
        packed::WitnessArgs::from_slice(&witness)?.lock().to_opt().is_some_and(|lock| lock.raw_data().len() == 65),
        "beneficiary signing witness missing"
    );
    let amounts = [word(command, 72)?, word(command, 80)?].map(u128::from);
    ensure!(amounts != [0; 2], "collected no fees");
    for asset in 0..2 {
        let (reserve, resolved) = &inputs[1 + asset];
        let (next_reserve, retained) = &outputs[1 + asset];
        let (payout, paid) = &outputs[4 + asset];
        let sent = if amounts[asset] == 0 {
            ensure!(payout.type_().is_none() && paid.is_empty(), "unexpected zero payout Cell");
            0
        } else {
            ensure!(reserve.type_().is_some() && payout.type_() == reserve.type_() && paid.len() == 16, "wrong paid asset");
            reserve_amount(paid)?
        };
        ensure!(
            payout.lock() == owner
                && sent == amounts[asset]
                && opening[asset].checked_sub(sent) == Some(closing[asset])
                && reserve == next_reserve
                && resolved.len() == 112
                && retained.len() == 112
                && resolved[16..] == retained[16..]
                && reserve_amount(resolved)?.checked_sub(sent) == Some(reserve_amount(retained)?),
            "beneficiary collection does not reconcile to the reserve delta"
        );
    }
    Ok(json!({"opening":opening,"paid":amounts,"closing":closing,"tick_root":hex0x(&after[240..272])}))
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
    let treasury = developer["selected_lane"] == "concentrated-protocol-treasury";
    let mut replays = Vec::new();
    let mut cases = BTreeMap::new();
    for (dev, arc) in paired_cases(developer, architect)? {
        let name = dev["case"].as_str().context("missing governed case name")?;
        ensure!(
            execution_observation(dev.clone()) == execution_observation(arc.clone()),
            "{name}: signed bytes or node observations differ"
        );
        ensure!(cases.insert(name, dev).is_none(), "repeated fee case {name}");
        if compare_bundle(dev, arc, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: bundle lacks commitment");
            replays.push(dev);
        }
    }
    let rejected_treasury = [
        ("range-treasury-rejects-diverted-payment", "concentrated-swap", 47),
        ("range-treasury-rejects-governor-collection", "concentrated-swap", 47),
        ("range-treasury-rejects-excess-collection", "concentrated-swap", 5),
    ];
    for (name, program, exit) in [
        ("range-fee-rejects-governor-change", "concentrated-fee-policy", 47),
        ("range-fee-rejects-stale-revision", "concentrated-swap", 5),
        ("range-fee-rejects-missing-policy", "concentrated-swap", 5),
    ]
    .into_iter()
    .chain(rejected_treasury.into_iter().filter(|_| treasury))
    {
        let case = cases.get(name).with_context(|| format!("missing {name}"))?;
        ensure!(
            case["status"] == "node-dry-run-rejected"
                && case["submitted"] == false
                && case["expected_verifiers"] == json!([program])
                && case["observation"]["matched_expected"] == true
                && case["observation"]["expected"]["error_code"] == exit,
            "{name}: missing signed verifier rejection"
        );
    }
    let fee_code = &developer["protocol_elf_hashes"]["concentrated-fee-policy"];
    let committed = |name| {
        let case = cases.get(name).copied().context("missing governed fee settlement")?;
        ensure!(replays.contains(&case), "{name}: missing paired committed governed bundle");
        Ok(case)
    };
    let first = policy(committed(POLICY_OPEN)?, None, fee_code, treasury)?;
    let updated = policy(committed(POLICY_UPDATE)?, Some(&first), fee_code, treasury)?;
    let offset = 4 * u64::from(treasury);
    let observed = [
        trade(committed(INITIAL)?, &first, 37 + offset)?,
        trade(committed(OVERRIDE)?, &updated, 38 + offset)?,
        trade(committed(UPDATED)?, &updated, 37 + offset)?,
    ];
    ensure!(
        (treasury || observed[0]["lp_fee"] == 0)
            && observed[1]["lp_fee"].as_u64().unwrap_or(0) > 0
            && observed[2]["lp_fee"].as_u64().unwrap_or(0) > 0
            && developer["concentrated_pools"]["governed_fees"] == json!(observed)
            && architect["concentrated_pools"]["governed_fees"] == json!(observed),
        "paired summaries differ from signed settlement"
    );
    if treasury {
        let partial = committed(PARTIAL_COLLECTION)?;
        let reconciled =
            [collection(partial, committed(UPDATED)?, &updated)?, collection(committed(FINAL_COLLECTION)?, partial, &updated)?];
        ensure!(
            reconciled[0]["paid"] == json!([1, 1])
                && reconciled[1]["closing"] == json!([0, 0])
                && developer["concentrated_pools"]["protocol_collections"] == json!(reconciled)
                && architect["concentrated_pools"]["protocol_collections"] == json!(reconciled),
            "paired collection summaries differ from signed balances"
        );
    }
    qualify_pair(developer_dir, architect_dir, developer, architect, &replays, cellc, DeveloperReplay::Shared)
}
