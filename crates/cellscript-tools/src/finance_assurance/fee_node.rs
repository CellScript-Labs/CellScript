//! Compare signed governed extension settlements under both assurance modes.

use super::{compare_bundle, execution_observation, load_pair, paired_cases, qualify_pair, DeveloperReplay};
use anyhow::{bail, ensure, Context, Result};
use std::{collections::BTreeMap, path::Path};

pub fn check(developer_dir: &Path, architect_dir: &Path, cellc: &Path) -> Result<()> {
    let (developer, architect) = load_pair(developer_dir, architect_dir)?;
    ensure!(developer["selected_lane"] == "fee-extension", "expected the governed fee-extension lane");
    let mut route_coverage = BTreeMap::<&str, (usize, usize, usize)>::new();
    let mut settlements = Vec::new();
    for (developer, architect) in paired_cases(&developer, &architect)? {
        let name = developer["case"].as_str().context("missing fee-extension case name")?;
        let route = developer["fee_route"].as_str().context("missing fee route")?;
        ensure!(
            execution_observation(developer.clone()) == execution_observation(architect.clone()),
            "{route}/{name}: signed bytes or node observations differ"
        );
        let has_bundle = compare_bundle(developer, architect, name)?;
        let (committed, rejected, bundled) = route_coverage.entry(route).or_default();
        match developer["status"].as_str() {
            Some("node-committed") => {
                ensure!(
                    developer["transaction"].as_str().is_some_and(|bytes| bytes.starts_with("0x") && bytes.len() > 2)
                        && developer["node_admission"]["tx_pool"]["cycles"].is_string(),
                    "{route}/{name}: missing signed transaction or node cycles"
                );
                *committed += 1;
                if has_bundle {
                    *bundled += 1;
                    settlements.push(developer);
                }
            }
            Some("node-dry-run-rejected") => {
                ensure!(
                    !has_bundle
                        && developer["rejection_stage"] == "actual-node-script-execution"
                        && developer["submitted"] == false
                        && developer["transaction"].as_str().is_some_and(|bytes| bytes.starts_with("0x") && bytes.len() > 2)
                        && developer["expected_verifier_code_hashes"].as_array().is_some_and(|hashes| !hashes.is_empty()),
                    "{route}/{name}: missing signed verifier rejection"
                );
                *rejected += 1;
            }
            Some("matched") => ensure!(!has_bundle, "{route}/{name}: observation unexpectedly admitted a bundle"),
            _ => bail!("{route}/{name}: unexpected case status"),
        }
    }
    ensure!(
        route_coverage == BTreeMap::from([("child", (16, 6, 11)), ("state-type", (16, 6, 11))]),
        "incomplete fee route coverage (committed, rejected, bundled): {route_coverage:?}"
    );
    qualify_pair(developer_dir, architect_dir, &developer, &architect, &settlements, cellc, DeveloperReplay::Shared)
}
