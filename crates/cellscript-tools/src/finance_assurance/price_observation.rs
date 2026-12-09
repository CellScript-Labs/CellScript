use super::*;
use ckb_types::{packed, prelude::*};

const REJECTIONS: &[&str] = &[
    "observation-unrelated-creation-header",
    "observation-changed-integral",
    "observation-skipped-revision",
    "read-only-observation-unrelated-creation-header",
    "read-only-observation-changed-integral",
    "read-only-observation-repeated-revision",
    "read-only-observation-skipped-revision",
];

#[derive(Debug, PartialEq, Eq)]
struct Sample {
    revision: u64,
    elapsed: u64,
    price: u64,
    tick: u64,
    liquidity: u64,
}

fn hex_field(record: &Value, field: &str) -> Result<Vec<u8>> {
    let value = record[field].as_str().and_then(|value| value.strip_prefix("0x")).with_context(|| format!("missing {field} bytes"))?;
    Ok(hex::decode(value)?)
}

fn check_samples(settlements: &[&Value], observations: &Value, page_type: &Value, read_only: bool) -> Result<Vec<Sample>> {
    let observations = observations.as_array().context("missing committed observations")?;
    ensure!(settlements.len() == 4 && observations.len() == 4, "expected four committed observations");
    let start = observations[0]["timestamp_millis"].as_u64().context("missing initial timestamp")?;
    let mut retained: [Vec<u8>; 3] = Default::default();
    let mut samples = Vec::<Sample>::new();
    for (index, (case, observation)) in settlements.iter().zip(observations).enumerate() {
        let signed = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?.into_view();
        let predecessor = packed::OutPoint::from_slice(&hex_field(observation, "pool_predecessor")?)?;
        let page_index = if read_only {
            ensure!(
                signed.cell_deps().into_iter().filter(|dep| dep.out_point() == predecessor).count() == 1
                    && signed.input_pts_iter().all(|point| point != predecessor),
                "read-only observation must select the pool predecessor as a live dependency"
            );
            0
        } else {
            ensure!(signed.input_pts_iter().next() == Some(predecessor), "co-spend observation omitted the pool predecessor");
            6
        };
        let bytes = hex_field(observation, "page_data")?;
        ensure!(bytes.len() == 416, "invalid page footprint");
        let (output, data) = signed.output_with_data(page_index).context("signed transaction omitted its observation page")?;
        let script = output.type_().to_opt().context("observation page has no Type")?;
        ensure!(
            page_type == &hex0x(script.calc_script_hash().as_slice())
                && data.as_ref() == &bytes
                && observation["page_out_point"] == hex0x(packed::OutPoint::new(signed.hash(), page_index as u32).as_slice()),
            "committed Type, OutPoint or data differs from the recorded observation"
        );
        let header = signed.header_deps().get(0).context("signed transaction has no observed HeaderDep")?;
        ensure!(
            signed.header_deps().len() == 1
                && header.as_slice() == &bytes[64..96]
                && observation["header"] == hex0x(header.as_slice()),
            "the signed HeaderDep differs from the recorded observation"
        );

        let count = (index as u64 + 1).min(3);
        let head = &bytes[312..];
        let narrow = |offset| u64::from_le_bytes(head[offset..offset + 8].try_into().unwrap());
        let wide = |offset| u128::from_le_bytes(head[offset..offset + 16].try_into().unwrap());
        let elapsed = narrow(16).checked_sub(start).context("observation timestamp went backward")?;
        let sample = Sample { revision: narrow(0), elapsed, price: narrow(24), tick: narrow(32), liquidity: narrow(40) };
        ensure!(
            observation["revision"] == sample.revision
                && observation["height"] == narrow(8)
                && observation["timestamp_millis"] == narrow(16)
                && observation["count"] == count
                && u64::from_le_bytes(bytes[96..104].try_into().unwrap()) == count,
            "committed header, revision or page count differs"
        );
        ensure!(
            sample.liquidity > 0
                && narrow(96) == elapsed
                && wide(48) == u128::from(sample.price) * u128::from(elapsed)
                && wide(64) == u128::from(sample.tick) * u128::from(elapsed)
                && wide(80) == u128::from(sample.liquidity) * u128::from(elapsed),
            "the active window differs from the constant-price donation model"
        );
        if let Some(prior) = samples.last() {
            ensure!(
                prior.revision.checked_add(1) == Some(sample.revision)
                    && prior.elapsed < sample.elapsed
                    && (prior.price, prior.tick, prior.liquidity) == (sample.price, sample.tick, sample.liquidity),
                "observation fixture changed its donation curve or skipped a revision"
            );
            retained.rotate_left(1);
            retained[2] = head.to_vec();
        } else {
            ensure!(elapsed == 0, "the first sample is not the observation origin");
            retained = std::array::from_fn(|_| head.to_vec());
        }
        ensure!(retained.concat() == bytes[104..], "the page did not roll its last three observations");
        samples.push(sample);
    }
    Ok(samples)
}

