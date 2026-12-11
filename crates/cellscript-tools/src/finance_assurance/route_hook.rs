//! Independently reconstruct the two-pool hook's signed policy and settlement.

use super::{
    delegated_settlement::{reserve_amount, word},
    inventory_returns::{observed_inputs, require_rejection},
    ordered_settlement::{output, signed, witness, Cell},
    *,
};
use cellscript::runtime_errors::CellScriptRuntimeError;
use ckb_types::prelude::*;

const EXACT_INPUT: &str = "actual-two-distinct-pool-exact-input-route";
const EXACT_OUTPUT: &str = "actual-two-distinct-pool-exact-output-route";
const REDIRECT: &str = "actual-route-rejects-redirected-final-z-credit";
const OVER_BUDGET: &str = "route-hook-rejects-excess-reserve-growth";
const RECOVER: &str = "route-hook-authorizer-recovers-the-rejected-intent";

#[derive(PartialEq, Eq)]
pub(super) struct Posting {
    inputs: [u128; 4],
    outputs: [u128; 4],
    pub(super) movement: [u128; 3],
}

fn amount(cells: &[Cell], slot: usize) -> Result<u128> {
    let value = reserve_amount(&cells[slot].1)?;
    ensure!(value <= 1_000_000_000_000, "route asset amount outside the bounded profile");
    Ok(value)
}

fn price([buy_a, buy_b, sell_a, sell_b]: [u128; 4], movement: [u128; 3], fees: [u128; 2], mode: u64) -> Result<()> {
    let [x, y, z] = movement;
    let [first, second] = fees;
    ensure!(first < 10_000 && second < 10_000 && y < buy_b && z < sell_b && buy_a > 0 && sell_a > 0, "invalid route reserves or fees");
    if mode == 0 {
        let forward = |a, b, input, fee| {
            let adjusted = input * (10_000 - fee);
            b * adjusted / (10_000 * a + adjusted)
        };
        ensure!(
            forward(buy_a, buy_b, x, first) == y && forward(sell_a, sell_b, y, second) == z,
            "exact-input route differs from independent pricing"
        );
    } else {
        let backward = |a: u128, b: u128, output: u128, fee: u128| (a * output * 10_000).div_ceil((b - output) * (10_000 - fee));
        ensure!(
            backward(sell_a, sell_b, z, second) == y && backward(buy_a, buy_b, y, first) == x,
            "exact-output route differs from independent pricing"
        );
    }
    Ok(())
}

struct Deployment<'a> {
    network: &'a [u8],
    callback: &'a [u8],
    callback_point: packed::OutPoint,
    controller: &'a [u8],
    receipt: bool,
}

