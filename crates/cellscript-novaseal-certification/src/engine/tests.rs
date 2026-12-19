use super::bitcoin_anchors::expected_btc_spv_scenario;
use super::bitcoin_anchors::expected_public_btc_anchor_pointer;
use super::bitcoin_anchors::expected_public_btc_commitment_hash_pointer;
use super::bitcoin_proofs::bitcoin_display_hash;
use super::bitcoin_proofs::bitcoin_internal_hash_from_display;
use super::bitcoin_proofs::bitcoin_merkle_root_display;
use super::bitcoin_proofs::btc_sealed_utxo_commitment_hash;
use super::bitcoin_proofs::btc_spv_proof_material_hash;
use super::bitcoin_proofs::parse_bitcoin_tx;
use super::bitcoin_proofs::parse_bitcoin_tx_hex;
use super::bitcoin_proofs::validate_btc_transaction_binding;
use super::endpoint_evidence::external_endpoint_coverage_summary;
use super::endpoint_evidence::fiber_node_execution_summary;
use super::evidence_adapters::validate_btc_spv_evidence_adapter_detail_with_sources;
use super::evidence_adapters::validate_external_attestation_adapter_detail_with_sources;
use super::evidence_adapters::validate_external_evidence_handoff_detail;
use super::external_evidence::validate_attestation_templates;
use super::external_evidence::validate_bip340_tcb_source_inventory;
use super::external_evidence::validate_security_audit_coverage;
use super::live_reports::agreement_live_summary_passed;
use super::live_reports::core_live_summary_passed;
use super::package_sources::canonical_schema_hash;
use super::package_sources::canonical_schema_lines;
use super::package_sources::expected_files;
use super::package_sources::read_cell_sources;
use super::profile_packages::validate_fiber_candidate_profile_package;
use super::provenance::provenance_summary;
use super::provenance::source_tree_hash;
use super::provenance::source_tree_hash_with_options;
use super::provenance::SourceTree;
use super::readiness::build_planned_profile_matrix;
use super::report_files::json_load_path;
use super::report_files::json_load_path_optional;
use super::report_origins::is_external_identity;
use super::report_origins::is_https_report_uri;
use super::stateful_acceptance::stateful_acceptance_status;
use super::stateful_acceptance::stateful_live_acceptance_blockers;
use super::wallet_and_operator::validate_profile_operator_fixture_detail;
use super::wallet_and_operator::validate_service_builder_fixture_detail;
use super::*;
use std::path::PathBuf;

include!("tests/report_fixtures.rs");
include!("tests/source_provenance.rs");
include!("tests/evidence_handoff.rs");
include!("tests/attestation_adapter.rs");
include!("tests/spv_adapter.rs");
include!("tests/attestation_templates.rs");
include!("tests/btc_spv_evidence.rs");
include!("tests/external_attestation.rs");
include!("tests/stateful_and_fiber.rs");
include!("tests/security_audit.rs");
include!("tests/readiness.rs");
include!("tests/bitcoin_and_report_origins.rs");

#[test]
fn action_inventory_recognizes_current_visibilities_only() {
    let source = r#"
pub action exported() {}
pub(package) action local() {}
private action internal() {}
action entry() {}
public action retired() {}
// pub action commented() {}
"#;
    let actions = find_actions(source);
    assert_eq!(actions.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["exported", "local", "internal", "entry"]);
}
