//! Compare the same generated economic history across extension deliveries.

use super::*;

pub(crate) fn compare(child: &Path, receipt: &Path, destination: &Path) -> Result<()> {
    let [child, receipt] = [child, receipt].map(fs::read);
    let data = [child?, receipt?];
    let [child, receipt] = data.each_ref().map(|bytes| serde_json::from_slice::<Value>(bytes));
    let [child, receipt] = [child?, receipt?];
    for field in [
        "ckb_binary_hash",
        "genesis_header_hash",
        "compiler_binary_hash",
        "application_binary_hash",
        "model_blake2b",
        "replay_blake2b",
    ] {
        ensure!(child[field].is_string() && child[field] == receipt[field], "extension architectures differ in {field}");
    }
    let a = &child["extension_campaign"];
    let b = &receipt["extension_campaign"];
    for field in ["seed", "plan", "opening", "closing", "limits", "reference_blake2b", "replay_blake2b"] {
        ensure!(!a[field].is_null() && a[field] == b[field], "extension histories differ in {field}");
    }
    let controls = [
        ("range-fee-rejects-governor-change", 47),
        ("range-fee-rejects-governor-change", 47),
        ("range-treasury-rejects-excess-collection", 5),
    ];
    for replay in [&child, &receipt] {
        let rejected = replay["rejected"].as_array().context("missing campaign rejection controls")?;
        ensure!(rejected.len() == controls.len(), "incomplete campaign rejection controls");
        for (row, (name, exit)) in rejected.iter().zip(controls) {
            ensure!(row["case"] == name && row["rejection"]["error_code"] == exit, "different outcome for {name}");
        }
    }
    let child_postings = a["postings"].as_array().context("missing signed child postings")?;
    let receipt_postings = b["postings"].as_array().context("missing signed receipt Type postings")?;
    ensure!(child_postings.len() == 8 && receipt_postings.len() == child_postings.len(), "incomplete signed extension campaign");
    for (index, (child, receipt)) in child_postings.iter().zip(receipt_postings).enumerate() {
        for field in ["command", "effect", "accounts"] {
            ensure!(child[field] == receipt[field], "extension posting {index} differs in {field}");
        }
    }
    let mut metrics = Vec::new();
    for (architecture, replay, postings) in [("child", &child, child_postings), ("type", &receipt, receipt_postings)] {
        ensure!(
            replay["schema"] == "cellscript-finance-solvency-replay-v1"
                && replay["status"] == "passed"
                && replay["evidence_tier"] == "stateful-local-node"
                && replay["lane"] == format!("extension-campaign-{architecture}"),
            "missing qualified {architecture} campaign"
        );
        let mut costs = Vec::new();
        for posting in postings {
            let mut measured = [0; 3];
            for (slot, name) in ["cycles", "transaction_bytes", "witness_bytes"].into_iter().enumerate() {
                measured[slot] = number(&posting[name])?;
                ensure!(measured[slot] <= number(&a["limits"][name])?, "{architecture} exceeded shared {name} limit");
            }
            costs.push(measured);
        }
        metrics.push(
            json!({"architecture":architecture,"pairs":costs.len(),"total_cycles":costs.iter().map(|row| row[0]).sum::<u64>(),
            "peak_cycles":costs.iter().map(|row|row[0]).max(),"peak_transaction_bytes":costs.iter().map(|row|row[1]).max(),
            "peak_witness_bytes":costs.iter().map(|row|row[2]).max()}),
        );
    }
    let [child_digest, receipt_digest] = data.each_ref().map(|bytes| ckb_blake2b256(bytes).map(|hash| hex0x(&hash)));
    let report = json!({"schema":"cellscript-finance-extension-campaign-comparison-v1","status":"passed",
        "seed":a["seed"],"child_replay":child_digest?,"type_replay":receipt_digest?,"limits":a["limits"],
        "rejection_controls":controls,"metrics":metrics});
    fs::write(destination, serde_json::to_vec_pretty(&report)?).with_context(|| format!("write {}", destination.display()))
}
