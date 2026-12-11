//! Bind the catalog's genesis and live state discoveries to the signed archive.

use super::*;

const GENESIS: [&str; 2] = ["multi-batch-open-first-pool", "multi-batch-open-second-pool"];
const INITIAL_CATALOG_HASH: &str = "0xb065d24fa1040339c510dac52aa3fa06305f9be765e5c572c142056d8353c36d";

fn coordinate(record: &Value) -> Result<Value> {
    ensure!(record["status"] == "node-committed", "catalog transaction was not committed");
    commitment(&record["commitment"])
}

fn commitment(commit: &Value) -> Result<Value> {
    let hex = commit["block_number"].as_str().and_then(|value| value.strip_prefix("0x")).context("missing catalog block height")?;
    ensure!(commit["status"] == "committed", "catalog transaction was not committed");
    ensure!(hex_field(commit, "block_hash")?.len() == 32, "invalid catalog commitment hash");
    Ok(json!({"hash":commit["block_hash"], "height":u64::from_str_radix(hex, 16)?}))
}

fn check_pool(expected_creation: &Value, predecessor: &Value, state_block: &Value, tip: u64, pools: &[Value]) -> Result<u64> {
    let genesis = signed(expected_creation)?.raw();
    let live = signed(predecessor)?.raw();
    let creation = hex0x(packed::OutPoint::new(genesis.calc_tx_hash(), 0).as_slice());
    let mut found = pools.iter().filter(|record| record["creation"] == creation);
    let pool = found.next().context("catalog omitted a signed pool genesis")?;
    ensure!(found.next().is_none(), "catalog duplicated a signed pool genesis");
    let (genesis_cell, genesis_data) = output(&genesis, 0)?;
    let (live_cell, live_data) = output(&live, 0)?;
    let creation_block = coordinate(expected_creation)?;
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
            && &pool["state_block"] == state_block
            && (genesis_height..=tip).contains(&state_height)
            && live_data.get(..200) == Some(key)
            && pool["inputs"] == json!(points),
        "catalog discovery differs from signed pool genesis, key or live predecessors"
    );
    Ok(genesis_height)
}

fn origin_scan_length(cases: &BTreeMap<&str, &Value>, record: &Value, height: u64, donation: Option<(&Value, &Value)>) -> Result<u64> {
    let pools = record["pools"].as_array().context("missing catalog pool discoveries")?;
    ensure!(pools.len() == GENESIS.len(), "catalog did not discover both admitted pools");
    let mut oldest = height;
    for (lane, name) in GENESIS.into_iter().enumerate() {
        let origin = cases.get(name).context("missing committed pool genesis")?;
        let predecessor = cases.get(PREDECESSORS[lane]).context("missing catalog predecessor")?;
        let state = coordinate(predecessor)?;
        let (predecessor, state) = donation.filter(|_| lane == 0).unwrap_or((predecessor, &state));
        oldest = oldest.min(check_pool(origin, predecessor, state, height, pools)?);
    }
    height.checked_sub(oldest).and_then(|distance| distance.checked_add(1)).context("invalid catalog origin scan length")
}

fn cached_scan(record: &Value, full_scan: u64) -> Result<()> {
    ensure!(
        record["origin_blocks"] == 0 && record["reused_origins"] == GENESIS.len() && record["full_scan_blocks"] == full_scan,
        "cached catalog does not match the full origin scan with zero rescans"
    );
    Ok(())
}

pub(super) fn check(cases: &BTreeMap<&str, &Value>, quote: &Value, donation: &Value, report: &Value) -> Result<()> {
    let evidence = &quote["catalog"];
    let initial = &evidence["initial"];
    let refreshed = &evidence["refreshed"];
    let old = &quote["stale_reference"];
    let new = &quote["reference"];
    let old_height = old["block_number"].as_u64().context("missing initial catalog tip")?;
    let new_height = new["block_number"].as_u64().context("missing refreshed catalog tip")?;
    ensure!(
        initial.get("resumed_from").is_some_and(Value::is_null) && initial["index_blocks"].as_u64() == old_height.checked_add(1),
        "pool catalog did not record a cold scan of the selected confirmed branch"
    );
    let initial_scan = origin_scan_length(cases, initial, old_height, None)?;
    let donation_commitment = coordinate(donation)?;
    let refreshed_scan = origin_scan_length(cases, refreshed, new_height, Some((donation, &donation_commitment)))?;
    ensure!(initial["origin_blocks"] == initial_scan, "initial catalog scan does not reach its signed pool genesis");
    let common = json!({"hash":old["block_hash"], "height":old_height});
    if report["application_compiled_source_hashes"]["finance_client/concentrated_pool_catalog.rs"] == INITIAL_CATALOG_HASH {
        ensure!(
            refreshed["resumed_from"] == common
                && refreshed["index_blocks"].as_u64() == new_height.checked_sub(old_height)
                && refreshed["origin_blocks"] == refreshed_scan,
            "catalog origin scan does not reach its signed pool genesis from the resumed index"
        );
        return Ok(());
    }
    let reorg = &evidence["reorg"];
    let orphan = &reorg["orphan_tip"];
    let orphan_height = orphan["height"].as_u64().context("missing orphaned catalog height")?;
    let orphan_commitment = commitment(&reorg["orphan_commitment"])?;
    let replacement = json!({"hash":new["block_hash"], "height":new_height});
    ensure!(
        reorg["common"] == common
            && reorg["replacement_tip"] == replacement
            && donation_commitment == replacement
            && *orphan == orphan_commitment
            && orphan["hash"] != replacement["hash"]
            && orphan_height > old_height
            && new_height > orphan_height
            && reorg["donation_hash"] == donation["serialized_transaction_hash"],
        "catalog reorg does not bind the same signed donation on two branches"
    );
    let orphaned = &reorg["orphaned"];
    let restored = &reorg["restored"];
    ensure!(
        initial["reused_origins"] == 0
            && orphaned["resumed_from"] == common
            && orphaned["index_blocks"].as_u64() == orphan_height.checked_sub(old_height)
            && restored["resumed_from"] == *orphan
            && restored["index_blocks"] == 0
            && refreshed["resumed_from"] == *orphan
            && refreshed["index_blocks"].as_u64() == new_height.checked_sub(old_height),
        "catalog did not recover the recorded index across the branch replacement"
    );
    cached_scan(orphaned, origin_scan_length(cases, orphaned, orphan_height, Some((donation, &orphan_commitment)))?)?;
    cached_scan(restored, origin_scan_length(cases, restored, old_height, None)?)?;
    cached_scan(refreshed, refreshed_scan)?;
    Ok(())
}
