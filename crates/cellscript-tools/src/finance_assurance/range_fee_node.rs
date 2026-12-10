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

struct Policy {
    tip: packed::OutPoint,
    output: packed::CellOutput,
    network: [u8; 32],
    revision: u64,
    rates: [u64; 2],
}

fn signed(case: &Value) -> Result<packed::Transaction> {
    let transaction = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?;
    ensure!(hex_field(case, "raw_transaction_hash")? == transaction.raw().calc_tx_hash().as_slice(), "transaction identity differs");
    Ok(transaction)
}

fn policy(case: &Value, previous: Option<&Policy>, code: &Value) -> Result<Policy> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let output = raw.outputs().get(0).context("missing successor policy")?;
    let script = output.type_().to_opt().context("missing fee policy Type")?;
    let owner = output.lock();
    let data = raw.outputs_data().get(0).context("missing fee policy data")?.raw_data();
    ensure!(
        data.len() == 56
            && *code == hex0x(script.code_hash().as_slice())
            && script.hash_type().as_slice() == [4]
            && hex0x(owner.code_hash().as_slice()) == "0x709f3fda12f561cfacf92273c57a98fede188a3f1a59b1f888d113f9cce08649"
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
    };
    if let Some(previous) = previous {
        ensure!(
            raw.inputs().get(0).context("missing prior fee policy")?.previous_output() == previous.tip
                && actual.output == previous.output
                && actual.network == previous.network
                && previous.revision.checked_add(1) == Some(actual.revision),
            "policy update changes authority, identity, capacity, network or revision"
        );
    } else {
        ensure!(actual.revision == 0 && actual.rates == [0, 0], "unexpected opening fee policy");
    }
    Ok(actual)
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
    let previous = case["inputs"].as_array().context("missing resolved range inputs")?;
    ensure!(previous.len() == 5, "incomplete signed predecessor inventory");
    let inputs = raw
        .inputs()
        .into_iter()
        .zip(previous)
        .map(|(input, previous)| {
            ensure!(hex_field(previous, "out_point")? == input.previous_output().as_slice(), "incorrect resolved predecessor");
            Ok((packed::CellOutput::from_slice(&hex_field(previous, "output")?)?, hex_field(previous, "data")?))
        })
        .collect::<Result<Vec<_>>>()?;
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
            && word(before, 168)? == 1
            && word(before, 192)? == 1
            && before[336..432] == after[336..432]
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
    ensure!(
        net.checked_add(fee) == Some(gross)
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
    ensure!(
        policy.revision == word(&tape, 0)?
            && rate == policy.rates[usize::from(exact_output)]
            && policy.rates.into_iter().all(|bps| bps <= cap)
            && tape.len() > 16
            && (tape.len() - 16).is_multiple_of(1066),
        "effective rate or revision differs from the signed policy dependency"
    );
    let mut bounds = [word(before, 216)?, word(after, 216)?];
    bounds.sort_unstable();
    let mut root = &before[240..272];
    let mut crossings = Vec::new();
    for step in tape[16..].chunks_exact(1066) {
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
    Ok(
        json!({"revision":policy.revision,"bps":rate,"gross":gross,"payout":amount_out,"lp_fee":fee,"crossings":crossings,"tick_root":hex0x(root)}),
    )
}

pub(super) fn check(developer_dir: &Path, architect_dir: &Path, developer: &Value, architect: &Value, cellc: &Path) -> Result<()> {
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
    for (name, program, exit) in [
        ("range-fee-rejects-governor-change", "concentrated-fee-policy", 47),
        ("range-fee-rejects-stale-revision", "concentrated-swap", 5),
        ("range-fee-rejects-missing-policy", "concentrated-swap", 5),
    ] {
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
    let first = policy(committed(POLICY_OPEN)?, None, fee_code)?;
    let updated = policy(committed(POLICY_UPDATE)?, Some(&first), fee_code)?;
    let observed = [
        trade(committed(INITIAL)?, &first, 37)?,
        trade(committed(OVERRIDE)?, &updated, 38)?,
        trade(committed(UPDATED)?, &updated, 37)?,
    ];
    ensure!(
        observed[0]["lp_fee"] == 0
            && observed[1]["lp_fee"].as_u64().unwrap_or(0) > 0
            && observed[2]["lp_fee"].as_u64().unwrap_or(0) > 0
            && developer["concentrated_pools"]["governed_fees"] == json!(observed)
            && architect["concentrated_pools"]["governed_fees"] == json!(observed),
        "paired summaries differ from signed settlement"
    );
    qualify_pair(developer_dir, architect_dir, developer, architect, &replays, cellc, DeveloperReplay::Shared)
}