fn reconcile(
    case: &Value,
    deployment: &Deployment<'_>,
    origin: &BTreeMap<Vec<u8>, packed::RawTransaction>,
    approved: bool,
) -> Result<Posting> {
    let tx = signed(case)?;
    let raw = tx.raw();
    let inputs = observed_inputs(&raw, case)?;
    let count = 12 + usize::from(deployment.receipt);
    ensure!(inputs.len() == 11 && raw.outputs().len() == count, "wrong route-hook transaction layout");
    let outputs = (0..count).map(|slot| output(&raw, slot)).collect::<Result<Vec<_>>>()?;
    let dep = raw.cell_deps().get(0).context("missing exact route callback deployment")?;
    ensure!(
        dep.out_point() == deployment.callback_point && dep.dep_type().as_slice() == [0],
        "route callback CellDep differs from its signed deployment"
    );
    ensure!(
        raw.header_deps().len() == 1 && raw.header_deps().get(0).is_some_and(|hash| hash.as_slice() == deployment.network),
        "wrong route-hook network HeaderDep"
    );
    let bounds = &inputs[8];
    let route = bounds.0.lock();
    ensure!(
        bounds.1.len() == 328
            && route.code_hash().as_slice() == deployment.controller
            && route.hash_type().as_slice() == [4]
            && route.args().raw_data().as_ref() == ckb_blake2b256(&bounds.1)?
            && *bounds == outputs[9],
        "route descriptor differs from the admitted route controller"
    );
    let manager = inputs[10].0.lock();
    let manager_origin = raw.inputs().get(10).context("missing manager origin")?.previous_output();
    let manager_source = origin.get(manager_origin.tx_hash().as_slice()).context("missing committed manager funding")?;
    let receipt_capacity = if deployment.receipt { u128::from(u64::from(outputs[12].0.capacity())) } else { 0 };
    ensure!(
        manager != inputs[9].0.lock()
            && inputs[10] == output(manager_source, u32::from(manager_origin.index()) as usize)?
            && manager == outputs[11].0.lock()
            && inputs[10].0.type_().is_none()
            && outputs[11].0.type_().is_none()
            && inputs[10].1.is_empty()
            && outputs[11].1.is_empty()
            && witness(&tx, 10)?.lock().to_opt().is_some_and(|sig| sig.raw_data().len() == 65)
            && u128::from(u64::from(inputs[10].0.capacity())) == u128::from(u64::from(outputs[11].0.capacity())) + receipt_capacity,
        "route manager signature or receipt funding differs"
    );
    let entry = witness(&tx, 6)?.input_type().to_opt().context("missing signed route entry")?.raw_data();
    ensure!(
        entry.len() == 32 && &entry[..8] == b"CSARGv1\0" && word(&entry, 16)? == 8 && word(&entry, 24)? == 9,
        "wrong signed route entry"
    );
    let mode = word(&entry, 8)?;
    ensure!(mode <= 1, "wrong hooked route amount mode");
    let mut preimage = Vec::new();
    preimage.extend_from_slice(&1u64.to_le_bytes());
    preimage.extend_from_slice(deployment.network);
    preimage.extend_from_slice(route.calc_script_hash().as_slice());
    preimage.extend_from_slice(&mode.to_le_bytes());
    preimage.extend_from_slice(manager.calc_script_hash().as_slice());
    preimage.extend_from_slice(manager_origin.as_slice());
    for (leg, state) in [0, 3].into_iter().enumerate() {
        let pool = inputs[state].0.type_().to_opt().context("missing routed pool Type")?.calc_script_hash();
        let point = raw.inputs().get(state).context("missing routed predecessor")?.previous_output();
        let source = origin.get(point.tx_hash().as_slice()).context("missing committed pool predecessor")?;
        let index = u32::from(point.index());
        ensure!(
            pool.as_slice() == &bounds.1[64 * leg..64 * leg + 32] && inputs[state].0 == outputs[state].0,
            "pool envelope or intent identity changed"
        );
        for role in 0..3 {
            let spent = raw.inputs().get(state + role).context("missing pool custody role")?.previous_output();
            let slot = index.checked_add(u32::try_from(role)?).context("invalid route sibling index")?;
            ensure!(
                spent == packed::OutPoint::new(point.tx_hash(), slot) && inputs[state + role] == output(source, slot as usize)?,
                "signed pool spends outside its own committed reserve cohort"
            );
        }
        preimage.extend_from_slice(pool.as_slice());
        preimage.extend_from_slice(point.as_slice());
        preimage.extend_from_slice(&ckb_blake2b256(&inputs[state].1)?);
        preimage.extend_from_slice(&ckb_blake2b256(&outputs[state].1)?);
    }
    ensure!(bounds.1[..32] != bounds.1[64..96], "hook collapsed both pool domains into one");
    for (offset, sources, destinations) in
        [(128, &[1, 6][..], &[1, 6][..]), (160, &[2, 4][..], &[2, 4][..]), (192, &[5][..], &[5, 7][..])]
    {
        for cell in sources.iter().map(|&slot| &inputs[slot]).chain(destinations.iter().map(|&slot| &outputs[slot])) {
            let ty = cell.0.type_().to_opt().context("missing settled asset Type")?;
            ensure!(ty.calc_script_hash().as_slice() == &bounds.1[offset..offset + 32], "settled asset differs from signed intent");
        }
    }
    let approval = ckb_blake2b256(&preimage)?;
    if deployment.receipt {
        let (receipt, data) = &outputs[12];
        let ty = receipt.type_().to_opt().context("missing hook receipt Type")?;
        ensure!(
            ty.code_hash().as_slice() == deployment.callback
                && ty.hash_type().as_slice() == [4]
                && ty.args().raw_data().as_ref() == route.calc_script_hash().as_slice()
                && receipt.lock() == manager
                && data.as_slice() == approval,
            "receipt differs from the exact ordered two-pool approval"
        );
    }
    let posting = routed_posting(&inputs, &outputs, mode)?;
    let [x, y, _] = posting.movement;
    let inside_limits = x * 10_000 <= posting.inputs[0] * 125 && y * 10_000 <= posting.inputs[2] * 250;
    ensure!(inside_limits == approved, "policy outcome differs from the two independently scoped caps");
    if approved {
        let observed = &case["route_hook"];
        ensure!(
            observed["approval"] == hex0x(&approval) && observed["manager"] == hex0x(manager_origin.as_slice()),
            "reported approval differs from the actual route operation"
        );
    }
    Ok(posting)
}

