//! Bind the catalog's genesis and live state discoveries to the signed archive.

use super::*;

const GENESIS: [&str; 2] = ["multi-batch-open-first-pool", "multi-batch-open-second-pool"];

fn coordinate(record: &Value) -> Result<Value> {
    let commit = &record["commitment"];
    let hex = commit["block_number"].as_str().and_then(|value| value.strip_prefix("0x")).context("missing catalog block height")?;
    ensure!(record["status"] == "node-committed" && commit["status"] == "committed", "catalog transaction was not committed");
    ensure!(hex_field(commit, "block_hash")?.len() == 32, "invalid catalog commitment hash");
    Ok(json!({"hash":commit["block_hash"], "height":u64::from_str_radix(hex, 16)?}))
}

fn check_pool(expected_creation: &Value, predecessor: &Value, tip: u64, pools: &[Value]) -> Result<u64> {
    let genesis = signed(expected_creation)?.raw();
    let live = signed(predecessor)?.raw();
    let creation = hex0x(packed::OutPoint::new(genesis.calc_tx_hash(), 0).as_slice());
    let mut found = pools.iter().filter(|record| record["creation"] == creation);
    let pool = found.next().context("catalog omitted a signed pool genesis")?;
    ensure!(found.next().is_none(), "catalog duplicated a signed pool genesis");
    let (genesis_cell, genesis_data) = output(&genesis, 0)?;
    let (live_cell, live_data) = output(&live, 0)?;
    let creation_block = coordinate(expected_creation)?;
    let state_block = coordinate(predecessor)?;
    let genesis_height = creation_block["height"].as_u64().context("missing genesis height")?;
    let state_height = state_block["height"].as_u64().context("missing state height")?;
    let input = genesis.inputs().get(0).context("missing pool genesis input")?;
    let script = genesis_cell.type_().to_opt().context("missing pool genesis Type")?;
    let key = genesis_data.get(..200).context("missing pool genesis key")?;
    let seed = [input.as_slice(), &0u64.to_le_bytes(), &ckb_blake2b256(key)?].concat();
    let points = [0, 1, 2].map(|slot| hex0x(packed::OutPoint::new(live.calc_tx_hash(), slot).as_slice()));
    ensure!(
        script.args().raw_data().as_ref() == ckb_blake2b256(&seed)?
            && Some(script.clone()) == live_cell.type_().to_opt()
            && pool["type"] == hex0x(script.as_slice())
            && pool["creation_block"] == creation_block
            && pool["state_block"] == state_block
            && (genesis_height..=tip).contains(&state_height)
            && live_data.get(..200) == Some(key)
            && pool["inputs"] == json!(points),
        "catalog discovery differs from signed pool genesis, key or live predecessors"
    );
    Ok(genesis_height)
}

pub(super) fn check(cases: &BTreeMap<&str, &Value>, quote: &Value, donation: &Value) -> Result<()> {
    let evidence = &quote["catalog"];
    let initial = &evidence["initial"];
    let refreshed = &evidence["refreshed"];
    let old = &quote["stale_reference"];
    let new = &quote["reference"];
    let old_height = old["block_number"].as_u64().context("missing initial catalog tip")?;
    let new_height = new["block_number"].as_u64().context("missing refreshed catalog tip")?;
    ensure!(
        initial.get("resumed_from").is_some_and(Value::is_null)
            && initial["index_blocks"].as_u64() == old_height.checked_add(1)
            && refreshed["resumed_from"] == json!({"hash":old["block_hash"], "height":old_height})
            && refreshed["index_blocks"].as_u64() == new_height.checked_sub(old_height),
        "pool catalog did not record cold and resumed scans of the selected confirmed branch"
    );
    for (record, height, replaced) in [(initial, old_height, false), (refreshed, new_height, true)] {
        let pools = record["pools"].as_array().context("missing catalog pool discoveries")?;
        ensure!(pools.len() == GENESIS.len(), "catalog did not discover both admitted pools");
        let mut oldest = height;
        for (lane, name) in GENESIS.into_iter().enumerate() {
            let origin = cases.get(name).context("missing committed pool genesis")?;
            let predecessor = if replaced && lane == 0 { donation } else { cases[PREDECESSORS[lane]] };
            oldest = oldest.min(check_pool(origin, predecessor, height, pools)?);
        }
        ensure!(
            record["origin_blocks"].as_u64() == height.checked_sub(oldest).and_then(|distance| distance.checked_add(1)),
            "catalog origin scan does not reach its signed pool genesis"
        );
    }
    Ok(())
}
