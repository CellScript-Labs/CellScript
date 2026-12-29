//! HIGH-16: a compatibility report's generated Fiber configuration depends on
//! exactly the live-verified code Cell and names a well-formed authority.
use cellscript_fiber_adapter::{
    build_fiber_udt_config, check_path_for, CodeDeploymentIdentity, DependencyMode, FiberCompatibilityReportV1, FiberUdtArgInfo,
    FiberUdtDep, LiveCellDepEvidence, OperationalState, OutPointRef, ResolvedAssetScript, ResolvedAssetScriptSource, ScriptIdentity,
};
use serde_json::json;
use std::path::{Path, PathBuf};

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

fn cell_dep(byte: u8, index: u32) -> FiberUdtDep {
    serde_json::from_value(json!({
        "cell_dep": { "out_point": { "tx_hash": format!("0x{}", format!("{byte:02x}").repeat(32)), "index": format!("0x{index:x}") }, "dep_type": "code" }
    }))
    .unwrap()
}

/// A report carried to the configured state by its ordinary binding chain.
fn configured() -> (FiberCompatibilityReportV1, ScriptIdentity, FiberUdtDep) {
    let checked =
        check_path_for(repository_root().join("examples/fiber/ordinary_fungible.cell"), "FiberToken").expect("the Fiber example");
    let artifact_hash = checked.descriptor.artifact_hash.clone();
    let mut report = FiberCompatibilityReportV1::new_static(
        checked.descriptor,
        "devnet",
        cellscript_fiber_adapter::AUDITED_FIBER_REVISION,
        format!("0x{}", "11".repeat(32)),
    )
    .unwrap();
    let out_point = OutPointRef { tx_hash: format!("0x{}", "22".repeat(32)), index: 0 };
    let live = LiveCellDepEvidence {
        mode: DependencyMode::Direct,
        dependency: cell_dep(0x22, 0),
        resolved_out_point: out_point.clone(),
        live: true,
        artifact_hash_verified: true,
        code_identity_verified: true,
    };
    report
        .bind_deployment(
            CodeDeploymentIdentity {
                artifact_hash: artifact_hash.clone(),
                deployment_name: "token".to_string(),
                code_hash: artifact_hash.clone(),
                hash_type: "data2".to_string(),
                code_cell_out_point: out_point.clone(),
                code_cell_type_id: None,
            },
            live.clone(),
        )
        .unwrap();
    let asset = ScriptIdentity { code_hash: artifact_hash, hash_type: "data2".to_string(), args: format!("0x{}", "01".repeat(32)) };
    report
        .bind_asset_script(ResolvedAssetScript {
            script: asset.clone(),
            source: ResolvedAssetScriptSource::VerifiedLiveAssetCell { out_point },
            data_length_bytes: 16,
        })
        .unwrap();
    (report, asset, live.dependency)
}

#[test]
fn a_generated_configuration_depends_on_exactly_the_live_verified_code_cell() {
    let (mut report, asset, live) = configured();
    let (config, matcher) = build_fiber_udt_config("FiberToken", &asset, None, vec![live.clone()]).unwrap();
    report.bind_configuration(config.clone(), matcher.clone()).unwrap();
    assert_eq!(report.status, OperationalState::LocalNodeConfiguredRestartRequired);
    report.validate().unwrap();

    // Another Cell beside the verified one, or in place of it.
    for dependencies in [vec![live.clone(), cell_dep(0x33, 0)], vec![cell_dep(0x33, 0)]] {
        let mut unbound = report.clone();
        unbound.status = OperationalState::AssetScriptResolved;
        unbound.matcher = None;
        unbound.generated_config = None;
        unbound.binding.configuration_hash = None;
        let mut other = config.clone();
        other.cell_deps = dependencies.clone();
        let error = unbound.bind_configuration(other, matcher.clone()).unwrap_err().to_string();
        assert!(error.contains("live-verified code Cell"), "{error}");

        // A report that only claims the state is refused the same way.
        let mut forged = report.clone();
        forged.generated_config.as_mut().unwrap().cell_deps = dependencies;
        let error = forged.validate().unwrap_err().to_string();
        assert!(error.contains("live-verified code Cell"), "{error}");
    }
}

#[test]
fn malformed_authority_args_are_refused_by_every_report_validation() {
    let (report, asset, live) = configured();
    // A tag other than 0x01, a hash one byte short or long, and args that
    // are no authority at all. A 32-byte hash is a Lock Script hash whatever
    // its first byte; 0x01 before 32 bytes names a Type Script hash.
    for (args, rejected) in [
        (format!("0x02{}", "22".repeat(32)), true),
        (format!("0x{}", "22".repeat(31)), true),
        (format!("0x{}", "22".repeat(33)), true),
        (format!("0x01{}", "22".repeat(31)), false),
        (format!("0x{}", "22".repeat(32)), false),
        (format!("0x01{}", "22".repeat(32)), false),
    ] {
        let config: FiberUdtArgInfo = serde_json::from_value(json!({
            "name": "FiberToken",
            "script": { "code_hash": asset.code_hash, "hash_type": asset.hash_type, "args": format!("^{args}$") },
            "auto_accept_amount": null,
            "cell_deps": [live],
        }))
        .unwrap();
        let mut claimed = report.clone();
        claimed.status = OperationalState::LocalNodeConfiguredRestartRequired;
        claimed.generated_config = Some(config.clone());
        claimed.matcher = Some(
            serde_json::from_value(json!({
                "intended_args": args, "matcher": format!("^{args}$"), "intended_match": true, "empty_rejected": true,
                "prefix_rejected": true, "suffix_rejected": true, "neighbour_rejected": true,
            }))
            .unwrap(),
        );
        if rejected {
            let error = config.validate().unwrap_err().to_string();
            assert!(error.contains("32-byte input Lock Script hash"), "{args}: {error}");
            let error = claimed.validate().unwrap_err().to_string();
            assert!(error.contains("32-byte input Lock Script hash"), "{args}: {error}");
        } else {
            config.validate().unwrap();
            // The args are well-formed; the claim still fails on the asset it names.
            assert!(claimed.validate().is_err());
        }
    }
}