pub(super) fn routed_posting(inputs: &[Cell], outputs: &[Cell], mode: u64) -> Result<Posting> {
    ensure!(inputs.len() >= 10 && outputs.len() >= 11, "missing funded route Cells");
    let bounds = &inputs[8];
    ensure!(bounds.1.len() == 328 && mode <= 1, "unexpected route descriptor or amount mode");
    let route = bounds.0.lock();
    let reserves =
        |cells: &[Cell]| -> Result<[u128; 4]> { Ok([amount(cells, 1)?, amount(cells, 2)?, amount(cells, 4)?, amount(cells, 5)?]) };
    let before = reserves(inputs)?;
    let after = reserves(outputs)?;
    let x = after[0].checked_sub(before[0]).context("first sold reserve did not grow")?;
    let y = before[1].checked_sub(after[1]).context("first bought reserve did not pay")?;
    let z = before[3].checked_sub(after[3]).context("second bought reserve did not pay")?;
    let movement = [x, y, z];
    ensure!(
        movement.iter().all(|value| *value > 0)
            && after[2] == before[2] + y
            && amount(inputs, 6)? == amount(outputs, 6)? + x
            && amount(outputs, 7)? == z
            && inputs[6].0.lock() == route
            && outputs[6].0.lock() == route
            && outputs[7].0.lock() == route,
        "actual route reserves do not reconcile with the user settlement"
    );
    let bound = |offset| -> u128 { u128::from_le_bytes(bounds.1[offset..offset + 16].try_into().unwrap()) };
    ensure!(
        z >= bound(272) && (if mode == 0 { x == bound(256) && bound(288) == 0 } else { x <= bound(256) && z == bound(288) }),
        "route settles outside signed bounds"
    );
    price(before, movement, [word(&inputs[0].1, 192)?.into(), word(&inputs[3].1, 192)?.into()], mode)?;
    Ok(Posting { inputs: before, outputs: after, movement })
}

fn refund(rejected: &Value, recovered: &Value) -> Result<()> {
    let prior = signed(rejected)?.raw();
    let tx = signed(recovered)?;
    let raw = tx.raw();
    let offer = |slot| prior.inputs().get(slot).map(|input| input.previous_output()).context("missing rejected offer input");
    let inputs = raw.inputs().into_iter().map(|input| input.previous_output()).collect::<Vec<_>>();
    ensure!(
        inputs == [offer(6)?, offer(7)?, offer(8)?, offer(9)?] && raw.header_deps().is_empty(),
        "recovery did not consume exactly the funded route intent and authorizer"
    );
    let saved = observed_inputs(&raw, recovered)?;
    let credit = output(&raw, 0)?;
    let change = output(&raw, 1)?;
    let signer = saved[3].0.lock();
    let fee = recovered["capacity"]["fee_shannons"].as_u64().context("missing recovery fee")?;
    let input_capacity = saved.iter().map(|cell| u128::from(u64::from(cell.0.capacity()))).sum::<u128>();
    ensure!(
        raw.outputs().len() == 2
            && credit.0.lock() == signer
            && change.0.lock() == signer
            && credit.0.type_() == saved[0].0.type_()
            && credit.1 == saved[0].1
            && change.0.type_().is_none()
            && change.1.is_empty()
            && witness(&tx, 3)?.lock().to_opt().is_some_and(|sig| sig.raw_data().len() == 65)
            && input_capacity
                == u128::from(u64::from(credit.0.capacity())) + u128::from(u64::from(change.0.capacity())) + u128::from(fee),
        "failed route did not refund the original authorizer's X and capacity"
    );
    Ok(())
}

