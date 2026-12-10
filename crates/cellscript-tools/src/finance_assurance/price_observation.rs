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
const ESCROW_REJECTIONS: &[(&str, usize, u64)] = &[
    ("price-escrow-wrong-price", 2, 5),
    ("price-escrow-wrong-page-type", 2, 17),
    ("price-escrow-redirected-release", 2, 47),
    ("price-escrow-stale-pool", 1, 5),
    ("price-escrow-early-refund-wire", 1, 5),
];

#[derive(Debug, PartialEq, Eq)]
struct Sample {
    revision: u64,
    elapsed: u64,
    price: u64,
    tick: u64,
    liquidity: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct EscrowWindow {
    start_revision: u64,
    end_revision: u64,
    elapsed_millis: u64,
    price_q32: u64,
    biased_tick: u64,
    mean_liquidity: u64,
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
                && data.as_ref() == bytes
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

fn check_escrow(observation: &Value, releases: &[&Value], refund: &Value, samples: &[Sample]) -> Result<EscrowWindow> {
    let market = &observation["price_escrow"];
    let quotes = market["releases"].as_array().context("missing authenticated consumer quotes")?;
    ensure!(quotes.len() == 2 && releases.len() == quotes.len(), "both publishers need a committed escrow release");
    let [_, start_sample, _, expected] = samples else { anyhow::bail!("missing market model for the quote window") };
    let mut windows = Vec::new();
    for ((verified, case), field) in quotes.iter().zip(releases).zip(["observation_page", "read_only_page"]) {
        let Some([_, first, _, head]) = observation[field].as_array().map(Vec::as_slice) else {
            anyhow::bail!("missing released page history");
        };
        let tx = packed::Transaction::from_slice(&hex_field(case, "transaction")?)?.into_view();
        let page = packed::OutPoint::from_slice(&hex_field(verified, "page")?)?;
        let pool = packed::OutPoint::from_slice(&hex_field(verified, "pool")?)?;
        let (output, data) = tx.output_with_data(0).context("missing authenticated escrow payout")?;
        let input = packed::CellOutput::from_slice(&hex_field(&case["inputs"][0], "output")?)?;
        let paid = u64::from(output.capacity());
        let head_hash = hex0x(&serde_json::from_value::<[u8; 32]>(verified["head"]["hash"].clone())?);
        let pool_hash = hex0x(&serde_json::from_value::<[u8; 32]>(verified["anchor"]["hash"].clone())?);
        ensure!(
            verified["page"] == head["page_out_point"]
                && head_hash == head["header"]
                && verified["prior_tip_rejected"] == true
                && verified["wallet_age_guard_rejected"] == true
                && [page, pool].iter().all(|point| {
                    tx.cell_deps().into_iter().any(|dep| &dep.out_point() == point) && tx.input_pts_iter().all(|input| &input != point)
                }),
            "consumer did not read its live page and pool dependencies"
        );
        ensure!(
            [head_hash, pool_hash].iter().all(|hash| tx.header_deps().into_iter().any(|dep| &hex0x(dep.as_slice()) == hash))
                && output.type_().to_opt().is_none()
                && data.is_empty()
                && paid == u64::from(input.capacity())
                && verified["released_shannons"] == paid
                && verified["payout"] == hex0x(packed::OutPoint::new(tx.hash(), 0).as_slice()),
            "consumer release changed the authenticated header or capacity"
        );
        let quote = &verified["quote"];
        let start = quote["start_millis"].as_u64().context("missing escrow window start")?;
        let end = quote["end_millis"].as_u64().context("missing escrow window end")?;
        ensure!(
            head["timestamp_millis"] == end
                && head["revision"] == quote["end_revision"]
                && first["timestamp_millis"] == start
                && first["revision"] == quote["start_revision"]
                && end.checked_sub(start) == Some(12000)
                && quote["price_q32"] == expected.price
                && quote["biased_tick"] == expected.tick
                && quote["mean_liquidity"] == expected.liquidity,
            "escrow quote does not match its admitted fixture window"
        );
        windows.push(quote.clone());
    }
    ensure!(windows[0] == windows[1], "consumer quotes differ between publishers");
    let recorded = &market["stale_refund"];
    let tx = packed::Transaction::from_slice(&hex_field(refund, "transaction")?)?.into_view();
    let input = packed::CellOutput::from_slice(&hex_field(&refund["inputs"][0], "output")?)?;
    let (output, data) = tx.output_with_data(0).context("missing refund payout")?;
    let since = u64::from(tx.inputs().get(0).context("missing since-locked input")?.since());
    let amount = u64::from(output.capacity());
    ensure!(
        recorded["sdk"] == "stale-pool-anchor"
            && recorded["refund_since"] == since
            && since > 0
            && recorded["refunded_shannons"] == amount
            && amount == u64::from(input.capacity())
            && output.lock() == input.lock()
            && output.type_().to_opt().is_none()
            && data.is_empty()
            && tx.header_deps().is_empty(),
        "missing authenticated refund after the stale window"
    );
    Ok(EscrowWindow {
        start_revision: start_sample.revision,
        end_revision: expected.revision,
        elapsed_millis: expected.elapsed - start_sample.elapsed,
        price_q32: expected.price,
        biased_tick: expected.tick,
        mean_liquidity: expected.liquidity,
    })
}

fn check_lane(developer_dir: &Path, architect_dir: &Path, cellc: &Path, lane: &str) -> Result<(Vec<Sample>, EscrowWindow)> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == lane, "expected {lane} reports");
    let observation = &developer["concentrated_pools"];
    ensure!(observation == &architect["concentrated_pools"], "{lane}: confirmed observations differ");
    let mut settlements = Vec::new();
    let mut appends = Vec::new();
    let mut read_appends = Vec::new();
    let mut rejects = BTreeSet::new();
    let mut escrow_rejects = BTreeMap::new();
    let mut releases = Vec::new();
    let mut refund = None;
    let mut funded = 0;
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
        if let Some((_, _, code)) = ESCROW_REJECTIONS.iter().find(|(expected, _, _)| *expected == name) {
            ensure!(
                dev["status"] == "node-dry-run-rejected"
                    && dev["submitted"] == false
                    && arc["submitted"] == false
                    && dev["observation"]["matched_expected"] == true
                    && dev["observation"]["expected"]["error_code"] == *code
                    && dev["observation"] == arc["observation"]
                    && dev["expected_verifiers"] == serde_json::json!(["price-gated-escrow"])
                    && arc["expected_verifiers"] == dev["expected_verifiers"],
                "{name}: incorrect consumer rejection"
            );
            *escrow_rejects.entry(name).or_insert(0usize) += 1;
        }
        if matches!(name, "price-escrow-fund" | "price-escrow-release" | "price-escrow-refund") {
            let ids = check_bundle(offline_report(dev).context("escrow case lacks a Developer bundle")?, "compiled")?;
            ensure!(has_bundle && ids.iter().any(|id| id.starts_with("price-gated-escrow-")), "case omitted the escrow Type");
            match name {
                "price-escrow-fund" => funded += 1,
                "price-escrow-release" => releases.push(dev),
                _ => ensure!(refund.replace(dev).is_none(), "duplicate price escrow refund"),
            }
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
    ensure!(
        funded == 3 && ESCROW_REJECTIONS.iter().all(|(case, count, _)| escrow_rejects.get(case) == Some(count)),
        "incomplete external price consumer cases"
    );
    let quotes = check_escrow(observation, &releases, refund.context("missing committed escrow refund")?, &samples)?;
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &settlements, cellc, DeveloperReplay::Shared)?;
    Ok((samples, quotes))
}

pub fn check(split_dev: &Path, split_arc: &Path, unified_dev: &Path, unified_arc: &Path, cellc: &Path) -> Result<()> {
    let split = check_lane(split_dev, split_arc, cellc, "concentrated-observation-split")?;
    let unified = check_lane(unified_dev, unified_arc, cellc, "concentrated-observation-unified")?;
    ensure!(split == unified, "observed revision, interval or financial sample differs between receipt architectures");
    println!("Both receipt architectures committed matching observations and external escrow quotes");
    Ok(())
}