fn check_lane(developer_dir: &Path, architect_dir: &Path, cellc: &Path, lane: &str) -> Result<Vec<Sample>> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == lane, "expected {lane} reports");
    let observation = &developer["concentrated_pools"];
    ensure!(observation == &architect["concentrated_pools"], "{lane}: confirmed observations differ");
    let mut settlements = Vec::new();
    let mut appends = Vec::new();
    let mut read_appends = Vec::new();
    let mut rejects = BTreeSet::new();
    let mut pool_only = false;
    for (dev, arc) in paired_cases(&developer, &architect)? {
        let name = dev["case"].as_str().context("missing node case name")?;
        for field in [
            "case",
            "status",
            "transaction",
            "inputs",
            "raw_transaction_hash",
            "serialized_transaction_hash",
            "transaction_bytes",
            "witness_bytes",
        ] {
            ensure!(dev[field] == arc[field], "{lane}/{name}: {field} differs");
        }
        let has_bundle = compare_bundle(dev, arc, name)?;
        if has_bundle {
            ensure!(dev["status"] == "node-committed" && arc["commitment"]["status"] == "committed", "{name} was not committed");
            let left = &dev["node_admission"]["tx_pool"];
            let right = &arc["node_admission"]["tx_pool"];
            for field in ["aggregate_dry_run_cycles", "tx_pool_cycles", "fee_shannons"] {
                ensure!(left[field].is_u64() && left[field] == right[field], "{name}: {field} differs");
            }
            settlements.push(dev);
        }
        if name == "observation-append" {
            let ids = check_bundle(offline_report(dev).context("append has no Developer bundle")?, "compiled")?;
            ensure!(ids.iter().any(|id| id.starts_with("price-observation-")), "append omitted the authored page Type");
            appends.push(dev);
        }
        if name == "read-only-observation-append" {
            let ids = check_bundle(offline_report(dev).context("read-only append has no Developer bundle")?, "compiled")?;
            ensure!(
                ids.iter().any(|id| id.starts_with("read-only-price-observation-")),
                "append omitted the authored read-only page Type"
            );
            read_appends.push(dev);
        }
        if name == "observation-pool-only-transition" {
            ensure!(has_bundle && !pool_only, "expected one committed pool transition outside the page");
            pool_only = true;
        }
        if REJECTIONS.contains(&name) {
            let program = if name.starts_with("read-only-") { "read-only-price-observation" } else { "price-observation" };
            ensure!(
                dev["status"] == "node-dry-run-rejected"
                    && dev["submitted"] == false
                    && arc["submitted"] == false
                    && dev["observation"]["matched_expected"] == true
                    && dev["observation"] == arc["observation"]
                    && dev["expected_verifiers"] == serde_json::json!([program])
                    && arc["expected_verifiers"] == dev["expected_verifiers"]
                    && rejects.insert(name),
                "{name}: incorrect page rejection"
            );
        }
    }
    ensure!(pool_only && rejects.len() == REJECTIONS.len(), "incomplete observation rejection suite");
    let samples = check_samples(&appends, &observation["observation_page"], &observation["page_type"], false)?;
    let reads = check_samples(&read_appends, &observation["read_only_page"], &observation["read_only_page_type"], true)?;
    ensure!(samples == reads, "{lane}: page architectures disagree on sampled revisions or cumulative values");
    let original = observation["observation_page"].as_array().context("missing co-spend pages")?;
    let separate = observation["read_only_page"].as_array().context("missing read-only pages")?;
    for (left, right) in original.iter().zip(separate) {
        for field in ["pool_predecessor", "header", "page_data"] {
            ensure!(left[field] == right[field], "{lane}: page architectures differ in {field}");
        }
    }
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &settlements, cellc, DeveloperReplay::Shared)?;
    Ok(samples)
}

pub fn check(split_dev: &Path, split_arc: &Path, unified_dev: &Path, unified_arc: &Path, cellc: &Path) -> Result<()> {
    let split = check_lane(split_dev, split_arc, cellc, "concentrated-observation-split")?;
    let unified = check_lane(unified_dev, unified_arc, cellc, "concentrated-observation-unified")?;
    ensure!(split == unified, "observed revision, interval or financial sample differs between receipt architectures");
    println!("Both receipt architectures committed matching co-spend and read-only price observations");
    Ok(())
}