fn check(developer_dir: &Path, architect_dir: &Path, lane: &str, cellc: &Path) -> Result<Vec<Posting>> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == lane, "expected {lane}");
    let receipt = lane == "route-hook-receipt";
    let codes = &developer["protocol_elf_hashes"];
    let mut cases = BTreeMap::new();
    let mut ancestry = BTreeMap::new();
    let mut replay = Vec::new();
    let mut redirected = 0;
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing route hook case label")?;
        ensure!(dev["case"] == arc["case"] && dev["status"] == arc["status"], "{name}: paired case differs");
        if name == REDIRECT {
            require_rejection(dev, name, &[&codes["route"]], CellScriptRuntimeError::ScriptRoleMismatch.code())?;
            redirected += 1;
        }
        if matches!(dev["status"].as_str(), Some("node-committed" | "node-dry-run-rejected")) {
            for field in [
                "transaction",
                "inputs",
                "raw_transaction_hash",
                "serialized_transaction_hash",
                "transaction_bytes",
                "witness_bytes",
                "capacity",
                "route_flows",
                "route_hook",
                "expected_verifiers",
                "expected_verifier_code_hashes",
                "rejection_stage",
                "submitted",
                "transaction_cycles",
            ] {
                ensure!(dev[field] == arc[field], "{name}: {field} differs");
            }
            for field in ["node_admission", "observation", "commitment", "signing"] {
                ensure!(
                    execution_observation(dev[field].clone()) == execution_observation(arc[field].clone()),
                    "{name}: {field} differs"
                );
            }
            cases.insert(name, dev);
        }
        if dev["status"] == "node-committed" {
            let raw = signed(dev)?.raw();
            ancestry.insert(raw.calc_tx_hash().as_slice().to_vec(), raw);
        }
        if compare_bundle(dev, arc, name)? {
            ensure!(dev["status"] == "node-committed", "{name}: missing committed bundle");
            replay.push(dev);
        }
    }
    ensure!(redirected == 2, "missing redirected-credit rejection for a route amount mode");
    let controller = hex_field(codes, "route")?;
    let callback = hex_field(codes, "route-hook-callback")?;
    let network = hex_field(&developer, "genesis_header_hash")?;
    let callback_id = codes["route-hook-callback"].as_str().context("missing callback hash")?;
    let deploy = bootstrap_executables(&cases, &[callback_id])?;
    let callback_point = deploy.get(callback_id).cloned().context("missing committed callback program")?;
    let deployment = Deployment { network: &network, callback: &callback, callback_point, controller: &controller, receipt };
    let lookup = |name| cases.get(name).copied().with_context(|| format!("missing {name}"));
    let cases_to_execute = [EXACT_INPUT, EXACT_OUTPUT].into_iter().map(lookup).collect::<Result<Vec<_>>>()?;
    ensure!(cases_to_execute.iter().all(|case| replay.contains(case)), "missing signed route protocol bundles");
    let postings =
        cases_to_execute.into_iter().map(|case| reconcile(case, &deployment, &ancestry, true)).collect::<Result<Vec<_>>>()?;
    let denied = lookup(OVER_BUDGET)?;
    let recovered = lookup(RECOVER)?;
    ensure!(replay.contains(&recovered), "missing signed recovery bundle");
    reconcile(denied, &deployment, &ancestry, false)?;
    refund(denied, recovered)?;
    let verifier = &codes[if receipt { "route-hook-callback" } else { "route" }];
    require_rejection(denied, OVER_BUDGET, &[verifier], CellScriptRuntimeError::AssertionFailed.code())?;
    let missing = "route-hook-rejects-missing-genesis";
    require_rejection(lookup(missing)?, missing, &[&codes["route"]], CellScriptRuntimeError::HeaderDepMissing.code())?;
    if receipt {
        let altered = "route-hook-rejects-altered-pair-approval";
        require_rejection(lookup(altered)?, altered, &[&codes["route"], verifier], CellScriptRuntimeError::AssertionFailed.code())?;
    } else {
        let altered = "route-hook-rejects-substituted-exact-child";
        require_rejection(lookup(altered)?, altered, &[verifier], CellScriptRuntimeError::SyscallFailed.code())?;
    }
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &replay, cellc, DeveloperReplay::Shared)?;
    Ok(postings)
}

pub fn compare(
    child_developer: &Path,
    child_architect: &Path,
    receipt_developer: &Path,
    receipt_architect: &Path,
    cellc: &Path,
) -> Result<()> {
    let child = check(child_developer, child_architect, "route-hook-child", cellc)?;
    let receipt = check(receipt_developer, receipt_architect, "route-hook-receipt", cellc)?;
    ensure!(child == receipt, "hook delivery changed actual route postings");
    Ok(())
}
