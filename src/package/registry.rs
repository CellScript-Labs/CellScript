//! Public artifact registry and local fixture support for CellScript packages.
//!
//! Production resolution reads accepted package state from the public registry
//! API, then downloads and verifies the registry's immutable source snapshot.
//! The repository URL and tag remain provenance/audit fields rather than an
//! availability dependency. The Git discovery index is retained only for the
//! explicit offline fixture editing commands; dependency resolution never
//! falls back to it.
//!
//! Resolution priority: path > git > registry

use crate::error::{CompileError, Result};
use crate::package::PackageManifest;
#[cfg(feature = "cli")]
use base64::Engine;
use serde::{Deserialize, Serialize};
#[cfg(feature = "cli")]
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Discovery Index
// ---------------------------------------------------------------------------

/// Default discovery index repository URL.
pub const DEFAULT_REGISTRY_URL: &str = "https://github.com/cellscript/cellscript-registry";
pub const REGISTRY_URL_ENV: &str = "CELLSCRIPT_REGISTRY_URL";
pub const DEFAULT_PUBLIC_REGISTRY_ORIGIN: &str = "https://api.registry.cellscript.dev";
pub const REGISTRY_API_URL_ENV: &str = "CELLSCRIPT_REGISTRY_API_URL";
pub const REGISTRY_ORIGIN_ENV: &str = "CELLSCRIPT_REGISTRY_ORIGIN";
pub const REGISTRY_AUTH_PROTOCOL: &str = "cellscript-registry-auth-v1";
pub const AUTHORIZE_CAPABILITY_ACTION: &str = "authorize_capability";
pub const REVOKE_CAPABILITY_ACTION: &str = "revoke_capability";
pub const REGISTRY_PUBLISH_PROTOCOL: &str = "cellscript-registry-publish-v1";
pub const PUBLISH_ACTION: &str = "publish";

/// Compute the cross-process identity of a parsed package manifest.
///
/// `PackageManifest` contains hash maps, so serializing it directly can emit a
/// different key order in another process. Registry identities must instead
/// hash recursively key-sorted JSON so the publisher and isolated verifier
/// agree for the same `Cell.toml`.
pub fn compute_package_manifest_hash(manifest: &PackageManifest) -> Result<String> {
    let value = serde_json::to_value(manifest)
        .map_err(|error| CompileError::without_span(format!("failed to serialize package manifest for digest: {error}")))?;
    let bytes = serde_json::to_vec(&crate::canonical_json::canonical_json_value(&value))
        .map_err(|error| CompileError::without_span(format!("failed to serialize canonical package manifest: {error}")))?;
    Ok(crate::hex_encode(&crate::ckb_blake2b256(&bytes)))
}

pub const ARTIFACT_PROFILE_CONTRACT_SCHEMA: &str = "cellscript-registry-profile-contract-v1";
pub const LS_IDL_INTERFACE_SCHEMA: &str = "cellscript-registry-ls-idl-interface-v1";
pub const LS_IDL_CONTENT_TYPE: &str = "application/vnd.ckb.ls-idl+json";
pub const LS_IDL_FORMAT_VERSION: &str = "0.1";
pub const MAX_LS_IDL_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, Default)]
pub struct ArtifactContractHashes<'a> {
    pub artifact_hash: Option<&'a str>,
    pub abi_hash: Option<&'a str>,
    pub abi_sha256: Option<&'a str>,
    pub executable_ls_idl_bound: Option<bool>,
    pub build_recipe_hash: Option<&'a str>,
    pub audit_report_hash: Option<&'a str>,
}

pub fn canonical_artifact_contract_json(value: &serde_json::Value) -> std::result::Result<String, String> {
    serde_json::to_string(&crate::canonical_json::canonical_json_value(value))
        .map_err(|error| format!("failed to serialize canonical artifact profile contract: {error}"))
}

pub fn validate_artifact_profile_contract(
    artifact_kind: &str,
    profile: &str,
    value: &serde_json::Value,
    hashes: ArtifactContractHashes<'_>,
) -> std::result::Result<(), String> {
    let contract = registry_contract_object(value, "profile contract")?;
    registry_exact_keys(
        contract,
        &["schema", "artifact_kind", "profile", "build", "security", "ckb", "interface", "verifier", "reproduction", "copy"],
        "profile contract",
    )?;
    registry_require_literal(contract, "schema", ARTIFACT_PROFILE_CONTRACT_SCHEMA, "profile contract")?;
    registry_require_literal(contract, "artifact_kind", artifact_kind, "profile contract")?;
    registry_require_literal(contract, "profile", profile, "profile contract")?;

    match (artifact_kind, profile) {
        ("runtime_verifier", "ckb_executable") => {
            let reproducible = validate_registry_build_contract(contract, None)?;
            validate_registry_security_contract(contract, hashes.audit_report_hash)?;
            validate_registry_ckb_contract(contract)?;
            validate_registry_abi_contract(contract, hashes.abi_hash)?;
            validate_registry_reproduction_contract(contract, reproducible, hashes)?;
            let verifier = registry_required_object(contract, "verifier", "profile contract")?;
            registry_exact_keys(verifier, &["verifier_id", "ipc_abi", "ipc_abi_hash"], "verifier")?;
            registry_require_nonempty_string(verifier, "verifier_id", "verifier")?;
            registry_require_nonempty_string(verifier, "ipc_abi", "verifier")?;
            registry_require_matching_hash(verifier, "ipc_abi_hash", hashes.abi_hash, "verifier")?;
            registry_forbid_keys(contract, &["interface", "copy"], "profile contract")?;
        }
        ("deployable_contract", "ckb_executable") => {
            let reproducible = validate_registry_build_contract(contract, None)?;
            validate_registry_security_contract(contract, hashes.audit_report_hash)?;
            validate_registry_ckb_contract(contract)?;
            validate_registry_abi_contract(contract, hashes.abi_hash)?;
            validate_registry_ls_idl_interface(contract, hashes)?;
            validate_registry_reproduction_contract(contract, reproducible, hashes)?;
            registry_forbid_keys(contract, &["verifier", "copy"], "profile contract")?;
        }
        ("reproducible_binary", "reproducible_build") => {
            validate_registry_build_contract(contract, Some(true))?;
            validate_registry_security_contract(contract, hashes.audit_report_hash)?;
            registry_forbid_keys(contract, &["ckb", "interface", "verifier", "copy"], "profile contract")?;
            validate_registry_reproduction_contract(contract, true, hashes)?;
        }
        ("template", "copy_material") => {
            registry_forbid_keys(
                contract,
                &["build", "security", "ckb", "interface", "verifier", "reproduction"],
                "profile contract",
            )?;
            let copy = registry_required_object(contract, "copy", "profile contract")?;
            registry_exact_keys(copy, &["format", "entrypoint"], "copy")?;
            registry_require_one_of(copy, "format", &["file_map_v1"], "copy")?;
            registry_require_nonempty_string(copy, "entrypoint", "copy")?;
        }
        _ => return Err(format!("artifact kind '{artifact_kind}' does not match profile '{profile}'")),
    }
    Ok(())
}

fn validate_registry_build_contract(
    contract: &serde_json::Map<String, serde_json::Value>,
    expected_reproducible: Option<bool>,
) -> std::result::Result<bool, String> {
    let build = registry_required_object(contract, "build", "profile contract")?;
    registry_exact_keys(build, &["target", "toolchain", "profile", "source_revision", "reproducible"], "build")?;
    registry_require_nonempty_string(build, "target", "build")?;
    registry_require_nonempty_string(build, "toolchain", "build")?;
    registry_require_nonempty_string(build, "profile", "build")?;
    registry_require_nonempty_string(build, "source_revision", "build")?;
    let reproducible = build
        .get("reproducible")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| "build.reproducible must be a boolean".to_string())?;
    if let Some(expected) = expected_reproducible
        && reproducible != expected
    {
        return Err(format!("build.reproducible must be {expected}"));
    }
    Ok(reproducible)
}

fn validate_registry_reproduction_contract(
    contract: &serde_json::Map<String, serde_json::Value>,
    reproducible: bool,
    hashes: ArtifactContractHashes<'_>,
) -> std::result::Result<(), String> {
    if !reproducible {
        registry_forbid_keys(contract, &["reproduction"], "profile contract")?;
        if hashes.build_recipe_hash.is_some() {
            return Err("a build_recipe object requires build.reproducible=true".to_string());
        }
        return Ok(());
    }
    let reproduction = registry_required_object(contract, "reproduction", "profile contract")?;
    registry_exact_keys(reproduction, &["environment", "command", "recipe_hash", "expected_artifact_hash"], "reproduction")?;
    registry_require_nonempty_string(reproduction, "environment", "reproduction")?;
    registry_require_nonempty_string(reproduction, "command", "reproduction")?;
    registry_require_matching_hash(reproduction, "recipe_hash", hashes.build_recipe_hash, "reproduction")?;
    registry_require_matching_hash(reproduction, "expected_artifact_hash", hashes.artifact_hash, "reproduction")
}

fn validate_registry_security_contract(
    contract: &serde_json::Map<String, serde_json::Value>,
    audit_report_hash: Option<&str>,
) -> std::result::Result<(), String> {
    let security = registry_required_object(contract, "security", "profile contract")?;
    registry_exact_keys(security, &["status", "audit_report_hash"], "security")?;
    let status = registry_require_one_of(security, "status", &["unaudited", "review_required", "audited", "rejected"], "security")?;
    if status == "audited" || security.contains_key("audit_report_hash") {
        registry_require_matching_hash(security, "audit_report_hash", audit_report_hash, "security")?;
    } else if audit_report_hash.is_some() {
        return Err("security.audit_report_hash must bind the supplied audit_report object".to_string());
    }
    Ok(())
}

fn validate_registry_ckb_contract(contract: &serde_json::Map<String, serde_json::Value>) -> std::result::Result<(), String> {
    let ckb = registry_required_object(contract, "ckb", "profile contract")?;
    registry_exact_keys(ckb, &["vm_version", "script_role", "hash_type", "dep_type", "abi_hash"], "ckb")?;
    registry_require_one_of(ckb, "vm_version", &["0", "1", "2"], "ckb")?;
    registry_require_one_of(ckb, "script_role", &["lock", "type", "dual_role", "helper"], "ckb")?;
    registry_require_one_of(ckb, "hash_type", &["data", "data1", "data2", "type"], "ckb")?;
    registry_require_one_of(ckb, "dep_type", &["code", "dep_group"], "ckb")?;
    Ok(())
}

fn validate_registry_abi_contract(
    contract: &serde_json::Map<String, serde_json::Value>,
    expected: Option<&str>,
) -> std::result::Result<(), String> {
    let ckb = registry_required_object(contract, "ckb", "profile contract")?;
    registry_require_matching_hash(ckb, "abi_hash", expected, "ckb")
}

fn validate_registry_ls_idl_interface(
    contract: &serde_json::Map<String, serde_json::Value>,
    hashes: ArtifactContractHashes<'_>,
) -> std::result::Result<(), String> {
    let Some(interface_value) = contract.get("interface") else {
        return Ok(());
    };
    let interface = registry_contract_object(interface_value, "interface")?;
    registry_exact_keys(
        interface,
        &["schema", "format", "format_version", "object_role", "content_type", "encoding", "commitment"],
        "interface",
    )?;
    registry_require_literal(interface, "schema", LS_IDL_INTERFACE_SCHEMA, "interface")?;
    registry_require_literal(interface, "format", "ls-idl", "interface")?;
    registry_require_literal(interface, "format_version", LS_IDL_FORMAT_VERSION, "interface")?;
    registry_require_literal(interface, "object_role", "abi", "interface")?;
    registry_require_literal(interface, "content_type", LS_IDL_CONTENT_TYPE, "interface")?;
    registry_require_literal(interface, "encoding", "linear-le-v0", "interface")?;

    let ckb = registry_required_object(contract, "ckb", "profile contract")?;
    registry_require_literal(ckb, "script_role", "lock", "ckb")?;
    let commitment = registry_required_object(interface, "commitment", "interface")?;
    registry_exact_keys(commitment, &["algorithm", "placement", "digest"], "interface.commitment")?;
    registry_require_literal(commitment, "algorithm", "sha256", "interface.commitment")?;
    registry_require_literal(commitment, "placement", "code-cell-data-suffix-32", "interface.commitment")?;
    registry_require_matching_hash(commitment, "digest", hashes.abi_sha256, "interface.commitment")?;
    if hashes.executable_ls_idl_bound != Some(true) {
        return Err("interface commitment is not the exact 32-byte suffix of the executable object".to_string());
    }
    Ok(())
}

/// Validate the bounded LS-IDL 0.1 document accepted by the Registry profile.
///
/// The digest commits the exact input bytes; this function parses only for
/// schema admission and never reserializes the document as its identity.
pub fn validate_ls_idl_document(bytes: &[u8]) -> std::result::Result<(), String> {
    if bytes.is_empty() || bytes.len() > MAX_LS_IDL_BYTES {
        return Err(format!("LS-IDL must be a non-empty JSON document no larger than {MAX_LS_IDL_BYTES} bytes"));
    }
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|error| format!("LS-IDL is not valid JSON: {error}"))?;
    let document = registry_contract_object(&value, "LS-IDL")?;
    registry_exact_keys(document, &["idl_version", "name", "witness", "description", "script_version", "signing"], "LS-IDL")?;
    for key in ["idl_version", "name", "description", "script_version"] {
        if let Some(value) = document.get(key) {
            let text = value.as_str().ok_or_else(|| format!("LS-IDL.{key} must be a string"))?;
            if text.len() > 1024 {
                return Err(format!("LS-IDL.{key} exceeds the 1024-byte limit"));
            }
        }
    }
    let fields =
        document.get("witness").and_then(serde_json::Value::as_array).ok_or_else(|| "LS-IDL.witness must be an array".to_string())?;
    if fields.len() > 256 {
        return Err("LS-IDL.witness may contain at most 256 fields".to_string());
    }
    let mut names = std::collections::BTreeSet::new();
    for (index, field_value) in fields.iter().enumerate() {
        let label = format!("LS-IDL.witness[{index}]");
        let field = registry_contract_object(field_value, &label)?;
        registry_exact_keys(field, &["name", "type", "required", "description"], &label)?;
        let name = registry_require_nonempty_string(field, "name", &label)?;
        if name.len() > 128 || !names.insert(name) {
            return Err(format!("{label}.name must be unique and no longer than 128 bytes"));
        }
        registry_require_one_of(
            field,
            "type",
            &["uint8", "uint32", "uint64", "secp256k1_sig", "secp256k1_pubkey", "schnorr_sig", "bytes"],
            &label,
        )?;
        if !matches!(field.get("required"), Some(serde_json::Value::Bool(_))) {
            return Err(format!("{label}.required must be a boolean"));
        }
        if let Some(description) = field.get("description") {
            let description = description.as_str().ok_or_else(|| format!("{label}.description must be a string"))?;
            if description.len() > 1024 {
                return Err(format!("{label}.description exceeds the 1024-byte limit"));
            }
        }
    }
    if let Some(signing_value) = document.get("signing") {
        let signing = registry_contract_object(signing_value, "LS-IDL.signing")?;
        registry_exact_keys(signing, &["algorithm", "message", "hasher"], "LS-IDL.signing")?;
        for key in ["algorithm", "message", "hasher"] {
            let value = registry_require_nonempty_string(signing, key, "LS-IDL.signing")?;
            if value.len() > 1024 {
                return Err(format!("LS-IDL.signing.{key} exceeds the 1024-byte limit"));
            }
        }
    }
    Ok(())
}

fn registry_contract_object<'a>(
    value: &'a serde_json::Value,
    label: &str,
) -> std::result::Result<&'a serde_json::Map<String, serde_json::Value>, String> {
    value.as_object().ok_or_else(|| format!("{label} must be a JSON object"))
}

fn registry_required_object<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
    label: &str,
) -> std::result::Result<&'a serde_json::Map<String, serde_json::Value>, String> {
    object
        .get(key)
        .ok_or_else(|| format!("{label}.{key} is required"))
        .and_then(|value| registry_contract_object(value, &format!("{label}.{key}")))
}

fn registry_exact_keys(
    object: &serde_json::Map<String, serde_json::Value>,
    allowed: &[&str],
    label: &str,
) -> std::result::Result<(), String> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(format!("{label}.{key} is not recognised"));
    }
    Ok(())
}

fn registry_forbid_keys(
    object: &serde_json::Map<String, serde_json::Value>,
    forbidden: &[&str],
    label: &str,
) -> std::result::Result<(), String> {
    if let Some(key) = forbidden.iter().find(|key| object.contains_key(**key)) {
        return Err(format!("{label}.{key} is not valid for this artifact kind"));
    }
    Ok(())
}

fn registry_require_literal(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    expected: &str,
    label: &str,
) -> std::result::Result<(), String> {
    let value = registry_require_nonempty_string(object, key, label)?;
    if value != expected {
        return Err(format!("{label}.{key} must be '{expected}'"));
    }
    Ok(())
}

fn registry_require_nonempty_string<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
    label: &str,
) -> std::result::Result<&'a str, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("{label}.{key} must be a non-empty string"))
}

fn registry_require_one_of<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
    allowed: &[&str],
    label: &str,
) -> std::result::Result<&'a str, String> {
    let value = registry_require_nonempty_string(object, key, label)?;
    if !allowed.contains(&value) {
        return Err(format!("{label}.{key} must be one of {}", allowed.join(", ")));
    }
    Ok(value)
}

fn registry_require_hash<'a>(
    object: &'a serde_json::Map<String, serde_json::Value>,
    key: &str,
    label: &str,
) -> std::result::Result<&'a str, String> {
    let value = registry_require_nonempty_string(object, key, label)?;
    let bare = value.strip_prefix("0x").unwrap_or(value);
    if bare.len() != 64 || !bare.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("{label}.{key} must be a 32-byte hexadecimal hash"));
    }
    Ok(value)
}

fn registry_require_matching_hash(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    expected: Option<&str>,
    label: &str,
) -> std::result::Result<(), String> {
    let value = registry_require_hash(object, key, label)?;
    let expected = expected.ok_or_else(|| format!("{label}.{key} has no computed bundle identity to bind"))?;
    if !value.trim_start_matches("0x").eq_ignore_ascii_case(expected.trim_start_matches("0x")) {
        return Err(format!("{label}.{key} does not match the corresponding immutable bundle object"));
    }
    Ok(())
}

/// Effective discovery index URL.
///
/// The environment override is intentionally small: it lets tests and private
/// registries use the same Git-based resolver without adding a separate config
/// file or service dependency.
pub fn default_registry_url() -> String {
    std::env::var(REGISTRY_URL_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_REGISTRY_URL.to_string())
}

/// Effective production artifact API used by dependency resolution.
pub fn resolver_registry_url() -> String {
    std::env::var(REGISTRY_API_URL_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var(REGISTRY_ORIGIN_ENV).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty()))
        .unwrap_or_else(|| DEFAULT_PUBLIC_REGISTRY_ORIGIN.to_string())
}

/// A single entry in the discovery index: maps `namespace/name` to a source repo URL.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryEntry {
    pub name: String,
    pub namespace: String,
    pub source: String,
}

pub struct RegistryResolution {
    pub registry_url: String,
    pub entry: DiscoveryEntry,
    /// Accepted production releases from the public API.
    pub authoritative_index: Option<RegistryIndex>,
    /// Immutable install snapshots keyed by package version.
    pub source_snapshots: BTreeMap<String, PublicRegistrySourceSnapshot>,
}

/// Resolve a CellScript dependency through the production artifact API.
pub fn lookup_for_resolution(namespace: &str, name: &str, cache_dir: &Path) -> Result<RegistryResolution> {
    let _ = cache_dir;
    let registry_url = resolver_registry_url();
    let (entry, authoritative_index, source_snapshots) = lookup_public_registry(&registry_url, namespace, name)?;
    Ok(RegistryResolution { registry_url, entry, authoritative_index: Some(authoritative_index), source_snapshots })
}

#[cfg(feature = "cli")]
fn lookup_public_registry(
    registry_url: &str,
    namespace: &str,
    name: &str,
) -> Result<(DiscoveryEntry, RegistryIndex, BTreeMap<String, PublicRegistrySourceSnapshot>)> {
    validate_registry_url_component(namespace, "registry namespace")?;
    validate_registry_url_component(name, "registry package name")?;
    let url = format!("{}/v1/artifacts/{}/{}", registry_url.trim_end_matches('/'), namespace, name);
    let response = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| CompileError::without_span(format!("failed to initialize public registry client: {error}")))?
        .get(&url)
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, format!("cellc/{}", env!("CARGO_PKG_VERSION")))
        .send()
        .map_err(|error| CompileError::without_span(format!("public registry request '{}' failed: {error}", url)))?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(CompileError::without_span(format!("package '{namespace}/{name}' is not present in the public registry")));
    }
    if !response.status().is_success() {
        return Err(CompileError::without_span(format!("public registry request '{}' returned HTTP {}", url, response.status())));
    }
    const MAX_REGISTRY_METADATA_BYTES: usize = 2 * 1024 * 1024;
    if response.content_length().is_some_and(|length| length == 0 || length as usize > MAX_REGISTRY_METADATA_BYTES) {
        return Err(CompileError::without_span("public registry response is empty or exceeds 2 MiB"));
    }
    let mut body = Vec::new();
    response
        .take(MAX_REGISTRY_METADATA_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|error| CompileError::without_span(format!("public registry response '{}' could not be read: {error}", url)))?;
    if body.is_empty() || body.len() > MAX_REGISTRY_METADATA_BYTES {
        return Err(CompileError::without_span("public registry response is empty or exceeds 2 MiB"));
    }
    let payload: PublicRegistryPackage = serde_json::from_slice(&body)
        .map_err(|error| CompileError::without_span(format!("public registry response '{}' is invalid: {error}", url)))?;
    payload.into_resolution(namespace, name)
}

#[cfg(not(feature = "cli"))]
fn lookup_public_registry(
    _registry_url: &str,
    namespace: &str,
    name: &str,
) -> Result<(DiscoveryEntry, RegistryIndex, BTreeMap<String, PublicRegistrySourceSnapshot>)> {
    Err(CompileError::without_span(format!("public registry resolution for '{namespace}/{name}' requires the 'cli' feature")))
}

#[cfg(feature = "cli")]
#[derive(Debug, Deserialize)]
struct PublicRegistryPackage {
    schema: String,
    namespace: String,
    name: String,
    repository: Option<String>,
    artifact: RegistryArtifactDescriptor,
    releases: Vec<PublicRegistryVersion>,
}

#[cfg(feature = "cli")]
#[derive(Debug, Deserialize)]
struct PublicRegistryVersion {
    release: String,
    verification_status: String,
    availability_status: String,
    registry_entry: RegistryIndex,
    immutable_bundle: PublicRegistrySourceSnapshot,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PublicRegistrySourceSnapshot {
    pub schema: String,
    pub url: String,
    pub snapshot_hash: String,
    pub source_hash: String,
    pub size_bytes: u64,
    pub content_type: String,
}

#[cfg(feature = "cli")]
impl PublicRegistryPackage {
    fn into_resolution(
        self,
        expected_namespace: &str,
        expected_name: &str,
    ) -> Result<(DiscoveryEntry, RegistryIndex, BTreeMap<String, PublicRegistrySourceSnapshot>)> {
        if self.schema != "cellscript-registry-artifact" {
            return Err(CompileError::without_span(format!("public registry returned unsupported schema '{}'", self.schema)));
        }
        if self.namespace != expected_namespace || self.name != expected_name {
            return Err(CompileError::without_span(format!(
                "public registry identity mismatch for '{expected_namespace}/{expected_name}': found '{}/{}'",
                self.namespace, self.name
            )));
        }
        if self.artifact.profile != "cellscript_source" || self.artifact.consumption_mode != "dependency" {
            return Err(CompileError::without_span(format!(
                "artifact '{expected_namespace}/{expected_name}' is not a resolver-safe CellScript dependency"
            )));
        }
        let source = self.repository.filter(|value| !value.trim().is_empty()).unwrap_or_default();
        let mut versions = Vec::with_capacity(self.releases.len());
        let mut source_snapshots = BTreeMap::new();
        for public_version in self.releases {
            if public_version.registry_entry.schema_version != RegistryIndex::CURRENT_SCHEMA_VERSION
                || public_version.registry_entry.namespace != expected_namespace
                || public_version.registry_entry.name != expected_name
            {
                return Err(CompileError::without_span(format!(
                    "public registry version '{}' contains mismatched registry identity",
                    public_version.release
                )));
            }
            let mut matching = public_version
                .registry_entry
                .versions
                .into_iter()
                .find(|version| version.version == public_version.release)
                .ok_or_else(|| {
                    CompileError::without_span(format!(
                        "public registry version '{}' has no matching signed version entry",
                        public_version.release
                    ))
                })?;
            matching.status =
                public_registry_release_status(&public_version.verification_status, &public_version.availability_status)?;
            matching.yanked = public_version.availability_status == "yanked";
            // Suppressed public releases are not resolution candidates, even
            // for exact pins. Their presence must not hide active siblings.
            if matches!(matching.status, RegistryEntryStatus::Yanked | RegistryEntryStatus::Deprecated) {
                continue;
            }
            if public_version.immutable_bundle.schema != "cellscript-registry-immutable-bundle"
                || public_version.immutable_bundle.source_hash != matching.source_hash
            {
                return Err(CompileError::without_span(format!(
                    "public registry version '{}' contains invalid source snapshot identity",
                    public_version.release
                )));
            }
            if source_snapshots.insert(public_version.release.clone(), public_version.immutable_bundle).is_some() {
                return Err(CompileError::without_span(format!(
                    "public registry returned duplicate version '{}'",
                    public_version.release
                )));
            }
            versions.push(matching);
        }
        if versions.is_empty() {
            return Err(CompileError::without_span(format!(
                "public registry package '{expected_namespace}/{expected_name}' has no visible versions"
            )));
        }
        Ok((
            DiscoveryEntry { name: expected_name.to_string(), namespace: expected_namespace.to_string(), source },
            RegistryIndex {
                schema_version: RegistryIndex::CURRENT_SCHEMA_VERSION,
                name: expected_name.to_string(),
                namespace: expected_namespace.to_string(),
                versions,
            },
            source_snapshots,
        ))
    }
}

#[cfg(feature = "cli")]
fn public_registry_release_status(verification: &str, availability: &str) -> Result<RegistryEntryStatus> {
    match availability {
        "deprecated" => return Ok(RegistryEntryStatus::Deprecated),
        "yanked" => return Ok(RegistryEntryStatus::Yanked),
        "quarantined" => return Ok(RegistryEntryStatus::Quarantined),
        "active" => {}
        value => {
            return Err(CompileError::without_span(format!("public registry returned unknown availability state '{value}'")));
        }
    }
    match verification {
        "verified" => Ok(RegistryEntryStatus::VerifiedBuild),
        "pending" => Ok(RegistryEntryStatus::SourcePublished),
        "evidence_required" => Ok(RegistryEntryStatus::IndexedPending),
        "rejected" => Ok(RegistryEntryStatus::Quarantined),
        value => Err(CompileError::without_span(format!("public registry returned unknown verification state '{value}'"))),
    }
}

#[cfg(feature = "cli")]
const MAX_PUBLIC_SOURCE_SNAPSHOT_BYTES: u64 = 5 * 1024 * 1024;

#[cfg(feature = "cli")]
#[derive(Debug, Deserialize)]
struct GeneratedSourceSnapshot {
    schema: String,
    package: GeneratedSourceSnapshotPackage,
    files: Vec<GeneratedSourceSnapshotFile>,
}

#[cfg(feature = "cli")]
#[derive(Debug, Deserialize)]
struct GeneratedSourceSnapshotPackage {
    namespace: Option<String>,
    name: String,
    version: String,
}

#[cfg(feature = "cli")]
#[derive(Debug, Deserialize)]
struct GeneratedSourceSnapshotFile {
    path: String,
    blake2b256: String,
    content_base64: String,
}

/// Publisher-controlled identifiers join cache directory paths. A component
/// must be a single normal path segment before it ever reaches the
/// filesystem, or a crafted Cell.lock entry could push materialization
/// outside the `.cell/git-cache` root.
pub fn validate_cache_path_component(value: &str, label: &str) -> Result<()> {
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.contains('/')
        || value.contains('\\')
        || value.contains('\0')
        || value.contains(':')
    {
        return Err(CompileError::without_span(format!("{label} '{value}' is not a single safe path component")));
    }
    Ok(())
}

/// A namespace or package name that becomes one path segment of a Registry
/// URL. Only ASCII letters, digits, `-`, `_` and `.` are accepted, so no
/// separator, query, fragment or percent escape can move the request to
/// another path on the Registry.
pub fn validate_registry_url_component(value: &str, label: &str) -> Result<()> {
    validate_cache_path_component(value, label)?;
    if value.bytes().any(|byte| !(byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))) {
        return Err(CompileError::without_span(format!("{label} '{value}' may only contain ASCII letters, digits, '-', '_' and '.'")));
    }
    Ok(())
}

/// Download, authenticate, and atomically materialize a public Registry source
/// snapshot. The current source-package profile accepts only the generated JSON
/// snapshot shape; opaque archives remain publish evidence but are not executed
/// or unpacked by the dependency resolver.
#[cfg(feature = "cli")]
pub fn materialize_public_source_snapshot(
    snapshot: &PublicRegistrySourceSnapshot,
    cache_root: &Path,
    namespace: &str,
    name: &str,
    version: &str,
    expected_source_hash: &str,
) -> Result<PathBuf> {
    materialize_public_source_snapshot_from(
        &resolver_registry_url(),
        snapshot,
        cache_root,
        namespace,
        name,
        version,
        expected_source_hash,
    )
}

/// `registry_origin` is the Registry that supplied the snapshot descriptor; it
/// decides whether the download URL may use the loopback development path.
#[cfg(feature = "cli")]
pub(crate) fn materialize_public_source_snapshot_from(
    registry_origin: &str,
    snapshot: &PublicRegistrySourceSnapshot,
    cache_root: &Path,
    namespace: &str,
    name: &str,
    version: &str,
    expected_source_hash: &str,
) -> Result<PathBuf> {
    validate_cache_path_component(namespace, "registry namespace")?;
    validate_cache_path_component(name, "registry package name")?;
    validate_cache_path_component(version, "registry package version")?;
    validate_public_source_snapshot_descriptor(snapshot, expected_source_hash)?;
    let bytes = download_public_source_snapshot(registry_origin, snapshot)?;
    std::fs::create_dir_all(cache_root).map_err(|error| {
        CompileError::without_span(format!("failed to create source snapshot cache '{}': {error}", cache_root.display()))
    })?;
    let cache_suffix = snapshot.snapshot_hash.trim_start_matches("sha256:");
    let target = cache_root.join(format!("{name}-snapshot-{cache_suffix}"));
    let temporary = unique_snapshot_temp_dir(cache_root, name)?;
    let materialized = (|| {
        materialize_generated_source_snapshot_bytes(&bytes, &temporary, namespace, name, version, expected_source_hash)?;
        remove_cache_entry(&target)?;
        std::fs::rename(&temporary, &target).map_err(|error| {
            CompileError::without_span(format!(
                "failed to commit source snapshot cache '{}' to '{}': {error}",
                temporary.display(),
                target.display()
            ))
        })?;
        Ok(target.clone())
    })();
    if materialized.is_err() {
        let _ = std::fs::remove_dir_all(&temporary);
    }
    materialized
}

/// Materialize an already-pinned public Registry snapshot without consulting
/// mutable discovery or version-selection state. The URL is transport only;
/// the lockfile's exact SHA-256 snapshot identity and whole-tree source hash
/// remain authoritative.
#[cfg(feature = "cli")]
pub fn materialize_locked_public_source_snapshot(
    url: &str,
    snapshot_hash: &str,
    cache_root: &Path,
    namespace: &str,
    name: &str,
    version: &str,
    expected_source_hash: &str,
) -> Result<PathBuf> {
    materialize_locked_public_source_snapshot_from(
        &resolver_registry_url(),
        url,
        snapshot_hash,
        cache_root,
        namespace,
        name,
        version,
        expected_source_hash,
    )
}

/// The lockfile URL is transport only, but it is still data that a Registry
/// put into the lockfile. It takes the same admission as a Registry-supplied
/// download: `registry_origin` is the selected Registry.
#[cfg(feature = "cli")]
pub(crate) fn materialize_locked_public_source_snapshot_from(
    registry_origin: &str,
    url: &str,
    snapshot_hash: &str,
    cache_root: &Path,
    namespace: &str,
    name: &str,
    version: &str,
    expected_source_hash: &str,
) -> Result<PathBuf> {
    use crate::cli::download_admission::{self, LOCKED_SNAPSHOT};
    validate_cache_path_component(namespace, "registry namespace")?;
    validate_cache_path_component(name, "registry package name")?;
    validate_cache_path_component(version, "registry package version")?;
    let digest = snapshot_hash
        .strip_prefix("sha256:")
        .ok_or_else(|| CompileError::without_span("locked Registry snapshot hash must use sha256:<hex>"))?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CompileError::without_span("locked Registry snapshot hash must contain 32 bytes of hex"));
    }
    let (download, addresses) =
        download_admission::resolve_download_url(url, registry_origin, LOCKED_SNAPSHOT).map_err(CompileError::without_span)?;
    std::fs::create_dir_all(cache_root)?;
    let target = cache_root.join(format!("{name}-snapshot-{digest}"));
    if target.exists() {
        return Ok(target);
    }
    let client = download_admission::download_client(&download, &addresses, LOCKED_SNAPSHOT).map_err(CompileError::without_span)?;
    let response = client
        .get(download)
        .header(reqwest::header::ACCEPT, "application/vnd.cellscript.source-snapshot+json")
        .header(reqwest::header::USER_AGENT, format!("cellc/{}", env!("CARGO_PKG_VERSION")))
        .send()
        .map_err(|error| CompileError::without_span(format!("locked snapshot request '{url}' failed: {error}")))?;
    if !response.status().is_success() {
        return Err(CompileError::without_span(format!("locked snapshot request '{url}' returned HTTP {}", response.status())));
    }
    if response.content_length().is_some_and(|length| length == 0 || length > MAX_PUBLIC_SOURCE_SNAPSHOT_BYTES) {
        return Err(CompileError::without_span("locked Registry snapshot Content-Length exceeds the bounded source contract"));
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_PUBLIC_SOURCE_SNAPSHOT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| CompileError::without_span(format!("failed to read locked snapshot '{url}': {error}")))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_PUBLIC_SOURCE_SNAPSHOT_BYTES {
        return Err(CompileError::without_span("locked Registry snapshot exceeds the bounded source contract"));
    }
    if !format!("sha256:{}", hex::encode(Sha256::digest(&bytes))).eq_ignore_ascii_case(snapshot_hash) {
        return Err(snapshot_hash_mismatch(
            "locked Registry snapshot",
            snapshot_hash,
            "run `cellc update` only after the package maintainer confirms a new release",
        ));
    }
    let temporary = unique_snapshot_temp_dir(cache_root, name)?;
    let result = (|| {
        materialize_generated_source_snapshot_bytes(&bytes, &temporary, namespace, name, version, expected_source_hash)?;
        std::fs::rename(&temporary, &target).map_err(|error| {
            CompileError::without_span(format!(
                "failed to commit locked Registry snapshot '{}' to '{}': {error}",
                temporary.display(),
                target.display()
            ))
        })?;
        Ok(target.clone())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&temporary);
    }
    result
}

#[cfg(not(feature = "cli"))]
pub fn materialize_locked_public_source_snapshot(
    _url: &str,
    _snapshot_hash: &str,
    _cache_root: &Path,
    namespace: &str,
    name: &str,
    version: &str,
    _expected_source_hash: &str,
) -> Result<PathBuf> {
    Err(CompileError::without_span(format!(
        "locked Registry dependency resolution for '{namespace}/{name}@{version}' requires the 'cli' feature"
    )))
}

/// Authenticate and materialize the generated JSON source-snapshot profile
/// into a caller-owned, non-existent directory. This is shared by dependency
/// resolution and the isolated Registry build-verification worker so both
/// paths enforce identical identity, path, per-file hash, size, and whole-tree
/// source-hash checks.
#[cfg(feature = "cli")]
pub fn materialize_generated_source_snapshot_bytes(
    bytes: &[u8],
    destination: &Path,
    namespace: &str,
    name: &str,
    version: &str,
    expected_source_hash: &str,
) -> Result<()> {
    if destination.exists() {
        return Err(CompileError::without_span(format!("source snapshot destination '{}' already exists", destination.display())));
    }
    unpack_generated_source_snapshot(bytes, destination, namespace, name, version)?;
    let computed_source_hash = compute_source_hash(destination)?;
    if computed_source_hash != expected_source_hash {
        return Err(CompileError::without_span(format!(
            "public registry source snapshot for '{namespace}/{name}@{version}' has source_hash '{computed_source_hash}', expected '{expected_source_hash}'"
        )));
    }
    Ok(())
}

#[cfg(not(feature = "cli"))]
pub fn materialize_public_source_snapshot(
    _snapshot: &PublicRegistrySourceSnapshot,
    _cache_root: &Path,
    namespace: &str,
    name: &str,
    version: &str,
    _expected_source_hash: &str,
) -> Result<PathBuf> {
    Err(CompileError::without_span(format!(
        "public registry source snapshot resolution for '{namespace}/{name}@{version}' requires the 'cli' feature"
    )))
}

#[cfg(feature = "cli")]
fn validate_public_source_snapshot_descriptor(snapshot: &PublicRegistrySourceSnapshot, expected_source_hash: &str) -> Result<()> {
    if snapshot.schema != "cellscript-registry-immutable-bundle" {
        return Err(CompileError::without_span(format!("unsupported public registry source snapshot schema '{}'", snapshot.schema)));
    }
    let digest = snapshot
        .snapshot_hash
        .strip_prefix("sha256:")
        .ok_or_else(|| CompileError::without_span("public registry source snapshot hash must use the sha256:<hex> form"))?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(CompileError::without_span("public registry source snapshot hash must contain 32 bytes of hex"));
    }
    if snapshot.source_hash != expected_source_hash {
        return Err(CompileError::without_span("public registry source snapshot does not match the selected package source_hash"));
    }
    if snapshot.size_bytes == 0 || snapshot.size_bytes > MAX_PUBLIC_SOURCE_SNAPSHOT_BYTES {
        return Err(CompileError::without_span(format!(
            "public registry source snapshot size must be between 1 and {MAX_PUBLIC_SOURCE_SNAPSHOT_BYTES} bytes"
        )));
    }
    if snapshot.content_type != "application/vnd.cellscript.source-snapshot+json" {
        return Err(CompileError::without_span(format!(
            "public registry dependency resolution does not support source snapshot content type '{}'",
            snapshot.content_type
        )));
    }
    let url = reqwest::Url::parse(&snapshot.url)
        .map_err(|error| CompileError::without_span(format!("public registry source snapshot URL is invalid: {error}")))?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() || url.fragment().is_some()
    {
        return Err(CompileError::without_span(
            "public registry source snapshot URL must be an HTTP(S) URL without credentials or a fragment",
        ));
    }
    Ok(())
}

/// The refusal for a snapshot whose bytes do not hash to the pinned digest.
/// The received digest is not reported: the request may have reached a host
/// the caller never chose, and the digest would describe that response.
#[cfg(feature = "cli")]
fn snapshot_hash_mismatch(kind: &str, expected: &str, next: &str) -> CompileError {
    CompileError::without_span(format!("{kind} hash mismatch: expected '{expected}'; the content was discarded. {next}"))
}

#[cfg(feature = "cli")]
fn download_public_source_snapshot(registry_origin: &str, snapshot: &PublicRegistrySourceSnapshot) -> Result<Vec<u8>> {
    use crate::cli::download_admission::{self, PUBLIC_SNAPSHOT};
    let (target, addresses) = download_admission::resolve_download_url(&snapshot.url, registry_origin, PUBLIC_SNAPSHOT)
        .map_err(CompileError::without_span)?;
    let client = download_admission::download_client(&target, &addresses, PUBLIC_SNAPSHOT).map_err(CompileError::without_span)?;
    let response = client
        .get(target)
        .header(reqwest::header::ACCEPT, snapshot.content_type.as_str())
        .header(reqwest::header::USER_AGENT, format!("cellc/{}", env!("CARGO_PKG_VERSION")))
        .send()
        .map_err(|error| CompileError::without_span(format!("source snapshot request '{}' failed: {error}", snapshot.url)))?;
    if !response.status().is_success() {
        return Err(CompileError::without_span(format!(
            "source snapshot request '{}' returned HTTP {}",
            snapshot.url,
            response.status()
        )));
    }
    if response.content_length().is_some_and(|length| length != snapshot.size_bytes) {
        return Err(CompileError::without_span("public registry source snapshot Content-Length does not match its descriptor"));
    }
    let mut bytes = Vec::with_capacity(snapshot.size_bytes as usize);
    response
        .take(snapshot.size_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| CompileError::without_span(format!("failed to read source snapshot '{}': {error}", snapshot.url)))?;
    if bytes.len() as u64 != snapshot.size_bytes {
        return Err(CompileError::without_span("downloaded public registry source snapshot size does not match its descriptor"));
    }
    if format!("sha256:{}", hex::encode(Sha256::digest(&bytes))) != snapshot.snapshot_hash.to_ascii_lowercase() {
        return Err(snapshot_hash_mismatch(
            "public Registry source snapshot",
            &snapshot.snapshot_hash,
            "run `cellc update` to select a consistent Registry release",
        ));
    }
    Ok(bytes)
}

#[cfg(feature = "cli")]
fn unpack_generated_source_snapshot(bytes: &[u8], destination: &Path, namespace: &str, name: &str, version: &str) -> Result<()> {
    let snapshot: GeneratedSourceSnapshot = serde_json::from_slice(bytes)
        .map_err(|error| CompileError::without_span(format!("failed to parse public registry source snapshot: {error}")))?;
    if snapshot.schema != "cellscript-source-snapshot-v1" {
        return Err(CompileError::without_span(format!("unsupported generated source snapshot schema '{}'", snapshot.schema)));
    }
    if snapshot.package.namespace.as_deref() != Some(namespace) || snapshot.package.name != name || snapshot.package.version != version
    {
        return Err(CompileError::without_span(format!(
            "public registry source snapshot identity does not match '{namespace}/{name}@{version}'"
        )));
    }
    if snapshot.files.is_empty() || snapshot.files.len() > 4096 {
        return Err(CompileError::without_span("public registry source snapshot must contain between 1 and 4096 files"));
    }
    std::fs::create_dir(destination).map_err(|error| {
        CompileError::without_span(format!("failed to create source snapshot staging directory '{}': {error}", destination.display()))
    })?;
    let mut paths = std::collections::BTreeSet::new();
    let mut decoded_bytes = 0_u64;
    for file in snapshot.files {
        let relative = validated_snapshot_path(&file.path)?;
        if !paths.insert(relative.clone()) {
            return Err(CompileError::without_span(format!("source snapshot contains duplicate path '{}'", file.path)));
        }
        let content = base64::engine::general_purpose::STANDARD.decode(&file.content_base64).map_err(|error| {
            CompileError::without_span(format!("source snapshot file '{}' has invalid base64: {error}", file.path))
        })?;
        decoded_bytes = decoded_bytes.saturating_add(content.len() as u64);
        if decoded_bytes > MAX_PUBLIC_SOURCE_SNAPSHOT_BYTES {
            return Err(CompileError::without_span("decoded source snapshot exceeds the package size limit"));
        }
        let actual_file_hash = crate::hex_encode(&crate::ckb_blake2b256(&content));
        if actual_file_hash != file.blake2b256.to_ascii_lowercase() {
            return Err(CompileError::without_span(format!("source snapshot file '{}' failed its blake2b256 check", file.path)));
        }
        let output = destination.join(&relative);
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        let mut handle = options.open(&output).map_err(|error| {
            CompileError::without_span(format!("failed to create source snapshot file '{}': {error}", output.display()))
        })?;
        std::io::Write::write_all(&mut handle, &content)?;
    }
    if !destination.join("Cell.toml").is_file() {
        return Err(CompileError::without_span("public registry source snapshot does not contain Cell.toml"));
    }
    Ok(())
}

#[cfg(feature = "cli")]
fn validated_snapshot_path(value: &str) -> Result<PathBuf> {
    if value.is_empty() || value.len() > 1024 || value.starts_with('/') || value.ends_with('/') {
        return Err(CompileError::without_span(format!("source snapshot path '{value}' is unsafe")));
    }
    let segments: Vec<_> = value.split('/').collect();
    if segments.len() > 32 || segments.iter().any(|segment| validate_cache_path_component(segment, "snapshot path").is_err()) {
        return Err(CompileError::without_span(format!("source snapshot path '{value}' is unsafe")));
    }
    let allowed = value == "Cell.toml" || value == "Cell.lock" || value.ends_with(".cell");
    if !allowed || segments.first().is_some_and(|segment| segment.starts_with('.')) {
        return Err(CompileError::without_span(format!("source snapshot path '{value}' is outside the source-package profile")));
    }
    Ok(segments.iter().collect())
}

#[cfg(feature = "cli")]
fn unique_snapshot_temp_dir(cache_root: &Path, name: &str) -> Result<PathBuf> {
    for attempt in 0..100_u32 {
        let candidate = cache_root.join(format!(".{name}-snapshot-{}-{attempt}.tmp", std::process::id()));
        if std::fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }
    Err(CompileError::without_span(format!("failed to allocate a source snapshot staging path in '{}'", cache_root.display())))
}

#[cfg(feature = "cli")]
fn remove_cache_entry(path: &Path) -> Result<()> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() {
        std::fs::remove_dir_all(path)?;
    } else {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Schema version file in the discovery index root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoverySchema {
    pub schema_version: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityAuthorisationPayload {
    pub protocol: String,
    pub action: String,
    pub registry_origin: String,
    pub principal_type: String,
    pub principal_id: String,
    pub capability_pubkey: String,
    pub requested_scopes: Vec<String>,
    pub capability_expires_at: String,
    pub nonce: String,
    pub issued_at: String,
    pub expires_at: String,
    pub cli_version: String,
}

impl CapabilityAuthorisationPayload {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        registry_origin: String,
        principal_type: String,
        principal_id: String,
        capability_pubkey: String,
        requested_scopes: Vec<String>,
        capability_expires_at: String,
        nonce: String,
        issued_at: String,
        expires_at: String,
        cli_version: String,
    ) -> Self {
        Self {
            protocol: REGISTRY_AUTH_PROTOCOL.to_string(),
            action: AUTHORIZE_CAPABILITY_ACTION.to_string(),
            registry_origin,
            principal_type,
            principal_id,
            capability_pubkey,
            requested_scopes,
            capability_expires_at,
            nonce,
            issued_at,
            expires_at,
            cli_version,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilityRevocationPayload {
    pub protocol: String,
    pub action: String,
    pub registry_origin: String,
    pub principal_type: String,
    pub principal_id: String,
    pub capability_key_id: String,
    pub nonce: String,
    pub issued_at: String,
    pub expires_at: String,
    pub cli_version: String,
}

impl CapabilityRevocationPayload {
    pub fn new(
        registry_origin: String,
        principal_type: String,
        principal_id: String,
        capability_key_id: String,
        nonce: String,
        issued_at: String,
        expires_at: String,
        cli_version: String,
    ) -> Self {
        Self {
            protocol: REGISTRY_AUTH_PROTOCOL.to_string(),
            action: REVOKE_CAPABILITY_ACTION.to_string(),
            registry_origin,
            principal_type,
            principal_id,
            capability_key_id,
            nonce,
            issued_at,
            expires_at,
            cli_version,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryPublishPayload {
    pub protocol: String,
    pub action: String,
    pub registry_origin: String,
    pub namespace: String,
    pub name: String,
    pub version: String,
    pub source_hash: String,
    pub manifest_hash: String,
    pub capability_key_id: String,
    pub nonce: String,
    pub issued_at: String,
    pub expires_at: String,
    pub cli_version: String,
    pub artifact: RegistryArtifactDescriptor,
    pub registry_entry: serde_json::Value,
    /// SHA-256 of the exact Cell.lock the publish was built against, so the
    /// signature binds the dependency selection and not just the source tree.
    /// Optional for pre-lockfile publications and older protocol peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lockfile_hash: Option<String>,
    /// SHA-256 of the exact uploaded snapshot or artifact bundle bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_hash: Option<String>,
}

/// Hash the package's Cell.lock, if present, as `sha256:<hex>`.
#[cfg(feature = "cli")]
pub fn compute_lockfile_hash(package_root: &Path) -> Option<String> {
    let bytes = read_regular_package_bytes(&package_root.join("Cell.lock"), MAX_LOCKFILE_INPUT_BYTES).ok()?;
    Some(snapshot_sha256(&bytes))
}

#[cfg(feature = "cli")]
pub(crate) fn snapshot_sha256(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RegistryArtifactDescriptor {
    pub kind: String,
    pub profile: String,
    pub consumption_mode: String,
    pub language: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryCapabilitySignature {
    pub algorithm: String,
    pub signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrySourceSnapshot {
    pub content_base64: String,
    pub content_type: String,
    pub size_bytes: u64,
    pub source_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryPublishRequest {
    pub payload: RegistryPublishPayload,
    pub capability_signature: RegistryCapabilitySignature,
    pub source_snapshot: RegistrySourceSnapshot,
}

/// Manages the local clone/cache of the discovery index Git repository.
pub struct DiscoveryIndex {
    registry_url: String,
    cache_dir: PathBuf,
}

impl DiscoveryIndex {
    pub fn new(registry_url: &str, cache_dir: &Path) -> Self {
        Self { registry_url: registry_url.to_string(), cache_dir: cache_dir.to_path_buf() }
    }

    /// Clone or update the discovery index, returning the path to the local clone.
    pub fn clone_or_update(&self) -> Result<PathBuf> {
        let clone_dir = self.clone_dir();
        std::fs::create_dir_all(&self.cache_dir).map_err(|e| {
            CompileError::without_span(format!("failed to create registry cache directory '{}': {}", self.cache_dir.display(), e))
        })?;

        git_clone_or_update(&self.registry_url, &clone_dir).map_err(CompileError::without_span)?;

        Ok(clone_dir)
    }

    /// Look up a package in the discovery index by namespace and name.
    ///
    /// Resolution order:
    /// 1. Check the discovery index for an explicit entry.
    /// 2. If not found, fall back to the Go-style convention:
    ///    `github.com/<namespace>/<name>`. This makes the discovery index
    ///    an optional override mechanism, not a mandatory gate.
    pub fn lookup(&self, namespace: &str, name: &str) -> Result<DiscoveryEntry> {
        validate_cache_path_component(namespace, "registry namespace")?;
        validate_cache_path_component(name, "registry package")?;
        let fallback_source = format!("https://github.com/{}/{}", namespace, name);
        let fallback = || DiscoveryEntry { name: name.to_string(), namespace: namespace.to_string(), source: fallback_source.clone() };

        let clone_dir = match self.clone_or_update() {
            Ok(clone_dir) => clone_dir,
            Err(_) if self.registry_url == DEFAULT_REGISTRY_URL => return Ok(fallback()),
            Err(error) => return Err(error),
        };
        let namespace_path = clone_dir.join(namespace);
        if namespace_path.symlink_metadata().is_ok_and(|metadata| !metadata.is_dir()) {
            return Err(CompileError::without_span("registry discovery namespace must be a real directory"));
        }
        let entry_path = namespace_path.join(format!("{}.json", name));

        if entry_path.exists() {
            let content = read_regular_package_input(&entry_path, crate::MAX_SOURCE_BYTES)?;

            let entry: DiscoveryEntry = serde_json::from_str(&content).map_err(|e| {
                CompileError::without_span(format!("failed to parse registry entry '{}': {}", entry_path.display(), e))
            })?;

            return Ok(entry);
        }

        // Fall back to Go-style convention: github.com/<namespace>/<name>
        Ok(fallback())
    }

    /// Add a new package entry to the discovery index.
    /// Creates the `{namespace}/{name}.json` file in the local clone.
    pub fn add_entry(&self, namespace: &str, name: &str, source_url: &str) -> Result<PathBuf> {
        let clone_dir = self.clone_or_update()?;
        let namespace_dir = clone_dir.join(namespace);
        std::fs::create_dir_all(&namespace_dir)?;

        let entry = DiscoveryEntry { name: name.to_string(), namespace: namespace.to_string(), source: source_url.to_string() };

        let entry_path = namespace_dir.join(format!("{}.json", name));
        let content = serde_json::to_string_pretty(&entry)
            .map_err(|e| CompileError::without_span(format!("failed to serialize discovery entry: {}", e)))?;

        std::fs::write(&entry_path, content)?;
        Ok(entry_path)
    }

    fn clone_dir(&self) -> PathBuf {
        let host_key = simple_hash(&self.registry_url);
        self.cache_dir.join(format!("discovery-{:016x}", host_key))
    }
}

// ---------------------------------------------------------------------------
// Per-Package Version Index (registry.json)
// ---------------------------------------------------------------------------

/// The per-package version index stored in the source repository root.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryIndex {
    pub schema_version: u32,
    pub name: String,
    pub namespace: String,
    pub versions: Vec<RegistryVersion>,
}

/// Public registry visibility and resolver eligibility state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistryEntryStatus {
    SourcePublished,
    IndexedPending,
    VerifiedBuild,
    Deployed,
    OnChainCommitted,
    Deprecated,
    Yanked,
    Quarantined,
}

impl RegistryEntryStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SourcePublished => "source_published",
            Self::IndexedPending => "indexed_pending",
            Self::VerifiedBuild => "verified_build",
            Self::Deployed => "deployed",
            Self::OnChainCommitted => "on_chain_committed",
            Self::Deprecated => "deprecated",
            Self::Yanked => "yanked",
            Self::Quarantined => "quarantined",
        }
    }

    pub fn is_baseline_verified(&self) -> bool {
        matches!(self, Self::VerifiedBuild | Self::Deployed | Self::OnChainCommitted)
    }

    pub fn is_unverified_direct_install(&self) -> bool {
        matches!(self, Self::SourcePublished | Self::IndexedPending)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RegistryResolutionPolicy {
    pub allow_unverified: bool,
    pub allow_quarantined: bool,
}

/// A single version entry in the per-package version index.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryVersion {
    pub version: String,
    pub tag: String,
    pub source_hash: String,
    pub cellscript_version: String,
    /// Source compatibility requirement copied from the package manifest.
    /// `cellscript_version` above remains the exact compiler that produced the
    /// published artifact metadata.
    #[serde(default = "default_registry_compiler_requirement")]
    pub compiler_requirement: String,
    /// Long-lived source-language semantics epoch.
    pub edition: crate::CellScriptEdition,
    /// Hash of the resolved source/target/assurance/ABI/schema profile.
    pub compatibility_profile_hash: String,
    pub dependencies: BTreeMap<String, RegistryDependencyRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abi_index: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<String>,
    pub status: RegistryEntryStatus,
    pub yanked: bool,
    /// When the version was yanked (ISO 8601 UTC). Present only when `yanked` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yanked_at: Option<String>,
    /// Human-readable reason the version was yanked (e.g. a security advisory id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yanked_reason: Option<String>,
    /// Suggested replacement version, if any, after a yank.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<RegistryAuditInfo>,
}

impl RegistryVersion {
    pub fn effective_status(&self) -> RegistryEntryStatus {
        if self.yanked {
            RegistryEntryStatus::Yanked
        } else {
            self.status.clone()
        }
    }

    pub fn supports_compiler(&self, compiler_version: &str) -> bool {
        crate::package::compiler_requirement_matches(&self.compiler_requirement, compiler_version).unwrap_or(false)
    }

    pub fn resolver_block_reason(&self, policy: RegistryResolutionPolicy, allow_suppressed_exact_pin: bool) -> Option<&'static str> {
        if self.yanked {
            return (!allow_suppressed_exact_pin).then_some("yanked");
        }

        match self.status {
            RegistryEntryStatus::VerifiedBuild | RegistryEntryStatus::Deployed | RegistryEntryStatus::OnChainCommitted => None,
            RegistryEntryStatus::SourcePublished | RegistryEntryStatus::IndexedPending if policy.allow_unverified => None,
            RegistryEntryStatus::SourcePublished | RegistryEntryStatus::IndexedPending => Some("unverified"),
            RegistryEntryStatus::Quarantined if policy.allow_quarantined => None,
            RegistryEntryStatus::Quarantined => Some("quarantined"),
            RegistryEntryStatus::Deprecated if allow_suppressed_exact_pin => None,
            RegistryEntryStatus::Deprecated => Some("deprecated"),
            RegistryEntryStatus::Yanked if allow_suppressed_exact_pin => None,
            RegistryEntryStatus::Yanked => Some("yanked"),
        }
    }
}

/// A dependency reference within a registry version entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryDependencyRef {
    pub namespace: String,
    pub version: String,
}

/// Audit information for a registry version entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistryAuditInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_gate: Option<String>,
}

impl RegistryIndex {
    pub const CURRENT_SCHEMA_VERSION: u32 = 1;

    pub(crate) fn ensure_current_schema(&self) -> Result<()> {
        if self.schema_version != Self::CURRENT_SCHEMA_VERSION {
            return Err(CompileError::without_span(format!(
                "unsupported registry.json schema_version {}; current registry contract requires schema_version {}",
                self.schema_version,
                Self::CURRENT_SCHEMA_VERSION,
            )));
        }
        for version in &self.versions {
            crate::package::parse_compiler_requirement(&version.compiler_requirement).map_err(|error| {
                CompileError::without_span(format!(
                    "registry package '{}/{}@{}' has invalid compiler_requirement '{}': {}",
                    self.namespace, self.name, version.version, version.compiler_requirement, error.message
                ))
                .with_code(crate::error::DiagnosticCode::E2600)
            })?;
            semver::Version::parse(&version.cellscript_version).map_err(|error| {
                CompileError::without_span(format!(
                    "registry package '{}/{}@{}' has invalid build compiler version '{}': {error}",
                    self.namespace, self.name, version.version, version.cellscript_version
                ))
                .with_code(crate::error::DiagnosticCode::E2600)
            })?;
        }
        Ok(())
    }

    /// Read registry.json from a repository directory.
    pub fn read_from_repo(repo_dir: &Path) -> Result<Self> {
        let path = repo_dir.join("registry.json");
        if !path.exists() {
            return Err(CompileError::without_span(format!("registry.json not found in '{}'", repo_dir.display())));
        }
        let content = read_regular_package_input(&path, 5 * crate::MAX_SOURCE_BYTES)?;
        let index: Self =
            serde_json::from_str(&content).map_err(|e| CompileError::without_span(format!("failed to parse registry.json: {}", e)))?;
        index.ensure_current_schema()?;
        Ok(index)
    }

    /// Write registry.json to a repository directory.
    pub fn write_to_repo(&self, repo_dir: &Path) -> Result<()> {
        self.ensure_current_schema()?;
        let path = repo_dir.join("registry.json");
        let content = serde_json::to_string_pretty(self)
            .map_err(|e| CompileError::without_span(format!("failed to serialize registry.json: {}", e)))?;
        super::replace_package_state(&path, content.as_bytes())
    }

    /// Append a new version entry. If registry.json does not exist, creates it.
    pub fn append_version(repo_dir: &Path, name: &str, namespace: &str, version: RegistryVersion) -> Result<()> {
        let mut index = if repo_dir.join("registry.json").exists() {
            Self::read_from_repo(repo_dir)?
        } else {
            Self {
                schema_version: Self::CURRENT_SCHEMA_VERSION,
                name: name.to_string(),
                namespace: namespace.to_string(),
                versions: Vec::new(),
            }
        };

        // Remove existing version if present (update semantics)
        index.versions.retain(|v| v.version != version.version);
        index.versions.push(version);

        index.write_to_repo(repo_dir)
    }

    /// Find the latest non-yanked version matching a version requirement.
    pub fn find_matching_version(&self, version_req: &str) -> Option<&RegistryVersion> {
        let req = crate::package::version::parse_version_req(version_req).ok()?;

        self.find_matching_version_with_req(&req, false)
    }

    /// Find a matching version for resolver use.
    ///
    /// Range and compatible requirements always skip yanked versions. An exact
    /// `=x.y.z` pin may select a yanked version so the caller can honour an
    /// explicit pin while emitting a warning with the yank metadata.
    pub fn find_matching_version_allowing_yanked_pin(&self, version_req: &str) -> Option<&RegistryVersion> {
        let req = crate::package::version::parse_version_req(version_req).ok()?;
        let allow_yanked = matches!(req, crate::package::VersionReq::Exact(_));

        self.find_matching_version_with_req(&req, allow_yanked)
    }

    pub fn find_matching_version_for_resolution(
        &self,
        version_req: &str,
        policy: RegistryResolutionPolicy,
    ) -> Option<&RegistryVersion> {
        let req = crate::package::version::parse_version_req(version_req).ok()?;
        let allow_suppressed_exact_pin = matches!(req, crate::package::VersionReq::Exact(_));

        self.find_matching_version_with_req_and_policy(&req, allow_suppressed_exact_pin, policy)
    }

    pub(crate) fn find_matching_version_for_resolution_ignoring_compiler(
        &self,
        version_req: &str,
        policy: RegistryResolutionPolicy,
    ) -> Option<&RegistryVersion> {
        let req = crate::package::version::parse_version_req(version_req).ok()?;
        let allow_suppressed_exact_pin = matches!(req, crate::package::VersionReq::Exact(_));
        self.versions
            .iter()
            .filter(|version| version.resolver_block_reason(policy, allow_suppressed_exact_pin).is_none())
            .filter(|version| crate::package::version::satisfies(&version.version, &req))
            .max_by(|left, right| compare_registry_versions(&left.version, &right.version))
    }

    fn find_matching_version_with_req(&self, req: &crate::package::VersionReq, allow_yanked: bool) -> Option<&RegistryVersion> {
        self.find_matching_version_with_req_and_policy(
            req,
            allow_yanked,
            RegistryResolutionPolicy { allow_unverified: true, allow_quarantined: true },
        )
    }

    fn find_matching_version_with_req_and_policy(
        &self,
        req: &crate::package::VersionReq,
        allow_suppressed_exact_pin: bool,
        policy: RegistryResolutionPolicy,
    ) -> Option<&RegistryVersion> {
        self.versions
            .iter()
            .filter(|v| v.resolver_block_reason(policy, allow_suppressed_exact_pin).is_none())
            .filter(|v| crate::package::version::satisfies(&v.version, req))
            .filter(|v| v.supports_compiler(crate::VERSION))
            .max_by(|a, b| compare_registry_versions(&a.version, &b.version))
    }
}

fn default_registry_compiler_requirement() -> String {
    "*".to_string()
}

// ---------------------------------------------------------------------------
// Source hash computation
// ---------------------------------------------------------------------------

/// Compute the source hash of a package directory.
/// Walks all source files, frames every relative path and content with its
/// length under a domain tag, then returns the blake2b-256 hex digest.
pub fn compute_source_hash(root: &Path) -> Result<String> {
    let mut hasher = ckb_blake2b256_stream::Hasher::new();
    hasher.update(b"cellscript-package-source-hash-v2\0");
    visit_source_entries(root, |path, content| {
        hasher.update(&(path.len() as u64).to_le_bytes());
        hasher.update(path);
        hasher.update(&(content.len() as u64).to_le_bytes());
        hasher.update(content);
    })?;
    Ok(crate::hex_encode(&hasher.finalize()))
}

fn visit_source_entries(root: &Path, mut visit: impl FnMut(&[u8], &[u8])) -> Result<()> {
    let root = std::fs::canonicalize(root)?;
    let manifest_path = root.join("Cell.toml");
    let mut manifest = SourceHashManifest::default();
    let manifest_present = match manifest_path.symlink_metadata() {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(error.into()),
    };
    if manifest_present {
        let content = read_regular_package_input(&manifest_path, crate::MAX_SOURCE_BYTES)?;
        manifest = toml::from_str(&content)
            .map_err(|e| CompileError::without_span(format!("failed to parse Cell.toml for source hashing: {}", e)))?;
        visit(b"Cell.toml", content.as_bytes());
    }

    for file_path in collect_hash_source_files(&root, &manifest)? {
        let rel = file_path
            .strip_prefix(&root)
            .map_err(|_| CompileError::without_span(format!("source '{}' resolves outside the package root", file_path.display())))?;
        let relative = rel.to_str().ok_or_else(|| CompileError::without_span("package source path must be UTF-8"))?;
        // A literal backslash on Unix must never alias a directory separator
        // in a path recorded by a lock on another platform.
        if !cfg!(windows) && relative.contains('\\') {
            return Err(CompileError::without_span(format!("package source path {relative:?} contains a backslash"))
                .with_code(crate::error::DiagnosticCode::E2604));
        }
        let relative = relative.replace('\\', "/");
        if relative.chars().any(char::is_control) {
            return Err(CompileError::without_span(format!("package source path {relative:?} contains a control character"))
                .with_code(crate::error::DiagnosticCode::E2604));
        }
        let content = read_regular_package_input(&file_path, crate::MAX_SOURCE_BYTES)?;
        visit(relative.as_bytes(), content.as_bytes());
    }

    Ok(())
}

/// The source hash a lock written before hashing was framed records: the same
/// walk, with each path and content only separated by `:` and ended by a
/// newline. It is computed to recognise such a lock and name its migration;
/// nothing is pinned with it any more.
pub(crate) fn unframed_source_hash(root: &Path) -> Result<String> {
    let mut hasher = ckb_blake2b256_stream::Hasher::new();
    visit_source_entries(root, |path, content| {
        hasher.update(path);
        hasher.update(b":");
        hasher.update(content);
        hasher.update(b"\n");
    })?;
    Ok(crate::hex_encode(&hasher.finalize()))
}

/// A matching legacy digest is a migration hint only. It cannot establish
/// that the current package has the same files or contents.
pub(crate) fn lock_records_unframed_source_hash(locked: Option<&str>, root: &Path) -> bool {
    locked.is_some_and(|locked| unframed_source_hash(root).is_ok_and(|unframed| unframed == locked))
}

/// The refusal for a lock from before source hashes were framed. `--locked`
/// and `--frozen` never rewrite it, so the migration is one explicit re-pin.
pub(crate) fn unframed_lock_refusal(what: &str) -> CompileError {
    CompileError::without_span(format!(
        "Cell.lock {what} matches a digest from before package source hashes were boundary-framed. Verify the source files and dependency revisions against a trusted copy before running `cellc lock` to re-pin them. Review the new lock before committing it."
    ))
    .with_code(crate::error::DiagnosticCode::E2600)
}

/// Size caps for the state files a package, a dependency or a Registry
/// repository controls: `Cell.toml`, `Deployed.toml` and `Cell.lock`. A file
/// past its cap is refused instead of being buffered without bound.
pub(crate) const MAX_MANIFEST_INPUT_BYTES: usize = crate::MAX_SOURCE_BYTES;
pub(crate) const MAX_LOCKFILE_INPUT_BYTES: usize = 4 * crate::MAX_SOURCE_BYTES;
#[cfg(feature = "cli")]
pub(crate) const MAX_UPGRADE_PLAN_INPUT_BYTES: usize = 16 * crate::MAX_SOURCE_BYTES;

/// Opens one package-controlled input for a bounded read. The path must name
/// a regular file of at most `limit` bytes: a symlink, device or FIFO is
/// refused instead of followed, and the reader yields at most `limit + 1`
/// bytes so a file that grows past its cap is refused, not buffered.
fn open_regular_package_input(path: &Path, limit: usize) -> std::io::Result<std::io::Take<std::fs::File>> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || metadata.len() > limit as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("package input '{}' must be a regular file of at most {limit} bytes", path.display()),
        ));
    }
    Ok(std::fs::File::open(path)?.take(limit as u64 + 1))
}

/// [`read_regular_package_input`] as an `io::Result`, for callers that tell
/// a missing file (`ErrorKind::NotFound`) apart from a refused one.
pub(crate) fn read_package_input(path: &Path, limit: usize) -> std::io::Result<String> {
    let mut text = String::new();
    open_regular_package_input(path, limit)?.read_to_string(&mut text)?;
    if text.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("package input '{}' exceeds {limit} bytes", path.display()),
        ));
    }
    Ok(text)
}

pub(crate) fn read_regular_package_input(path: &Path, limit: usize) -> Result<String> {
    read_package_input(path, limit).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            CompileError::without_span(error.to_string())
        } else {
            error.into()
        }
    })
}

/// Reads package-controlled bytes under the admission of [`read_regular_package_input`].
pub(crate) fn read_regular_package_bytes(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_regular_package_input(path, limit)?.read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(CompileError::without_span(format!("package input '{}' exceeds {limit} bytes", path.display())));
    }
    Ok(bytes)
}

#[derive(Debug, Default, Deserialize)]
struct SourceHashManifest {
    #[serde(default)]
    package: Option<SourceHashPackage>,
}

#[derive(Debug, Default, Deserialize)]
struct SourceHashPackage {
    #[serde(default)]
    entry: Option<String>,
    #[serde(default)]
    source_roots: Vec<String>,
}

fn collect_hash_source_files(root: &Path, manifest: &SourceHashManifest) -> Result<Vec<PathBuf>> {
    // The hashed file set must be the exact set compilation and publish
    // snapshots use: a drift here would let one signed source_hash front a
    // differently compiled package. `package_source_file_set` is the single
    // authoritative implementation.
    let utf8_root = camino::Utf8PathBuf::from_path_buf(root.to_path_buf())
        .map_err(|path| CompileError::without_span(format!("package root '{}' is not valid UTF-8", path.display())))?;
    let entry = manifest.package.as_ref().and_then(|package| package.entry.as_deref());
    let source_roots = manifest.package.as_ref().map(|package| package.source_roots.clone()).unwrap_or_default();
    let files = crate::package_source_file_set(&utf8_root, &source_roots, entry)?;
    Ok(files.into_iter().map(|path| path.as_std_path().to_path_buf()).collect())
}

// ---------------------------------------------------------------------------
// Git helpers (reused from PackageManager)
// ---------------------------------------------------------------------------

/// Transports a dependency or Registry clone may use. `https` and `ssh` are
/// authenticated and integrity-protected and `file` serves local development.
/// The `git://` daemon and plaintext `http` carry no integrity, so a
/// dependency fetched through them is whatever the network delivers.
const GIT_TRANSPORTS: [&str; 3] = ["file", "https", "ssh"];

pub(super) fn git_transport_command(directory: Option<&Path>) -> std::result::Result<std::process::Command, String> {
    let mut git = std::process::Command::new("git");
    let allowed = GIT_TRANSPORTS;
    if let Some(directory) = directory {
        git.current_dir(directory);
    }
    let mut protocols = Vec::new();
    if let Some(policy) = std::env::var_os("GIT_ALLOW_PROTOCOL") {
        let policy = policy.to_string_lossy();
        protocols.extend(allowed.into_iter().filter(|protocol| policy.split(':').any(|item| item == *protocol)));
    } else {
        // Git's allowlist overrides protocol.* configuration. Carry forward
        // any restrictions from the same configuration the transport would use.
        let default = git_protocol_policy(directory, "protocol.allow")?;
        let from_user = std::env::var("GIT_PROTOCOL_FROM_USER")
            .map_or(true, |value| matches!(value.to_ascii_lowercase().as_str(), "1" | "yes" | "on" | "true"));
        for protocol in allowed {
            let policy = git_protocol_policy(directory, &format!("protocol.{protocol}.allow"))?;
            let policy = policy.as_deref().or(default.as_deref()).unwrap_or(if protocol == "file" { "user" } else { "always" });
            if policy == "always" || (policy == "user" && from_user) {
                protocols.push(protocol);
            }
        }
    }
    git.env("GIT_ALLOW_PROTOCOL", protocols.join(":"));
    Ok(git)
}

fn git_protocol_policy(directory: Option<&Path>, key: &str) -> std::result::Result<Option<String>, String> {
    let mut git = std::process::Command::new("git");
    if let Some(directory) = directory {
        git.current_dir(directory);
    }
    let output =
        git.args(["config", "--get", key]).output().map_err(|error| format!("failed to read Git protocol policy: {error}"))?;
    match output.status.code() {
        Some(0) => Ok(Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())),
        Some(1) => Ok(None),
        _ => Err(format!("failed to read Git protocol policy: {}", String::from_utf8_lossy(&output.stderr).trim())),
    }
}

pub(super) fn git_cache_checkout_exists(path: &Path) -> std::result::Result<bool, String> {
    match path.symlink_metadata() {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Ok(metadata) if metadata.is_dir() && path.join(".git").symlink_metadata().is_ok_and(|dot_git| dot_git.is_dir()) => Ok(true),
        Ok(_) => Err(format!("git cache path '{}' is occupied by an invalid checkout", path.display())),
        Err(error) => Err(format!("failed to inspect git cache path '{}': {error}", path.display())),
    }
}

pub(super) fn git_clone_or_update(url: &str, target: &Path) -> std::result::Result<(), String> {
    if git_cache_checkout_exists(target)? {
        git_update(target)
    } else {
        git_clone(url, target)
    }
}

pub fn git_clone(url: &str, target: &Path) -> std::result::Result<(), String> {
    let output = git_transport_command(None)?
        .args(["clone", "--", url])
        .arg(target)
        .output()
        .map_err(|e| format!("failed to execute git: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git clone failed: {}", stderr.trim()));
    }

    Ok(())
}

pub fn git_update(clone_dir: &Path) -> std::result::Result<(), String> {
    let output = git_transport_command(Some(clone_dir))?
        .args(["fetch", "--tags", "--prune", "origin"])
        .output()
        .map_err(|e| format!("failed to execute git: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git fetch failed for {}: {}", clone_dir.display(), stderr.trim()));
    }

    Ok(())
}

pub fn git_checkout(clone_dir: &Path, ref_str: &str) -> std::result::Result<(), String> {
    if ref_str.starts_with('-')
        || !std::process::Command::new("git")
            .args(["check-ref-format", "--allow-onelevel", ref_str])
            .output()
            .map_err(|error| format!("failed to validate git ref: {error}"))?
            .status
            .success()
    {
        return Err(format!("invalid git ref '{ref_str}'"));
    }
    let _output = git_transport_command(Some(clone_dir))?
        .args(["fetch", "--", "origin", ref_str])
        .output()
        .map_err(|e| format!("failed to execute git fetch: {}", e))?;

    let revision = match resolve_git_commit(clone_dir, ref_str)? {
        Some(revision) => revision,
        None => resolve_git_commit(clone_dir, &format!("refs/remotes/origin/{ref_str}"))?
            .ok_or_else(|| format!("git ref '{ref_str}' did not resolve to a 40-hex commit id"))?,
    };
    let output = std::process::Command::new("git")
        .args(["checkout", "--detach", &revision, "--"])
        .current_dir(clone_dir)
        .output()
        .map_err(|e| format!("failed to execute git checkout: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("git checkout {} failed: {}", ref_str, stderr.trim()));
    }

    Ok(())
}

fn resolve_git_commit(clone_dir: &Path, reference: &str) -> std::result::Result<Option<String>, String> {
    let resolved = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "--end-of-options", &format!("{reference}^{{commit}}")])
        .current_dir(clone_dir)
        .output()
        .map_err(|error| format!("failed to resolve git ref '{reference}': {error}"))?;
    let revision = String::from_utf8_lossy(&resolved.stdout);
    let revision = revision.trim();
    Ok((resolved.status.success() && revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| revision.to_owned()))
}

pub fn git_revision(clone_dir: &Path) -> std::result::Result<String, String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(clone_dir)
        .output()
        .map_err(|e| format!("failed to execute git rev-parse: {}", e))?;

    if !output.status.success() {
        return Err("git rev-parse failed".to_string());
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// List git tags in a repository, returning pairs of (tag_name, commit_hash).
pub fn git_list_tags(clone_dir: &Path) -> std::result::Result<Vec<(String, String)>, String> {
    let output = std::process::Command::new("git")
        .args(["tag", "-l"])
        .current_dir(clone_dir)
        .output()
        .map_err(|e| format!("failed to execute git tag: {}", e))?;

    if !output.status.success() {
        return Err("git tag list failed".to_string());
    }

    let tags_str = String::from_utf8_lossy(&output.stdout);
    let mut result = Vec::new();
    for tag in tags_str.lines() {
        let tag = tag.trim();
        if tag.is_empty() {
            continue;
        }
        // Get the commit hash for each tag
        let rev_output = std::process::Command::new("git")
            .args(["rev-list", "-1", &format!("refs/tags/{tag}"), "--"])
            .current_dir(clone_dir)
            .output()
            .map_err(|e| format!("failed to get revision for tag '{}': {}", tag, e))?;

        if rev_output.status.success() {
            let rev = String::from_utf8_lossy(&rev_output.stdout).trim().to_string();
            result.push((tag.to_string(), rev));
        }
    }

    Ok(result)
}

// ---------------------------------------------------------------------------
// Internal utilities
// ---------------------------------------------------------------------------

fn simple_hash(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in s.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn compare_registry_versions(left: &str, right: &str) -> std::cmp::Ordering {
    match (semver::Version::parse(left), semver::Version::parse(right)) {
        (Ok(left), Ok(right)) => left.cmp(&right),
        (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
        (Err(_), Ok(_)) => std::cmp::Ordering::Less,
        (Err(_), Err(_)) => left.cmp(right),
    }
}

/// A streaming blake2b-256 hasher (simplified, using the existing ckb_blake2b256 on final content).
mod ckb_blake2b256_stream {
    use std::collections::VecDeque;

    pub struct Hasher {
        chunks: VecDeque<Vec<u8>>,
    }

    impl Hasher {
        pub fn new() -> Self {
            Self { chunks: VecDeque::new() }
        }

        pub fn update(&mut self, data: &[u8]) {
            self.chunks.push_back(data.to_vec());
        }

        pub fn finalize(self) -> [u8; 32] {
            let mut all = Vec::new();
            for chunk in self.chunks {
                all.extend_from_slice(&chunk);
            }
            crate::ckb_blake2b256(&all)
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn source_hash_requires_manifest_selections_to_stay_in_the_package() {
        let package = tempfile::tempdir().unwrap();
        let manifest = package.path().join("Cell.toml");
        for selection in ["entry = \"../sibling.cell\"", "source_roots = [\"../sibling\"]"] {
            std::fs::write(&manifest, format!("[package]\n{selection}\n")).unwrap();
            let error = super::compute_source_hash(package.path()).unwrap_err();
            assert!(error.to_string().contains("stays inside the package root"));
        }
    }

    #[test]
    fn source_hash_separates_file_boundaries_and_refuses_control_characters_in_names() {
        let package_with = |files: &[(&str, &str)]| {
            let package = tempfile::tempdir().unwrap();
            for (name, content) in files {
                let path = package.path().join("src").join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, content).unwrap();
            }
            package
        };
        let hash = |package: &tempfile::TempDir| super::compute_source_hash(package.path()).unwrap();
        // One file whose content reads like a second entry, against two files:
        // Both inputs must exercise the old framing ambiguity.
        let one = package_with(&[("a.cell", "1\nsrc/b.cell:2")]);
        let two = package_with(&[("a.cell", "1"), ("b.cell", "2")]);
        assert_eq!(super::unframed_source_hash(one.path()).unwrap(), super::unframed_source_hash(two.path()).unwrap());
        assert_ne!(hash(&one), hash(&two));
        assert_eq!(hash(&two), hash(&package_with(&[("b.cell", "2"), ("a.cell", "1")])), "the file order does not matter");
        #[cfg(unix)]
        for (path, diagnostic) in
            [("a\nb.cell", "control character"), ("d\nx/a.cell", "control character"), ("d\\a.cell", "backslash")]
        {
            let package = package_with(&[(path, "1")]);
            let error = super::compute_source_hash(package.path()).unwrap_err().to_string();
            assert!(error.contains(diagnostic), "{error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn source_hash_checks_resolved_paths_before_reading_sources() {
        let package = tempfile::tempdir().unwrap();
        let sibling = tempfile::tempdir().unwrap();
        let source = sibling.path().join("main.cell");
        std::fs::write(&source, "module example;").unwrap();
        std::os::unix::fs::symlink(source, package.path().join("main.cell")).unwrap();
        std::fs::write(package.path().join("Cell.toml"), "[package]\nentry = \"main.cell\"\n").unwrap();
        let error = super::compute_source_hash(package.path()).unwrap_err();
        assert!(error.to_string().contains("resolves outside the package root"));
    }

    use super::*;

    fn write_binding_fixture(root: &Path) {
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cell.toml"),
            b"[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"demo\"\nnamespace = \"cellscript\"\nversion = \"1.2.3\"\nentry = \"src/main.cell\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/main.cell"), b"module demo;\n").unwrap();
        std::fs::write(root.join("src/helper.cell"), b"module demo::helper;\n").unwrap();
    }

    #[test]
    fn source_hash_covers_exactly_the_authoritative_compile_file_set() {
        let root = tempfile::tempdir().unwrap();
        write_binding_fixture(root.path());
        // Root-level stray files participate in neither compilation nor the
        // hash; the lockfile is signed separately through lockfile_hash.
        std::fs::write(root.path().join("rogue.cell"), b"module rogue;\n").unwrap();
        std::fs::write(root.path().join("Cell.lock"), b"lock bytes\n").unwrap();

        let utf8_root = camino::Utf8PathBuf::from_path_buf(root.path().to_path_buf()).unwrap();
        let entry = crate::explicit_manifest_entry(&utf8_root).unwrap();
        let authoritative = crate::package_source_file_set(&utf8_root, &[], entry.as_deref()).unwrap();
        let names = authoritative.iter().map(|path| path.file_name().unwrap().to_string()).collect::<Vec<_>>();
        assert!(names.iter().any(|name| name == "main.cell"), "entry is in the compile set");
        assert!(names.iter().any(|name| name == "helper.cell"), "src sibling is in the compile set");
        assert!(!names.iter().any(|name| name == "rogue.cell"), "stray root file is outside the compile set");

        let base = compute_source_hash(root.path()).unwrap();
        std::fs::write(root.path().join("rogue.cell"), b"module rogue; changed\n").unwrap();
        std::fs::write(root.path().join("Cell.lock"), b"lock bytes changed\n").unwrap();
        assert_eq!(compute_source_hash(root.path()).unwrap(), base, "non-participating bytes must not move the signed source hash");
        std::fs::write(root.path().join("src/helper.cell"), b"module demo::helper; changed\n").unwrap();
        assert_ne!(compute_source_hash(root.path()).unwrap(), base, "participating source bytes must move the signed source hash");
    }

    #[test]
    fn distinct_compiled_packages_get_distinct_source_hashes() {
        // #27: two packages whose compiled file sets differ must never share
        // a source hash, or one signed hash could front both builds.
        let hash_for = |with_extra_module: bool| {
            let root = tempfile::tempdir().unwrap();
            write_binding_fixture(root.path());
            if with_extra_module {
                std::fs::write(root.path().join("src/extra.cell"), b"module demo::extra;\n").unwrap();
            }
            compute_source_hash(root.path()).unwrap()
        };
        assert_ne!(hash_for(false), hash_for(true));
    }

    #[test]
    fn ls_idl_profile_binds_exact_bytes_to_lock_executable_suffix() {
        use sha2::Digest as _;

        let idl = br#"{
  "witness": [
    {"name":"signature","type":"secp256k1_sig","required":true},
    {"name":"memo","type":"bytes","required":false}
  ]
}"#;
        validate_ls_idl_document(idl).unwrap();
        let abi_hash = crate::hex_encode(&crate::ckb_blake2b256(idl));
        let digest = sha2::Sha256::digest(idl);
        let digest_hex = crate::hex_encode(digest.as_slice());
        let contract = serde_json::json!({
            "schema": ARTIFACT_PROFILE_CONTRACT_SCHEMA,
            "artifact_kind": "deployable_contract",
            "profile": "ckb_executable",
            "build": {
                "target": "riscv64imac-unknown-none-elf",
                "toolchain": "rustc 1.97.1",
                "profile": "release",
                "source_revision": "0123456789abcdef",
                "reproducible": false
            },
            "security": { "status": "review_required" },
            "ckb": {
                "vm_version": "2",
                "script_role": "lock",
                "hash_type": "data1",
                "dep_type": "code",
                "abi_hash": abi_hash
            },
            "interface": {
                "schema": LS_IDL_INTERFACE_SCHEMA,
                "format": "ls-idl",
                "format_version": LS_IDL_FORMAT_VERSION,
                "object_role": "abi",
                "content_type": LS_IDL_CONTENT_TYPE,
                "encoding": "linear-le-v0",
                "commitment": {
                    "algorithm": "sha256",
                    "placement": "code-cell-data-suffix-32",
                    "digest": digest_hex
                }
            }
        });
        validate_artifact_profile_contract(
            "deployable_contract",
            "ckb_executable",
            &contract,
            ArtifactContractHashes {
                abi_hash: Some(&abi_hash),
                abi_sha256: Some(&digest_hex),
                executable_ls_idl_bound: Some(true),
                ..Default::default()
            },
        )
        .unwrap();

        let error = validate_artifact_profile_contract(
            "deployable_contract",
            "ckb_executable",
            &contract,
            ArtifactContractHashes {
                abi_hash: Some(&abi_hash),
                abi_sha256: Some(&digest_hex),
                executable_ls_idl_bound: Some(false),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(error.contains("exact 32-byte suffix"));
    }

    #[test]
    fn ls_idl_schema_rejects_unknown_types_and_duplicate_fields() {
        let unknown = br#"{"witness":[{"name":"digest","type":"[u8;32]","required":true}]}"#;
        assert!(validate_ls_idl_document(unknown).unwrap_err().contains("must be one of"));
        let duplicate = br#"{"witness":[{"name":"n","type":"uint8","required":true},{"name":"n","type":"uint64","required":true}]}"#;
        assert!(validate_ls_idl_document(duplicate).unwrap_err().contains("unique"));
    }

    #[test]
    fn audited_artifact_contract_binds_the_immutable_audit_report() {
        let artifact_hash = "11".repeat(32);
        let abi_hash = "22".repeat(32);
        let audit_report_hash = "33".repeat(32);
        let contract = serde_json::json!({
            "schema": ARTIFACT_PROFILE_CONTRACT_SCHEMA,
            "artifact_kind": "deployable_contract",
            "profile": "ckb_executable",
            "build": {
                "target": "riscv64imac-unknown-none-elf",
                "toolchain": "rustc 1.97.1",
                "profile": "release",
                "source_revision": "0123456789abcdef",
                "reproducible": false
            },
            "security": {
                "status": "audited",
                "audit_report_hash": audit_report_hash
            },
            "ckb": {
                "vm_version": "2",
                "script_role": "type",
                "hash_type": "data1",
                "dep_type": "code",
                "abi_hash": abi_hash
            }
        });
        let hashes = ArtifactContractHashes {
            artifact_hash: Some(&artifact_hash),
            abi_hash: Some(&abi_hash),
            abi_sha256: None,
            executable_ls_idl_bound: None,
            build_recipe_hash: None,
            audit_report_hash: Some(&audit_report_hash),
        };

        validate_artifact_profile_contract("deployable_contract", "ckb_executable", &contract, hashes).unwrap();

        let error = validate_artifact_profile_contract(
            "deployable_contract",
            "ckb_executable",
            &contract,
            ArtifactContractHashes { audit_report_hash: None, ..hashes },
        )
        .unwrap_err();
        assert!(error.contains("security.audit_report_hash"));
    }

    #[test]
    fn package_manifest_hash_is_independent_of_map_insertion_order() {
        let first: PackageManifest = toml::from_str(
            r#"[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "demo"
version = "1.2.3"

[dependencies]
alpha = "1"
beta = "2"

[metadata]
left = "a"
right = "b"
"#,
        )
        .unwrap();
        let second: PackageManifest = toml::from_str(
            r#"[package]
cellscript_version = ">=0.40.0-alpha.1"
edition = "2027"
name = "demo"
version = "1.2.3"

[dependencies]
beta = "2"
alpha = "1"

[metadata]
right = "b"
left = "a"
"#,
        )
        .unwrap();

        assert_eq!(compute_package_manifest_hash(&first).unwrap(), compute_package_manifest_hash(&second).unwrap());
    }

    #[cfg(feature = "cli")]
    fn public_registry_test_payload() -> PublicRegistryPackage {
        serde_json::from_value(serde_json::json!({
            "schema": "cellscript-registry-artifact",
            "namespace": "cellscript",
            "name": "demo",
            "repository": "https://github.com/cellscript/demo",
            "artifact": {
                "kind": "source_library",
                "profile": "cellscript_source",
                "consumption_mode": "dependency",
                "language": "cellscript"
            },
            "releases": [{
                "release": "1.2.3",
                "verification_status": "verified",
                "availability_status": "active",
                "registry_entry": {
                    "schema_version": 1,
                    "namespace": "cellscript",
                    "name": "demo",
                    "versions": [{
                        "version": "1.2.3",
                        "tag": "v1.2.3",
                        "source_hash": "source-hash",
                        "cellscript_version": "0.23.0",
                        "compiler_requirement": format!(">={}", crate::VERSION),
                        "edition": "2027",
                        "compatibility_profile_hash": "profile-hash",
                        "dependencies": {},
                        "status": "source_published",
                        "yanked": false
                    }]
                },
                "immutable_bundle": {
                    "schema": "cellscript-registry-immutable-bundle",
                    "url": "https://registry.cellscript.dev/source-snapshots/cellscript/demo/1.2.3/example.json",
                    "snapshot_hash": format!("sha256:{}", "1".repeat(64)),
                    "source_hash": "source-hash",
                    "size_bytes": 123,
                    "content_type": "application/vnd.cellscript.source-snapshot+json"
                }
            }]
        }))
        .unwrap()
    }

    #[test]
    #[cfg(feature = "cli")]
    fn public_registry_states_override_publisher_claim() {
        let (entry, index, snapshots) = public_registry_test_payload().into_resolution("cellscript", "demo").unwrap();
        assert_eq!(entry.source, "https://github.com/cellscript/demo");
        assert_eq!(index.versions.len(), 1);
        assert_eq!(index.versions[0].status, RegistryEntryStatus::VerifiedBuild);
        assert!(!index.versions[0].yanked);
        assert_eq!(snapshots["1.2.3"].source_hash, "source-hash");
    }

    #[test]
    #[cfg(feature = "cli")]
    fn public_registry_suppressed_release_does_not_hide_active_siblings() {
        for status in ["yanked", "deprecated"] {
            for suppressed_first in [false, true] {
                let mut payload = public_registry_test_payload();
                let mut suppressed = public_registry_test_payload().releases.remove(0);
                suppressed.release = "1.2.2".to_string();
                suppressed.registry_entry.versions[0].version = suppressed.release.clone();
                suppressed.availability_status = status.to_string();
                payload.releases.insert(usize::from(!suppressed_first), suppressed);
                let (_, index, snapshots) = payload.into_resolution("cellscript", "demo").unwrap();
                assert_eq!(index.find_matching_version("^1.2").unwrap().version, "1.2.3");
                assert!(index.find_matching_version("=1.2.3").is_some());
                assert!(index.find_matching_version_allowing_yanked_pin("=1.2.2").is_none());
                assert_eq!(snapshots.len(), 1);
                assert!(snapshots.contains_key("1.2.3"));
            }
            let mut payload = public_registry_test_payload();
            payload.releases[0].availability_status = status.to_string();
            assert!(payload.into_resolution("cellscript", "demo").unwrap_err().message.contains("no visible versions"));
        }
    }

    #[cfg(feature = "cli")]
    #[test]
    fn generated_source_snapshot_materialization_checks_paths_and_file_hashes() {
        use base64::Engine as _;

        let manifest = b"[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nname = \"demo\"\nversion = \"1.2.3\"\nnamespace = \"cellscript\"\nedition = \"2027\"\nentry = \"src/main.cell\"\n";
        let source = b"script Demo {}\n";
        let file = |path: &str, content: &[u8]| {
            serde_json::json!({
                "path": path,
                "blake2b256": crate::hex_encode(&crate::ckb_blake2b256(content)),
                "content_base64": base64::engine::general_purpose::STANDARD.encode(content),
            })
        };
        let snapshot = serde_json::to_vec(&serde_json::json!({
            "schema": "cellscript-source-snapshot-v1",
            "package": { "namespace": "cellscript", "name": "demo", "version": "1.2.3" },
            "files": [file("Cell.toml", manifest), file("src/main.cell", source)],
        }))
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let destination = root.path().join("valid");
        unpack_generated_source_snapshot(&snapshot, &destination, "cellscript", "demo", "1.2.3").unwrap();
        assert_eq!(std::fs::read(destination.join("src/main.cell")).unwrap(), source);

        let unsafe_snapshot = serde_json::to_vec(&serde_json::json!({
            "schema": "cellscript-source-snapshot-v1",
            "package": { "namespace": "cellscript", "name": "demo", "version": "1.2.3" },
            "files": [file("../Cell.toml", manifest)],
        }))
        .unwrap();
        let error = unpack_generated_source_snapshot(&unsafe_snapshot, &root.path().join("unsafe"), "cellscript", "demo", "1.2.3")
            .unwrap_err();
        assert!(error.to_string().contains("unsafe"));
        assert!(!root.path().join("Cell.toml").exists());
    }

    #[cfg(feature = "cli")]
    #[test]
    fn public_snapshot_descriptor_rejects_opaque_archives() {
        let snapshot = PublicRegistrySourceSnapshot {
            schema: "cellscript-registry-immutable-bundle".to_string(),
            url: "https://registry.cellscript.dev/source-snapshots/demo.tar".to_string(),
            snapshot_hash: format!("sha256:{}", "1".repeat(64)),
            source_hash: "source-hash".to_string(),
            size_bytes: 42,
            content_type: "application/x-tar".to_string(),
        };
        let error = validate_public_source_snapshot_descriptor(&snapshot, "source-hash").unwrap_err();
        assert!(error.to_string().contains("does not support source snapshot content type"));
    }

    #[cfg(feature = "cli")]
    #[test]
    fn public_source_snapshot_download_is_hash_bound_and_materialized_without_git() {
        use base64::Engine as _;
        use std::io::Read as _;

        let source_root = tempfile::tempdir().unwrap();
        std::fs::create_dir(source_root.path().join("src")).unwrap();
        let manifest = b"[package]\ncellscript_version = \">=0.40.0-alpha.1\"\nedition = \"2027\"\nname = \"demo\"\nnamespace = \"cellscript\"\nversion = \"1.2.3\"\nentry = \"src/main.cell\"\n";
        let source = b"script Demo {}\n";
        std::fs::write(source_root.path().join("Cell.toml"), manifest).unwrap();
        std::fs::write(source_root.path().join("src/main.cell"), source).unwrap();
        let source_hash = compute_source_hash(source_root.path()).unwrap();
        let snapshot_file = |path: &str, content: &[u8]| {
            serde_json::json!({
                "path": path,
                "blake2b256": crate::hex_encode(&crate::ckb_blake2b256(content)),
                "content_base64": base64::engine::general_purpose::STANDARD.encode(content),
            })
        };
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schema": "cellscript-source-snapshot-v1",
            "package": { "namespace": "cellscript", "name": "demo", "version": "1.2.3" },
            "files": [snapshot_file("Cell.toml", manifest), snapshot_file("src/main.cell", source)],
        }))
        .unwrap();
        let snapshot_hash = format!("sha256:{}", hex::encode(Sha256::digest(&bytes)));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let response_bytes = bytes.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            let headers = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
                response_bytes.len()
            );
            std::io::Write::write_all(&mut stream, headers.as_bytes()).unwrap();
            std::io::Write::write_all(&mut stream, &response_bytes).unwrap();
        });
        let descriptor = PublicRegistrySourceSnapshot {
            schema: "cellscript-registry-immutable-bundle".to_string(),
            url: format!("http://{address}/snapshot.json"),
            snapshot_hash: snapshot_hash.clone(),
            source_hash: source_hash.clone(),
            size_bytes: bytes.len() as u64,
            content_type: "application/vnd.cellscript.source-snapshot+json".to_string(),
        };
        let cache = tempfile::tempdir().unwrap();
        let materialized = materialize_public_source_snapshot_from(
            &format!("http://{address}"),
            &descriptor,
            cache.path(),
            "cellscript",
            "demo",
            "1.2.3",
            &source_hash,
        )
        .unwrap();
        server.join().unwrap();
        assert_eq!(compute_source_hash(&materialized).unwrap(), source_hash);
        assert_eq!(std::fs::read(materialized.join("src/main.cell")).unwrap(), source);
        assert!(materialized
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(snapshot_hash.trim_start_matches("sha256:").get(..16).unwrap()));
    }

    #[test]
    fn snapshot_downloads_take_the_same_admission_as_immutable_bundles() {
        use crate::cli::download_admission::{validate_download_url, PUBLIC_SNAPSHOT};

        let public_registry = "https://api.registry.example";
        // A public Registry, or a lockfile pinned through one, cannot point a
        // snapshot download at loopback, private space or plaintext HTTP.
        for url in [
            "http://127.0.0.1:8787/snapshots/demo.json",
            "https://127.0.0.1/snapshots/demo.json",
            "http://snapshots.example/demo.json",
            "https://10.1.2.3/demo.json",
            "https://169.254.169.254/latest/meta-data",
            "https://user:secret@snapshots.example/demo.json",
            "file:///etc/passwd",
        ] {
            assert!(validate_download_url(url, public_registry, PUBLIC_SNAPSHOT).is_err(), "{url}");
        }
        assert!(validate_download_url("https://snapshots.example/demo.json", public_registry, PUBLIC_SNAPSHOT).is_ok());
        // A loopback development Registry may serve its snapshots over HTTP on loopback.
        let dev_registry = "http://127.0.0.1:8787";
        assert!(validate_download_url("http://127.0.0.1:8787/snapshots/demo.json", dev_registry, PUBLIC_SNAPSHOT).is_ok());
        assert!(validate_download_url("https://10.1.2.3/demo.json", dev_registry, PUBLIC_SNAPSHOT).is_err());
        assert!(download_public_source_snapshot(public_registry, &admitted_descriptor("https://127.0.0.1/demo.json")).is_err());
    }

    fn admitted_descriptor(url: &str) -> PublicRegistrySourceSnapshot {
        PublicRegistrySourceSnapshot {
            schema: "cellscript-registry-immutable-bundle".to_string(),
            url: url.to_string(),
            snapshot_hash: format!("sha256:{}", "00".repeat(32)),
            source_hash: format!("0x{}", "00".repeat(32)),
            size_bytes: 1,
            content_type: "application/vnd.cellscript.source-snapshot+json".to_string(),
        }
    }

    #[test]
    #[cfg(feature = "cli")]
    fn snapshot_hash_mismatch_does_not_report_what_was_received() {
        let refusal = snapshot_hash_mismatch("public Registry source snapshot", "sha256:expected", "run `cellc update`").to_string();
        assert!(refusal.contains("expected 'sha256:expected'") && refusal.contains("run `cellc update`"), "{refusal}");
        assert!(!refusal.contains("got"), "the received digest describes a response the caller may never see: {refusal}");
    }

    #[test]
    fn git_transports_never_include_unauthenticated_protocols() {
        // A caller's GIT_ALLOW_PROTOCOL can only narrow the list.
        let command = git_transport_command(None).unwrap();
        let policy = command
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new("GIT_ALLOW_PROTOCOL"))
            .map(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()).unwrap_or_default())
            .unwrap_or_default();
        let protocols = policy.split(':').filter(|item| !item.is_empty()).collect::<Vec<_>>();
        assert!(protocols.iter().all(|protocol| GIT_TRANSPORTS.contains(protocol)), "{policy}");
        assert!(!protocols.is_empty(), "{policy}");
        for refused in ["git", "http", "ext"] {
            assert!(!protocols.contains(&refused), "{refused} must not be a dependency transport: {policy}");
        }
    }

    #[test]
    fn registry_url_components_cannot_move_the_request() {
        for admitted in ["cellscript", "cellscript-labs", "a.b", "A1_"] {
            assert!(validate_registry_url_component(admitted, "registry namespace").is_ok(), "{admitted}");
        }
        for refused in ["", ".", "..", "a/b", "a\\b", "x?admin=1", "x#frag", "%2e%2e", "a b", "x:y", "a\0b", "名字"] {
            assert!(validate_registry_url_component(refused, "registry namespace").is_err(), "{refused:?}");
        }
    }

    #[test]
    fn registry_index_find_matching_version() {
        let index = RegistryIndex {
            schema_version: RegistryIndex::CURRENT_SCHEMA_VERSION,
            name: "token".to_string(),
            namespace: "cellscript".to_string(),
            versions: vec![
                RegistryVersion {
                    edition: crate::CURRENT_EDITION,
                    compatibility_profile_hash: "test-compatibility-profile".to_string(),
                    version: "0.1.0".to_string(),
                    tag: "v0.1.0".to_string(),
                    source_hash: "hash1".to_string(),
                    cellscript_version: "0.19.0".to_string(),
                    dependencies: BTreeMap::new(),
                    abi_index: None,
                    schema_hash: None,
                    license: None,
                    released_at: None,
                    status: RegistryEntryStatus::VerifiedBuild,
                    yanked: false,
                    yanked_at: None,
                    yanked_reason: None,
                    replaced_by: None,
                    audit: None,
                    compiler_requirement: format!(">={}", crate::VERSION),
                },
                RegistryVersion {
                    edition: crate::CURRENT_EDITION,
                    compatibility_profile_hash: "test-compatibility-profile".to_string(),
                    version: "0.3.2".to_string(),
                    tag: "v0.3.2".to_string(),
                    source_hash: "hash2".to_string(),
                    cellscript_version: "0.19.0".to_string(),
                    dependencies: BTreeMap::new(),
                    abi_index: None,
                    schema_hash: None,
                    license: None,
                    released_at: None,
                    status: RegistryEntryStatus::VerifiedBuild,
                    yanked: false,
                    yanked_at: None,
                    yanked_reason: None,
                    replaced_by: None,
                    audit: None,
                    compiler_requirement: format!(">={}", crate::VERSION),
                },
                RegistryVersion {
                    edition: crate::CURRENT_EDITION,
                    compatibility_profile_hash: "test-compatibility-profile".to_string(),
                    version: "0.3.0".to_string(),
                    tag: "v0.3.0".to_string(),
                    source_hash: "hash3".to_string(),
                    cellscript_version: "0.19.0".to_string(),
                    dependencies: BTreeMap::new(),
                    abi_index: None,
                    schema_hash: None,
                    license: None,
                    released_at: None,
                    status: RegistryEntryStatus::VerifiedBuild,
                    yanked: false,
                    yanked_at: None,
                    yanked_reason: None,
                    replaced_by: None,
                    audit: None,
                    compiler_requirement: format!(">={}", crate::VERSION),
                },
            ],
        };

        // Should find the latest 0.3.x version
        let found = index.find_matching_version("0.3.0").unwrap();
        assert_eq!(found.version, "0.3.2");
        assert_eq!(found.tag, "v0.3.2");

        // Should find the only 0.1.x version
        let found = index.find_matching_version("0.1.0").unwrap();
        assert_eq!(found.version, "0.1.0");

        // Should not find a non-existent major version
        assert!(index.find_matching_version("1.0.0").is_none());
    }

    #[test]
    fn registry_resolution_selects_latest_compiler_compatible_release() {
        let compatible = RegistryVersion {
            edition: crate::CURRENT_EDITION,
            compatibility_profile_hash: "test-compatibility-profile".to_string(),
            version: "1.0.0".to_string(),
            tag: "v1.0.0".to_string(),
            source_hash: "compatible".to_string(),
            cellscript_version: crate::VERSION.to_string(),
            compiler_requirement: format!(">={}", crate::VERSION),
            dependencies: BTreeMap::new(),
            abi_index: None,
            schema_hash: None,
            license: None,
            released_at: None,
            status: RegistryEntryStatus::VerifiedBuild,
            yanked: false,
            yanked_at: None,
            yanked_reason: None,
            replaced_by: None,
            audit: None,
        };
        let incompatible = RegistryVersion {
            version: "1.1.0".to_string(),
            tag: "v1.1.0".to_string(),
            source_hash: "future".to_string(),
            compiler_requirement: ">=999.0.0".to_string(),
            ..compatible.clone()
        };
        let next_interface_line = RegistryVersion {
            version: "2.0.0".to_string(),
            tag: "v2.0.0".to_string(),
            source_hash: "next-interface-line".to_string(),
            ..compatible.clone()
        };
        let index = RegistryIndex {
            schema_version: RegistryIndex::CURRENT_SCHEMA_VERSION,
            name: "token".to_string(),
            namespace: "cellscript".to_string(),
            versions: vec![compatible, incompatible, next_interface_line],
        };

        let selected = index
            .find_matching_version_for_resolution(">=1.0.0, <2.0.0", RegistryResolutionPolicy::default())
            .expect("the latest compiler-compatible release must be selected");
        assert_eq!(selected.version, "1.0.0");
        assert!(index.find_matching_version_for_resolution("=1.1.0", RegistryResolutionPolicy::default()).is_none());
        assert_eq!(
            index
                .find_matching_version_for_resolution_ignoring_compiler("=1.1.0", RegistryResolutionPolicy::default())
                .expect("diagnostics retain the incompatible candidate")
                .version,
            "1.1.0"
        );
    }

    #[test]
    fn registry_index_rejects_malformed_compiler_requirement() {
        let index = RegistryIndex {
            schema_version: RegistryIndex::CURRENT_SCHEMA_VERSION,
            name: "token".to_string(),
            namespace: "cellscript".to_string(),
            versions: vec![RegistryVersion {
                edition: crate::CURRENT_EDITION,
                compatibility_profile_hash: "test-compatibility-profile".to_string(),
                version: "1.0.0".to_string(),
                tag: "v1.0.0".to_string(),
                source_hash: "hash".to_string(),
                cellscript_version: crate::VERSION.to_string(),
                compiler_requirement: "not-semver".to_string(),
                dependencies: BTreeMap::new(),
                abi_index: None,
                schema_hash: None,
                license: None,
                released_at: None,
                status: RegistryEntryStatus::VerifiedBuild,
                yanked: false,
                yanked_at: None,
                yanked_reason: None,
                replaced_by: None,
                audit: None,
            }],
        };
        let repo = tempfile::tempdir().unwrap();

        let error = index.write_to_repo(repo.path()).unwrap_err();

        assert_eq!(error.code.as_deref(), Some("E2600"));
        assert!(error.message.contains("not-semver"), "{}", error.message);
        assert!(!repo.path().join("registry.json").exists());
    }

    #[test]
    fn registry_index_skips_yanked_versions() {
        let index = RegistryIndex {
            schema_version: RegistryIndex::CURRENT_SCHEMA_VERSION,
            name: "pkg".to_string(),
            namespace: "ns".to_string(),
            versions: vec![RegistryVersion {
                edition: crate::CURRENT_EDITION,
                compatibility_profile_hash: "test-compatibility-profile".to_string(),
                version: "1.0.0".to_string(),
                tag: "v1.0.0".to_string(),
                source_hash: "h1".to_string(),
                cellscript_version: "0.19.0".to_string(),
                dependencies: BTreeMap::new(),
                abi_index: None,
                schema_hash: None,
                license: None,
                released_at: None,
                status: RegistryEntryStatus::VerifiedBuild,
                yanked: true,
                yanked_at: None,
                yanked_reason: None,
                replaced_by: None,
                audit: None,
                compiler_requirement: format!(">={}", crate::VERSION),
            }],
        };

        assert!(index.find_matching_version("1.0.0").is_none());
        assert!(index.find_matching_version_allowing_yanked_pin("1.0.0").is_none());
        let exact = index.find_matching_version_allowing_yanked_pin("=1.0.0").unwrap();
        assert_eq!(exact.version, "1.0.0");
        assert!(exact.yanked);
    }

    #[test]
    fn registry_version_yank_metadata_round_trip() {
        // A yanked version with full Phase 2 metadata must survive JSON
        // serialization and also omit cleanly when the fields are absent.
        let yanked = RegistryVersion {
            edition: crate::CURRENT_EDITION,
            compatibility_profile_hash: "test-compatibility-profile".to_string(),
            version: "1.2.0".to_string(),
            tag: "v1.2.0".to_string(),
            source_hash: "h".to_string(),
            cellscript_version: "0.19.0".to_string(),
            dependencies: BTreeMap::new(),
            abi_index: None,
            schema_hash: None,
            license: None,
            released_at: None,
            status: RegistryEntryStatus::VerifiedBuild,
            yanked: true,
            yanked_at: Some("2026-06-01T00:00:00Z".to_string()),
            yanked_reason: Some("security advisory".to_string()),
            replaced_by: Some("1.2.1".to_string()),
            audit: None,
            compiler_requirement: format!(">={}", crate::VERSION),
        };

        let json = serde_json::to_string_pretty(&yanked).unwrap();
        let parsed: RegistryVersion = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.yanked_at.as_deref(), Some("2026-06-01T00:00:00Z"));
        assert_eq!(parsed.yanked_reason.as_deref(), Some("security advisory"));
        assert_eq!(parsed.replaced_by.as_deref(), Some("1.2.1"));

        // The optional yank fields are omitted from JSON when absent, so older
        // registry.json files without them still parse (backward compatible).
        let clean = RegistryVersion {
            edition: crate::CURRENT_EDITION,
            compatibility_profile_hash: "test-compatibility-profile".to_string(),
            yanked_at: None,
            yanked_reason: None,
            replaced_by: None,
            ..yanked
        };
        let clean_json = serde_json::to_string(&clean).unwrap();
        assert!(!clean_json.contains("yanked_at"));
        assert!(!clean_json.contains("yanked_reason"));
        assert!(!clean_json.contains("replaced_by"));
    }

    #[test]
    fn registry_resolution_policy_gates_unverified_and_quarantined_entries() {
        let index = RegistryIndex {
            schema_version: RegistryIndex::CURRENT_SCHEMA_VERSION,
            name: "amm".to_string(),
            namespace: "cellscript".to_string(),
            versions: vec![
                RegistryVersion {
                    edition: crate::CURRENT_EDITION,
                    compatibility_profile_hash: "test-compatibility-profile".to_string(),
                    version: "0.1.0".to_string(),
                    tag: "v0.1.0".to_string(),
                    source_hash: "hash-v010".to_string(),
                    cellscript_version: "0.20.0".to_string(),
                    dependencies: BTreeMap::new(),
                    abi_index: None,
                    schema_hash: None,
                    license: None,
                    released_at: None,
                    status: RegistryEntryStatus::VerifiedBuild,
                    yanked: false,
                    yanked_at: None,
                    yanked_reason: None,
                    replaced_by: None,
                    audit: None,
                    compiler_requirement: format!(">={}", crate::VERSION),
                },
                RegistryVersion {
                    edition: crate::CURRENT_EDITION,
                    compatibility_profile_hash: "test-compatibility-profile".to_string(),
                    version: "0.2.0".to_string(),
                    tag: "v0.2.0".to_string(),
                    source_hash: "hash-v020".to_string(),
                    cellscript_version: "0.20.0".to_string(),
                    dependencies: BTreeMap::new(),
                    abi_index: None,
                    schema_hash: None,
                    license: None,
                    released_at: None,
                    status: RegistryEntryStatus::SourcePublished,
                    yanked: false,
                    yanked_at: None,
                    yanked_reason: None,
                    replaced_by: None,
                    audit: None,
                    compiler_requirement: format!(">={}", crate::VERSION),
                },
                RegistryVersion {
                    edition: crate::CURRENT_EDITION,
                    compatibility_profile_hash: "test-compatibility-profile".to_string(),
                    version: "0.3.0".to_string(),
                    tag: "v0.3.0".to_string(),
                    source_hash: "hash-v030".to_string(),
                    cellscript_version: "0.20.0".to_string(),
                    dependencies: BTreeMap::new(),
                    abi_index: None,
                    schema_hash: None,
                    license: None,
                    released_at: None,
                    status: RegistryEntryStatus::Quarantined,
                    yanked: false,
                    yanked_at: None,
                    yanked_reason: None,
                    replaced_by: None,
                    audit: None,
                    compiler_requirement: format!(">={}", crate::VERSION),
                },
            ],
        };

        let default_selected = index
            .find_matching_version_for_resolution("*", RegistryResolutionPolicy::default())
            .expect("verified baseline should resolve");
        assert_eq!(default_selected.version, "0.1.0");

        let unverified_selected = index
            .find_matching_version_for_resolution("*", RegistryResolutionPolicy { allow_unverified: true, allow_quarantined: false })
            .expect("unverified direct install should resolve with explicit policy");
        assert_eq!(unverified_selected.version, "0.2.0");

        let quarantined_selected = index
            .find_matching_version_for_resolution("*", RegistryResolutionPolicy { allow_unverified: true, allow_quarantined: true })
            .expect("quarantined direct install should require explicit policy");
        assert_eq!(quarantined_selected.version, "0.3.0");
    }

    #[test]
    fn registry_index_rejects_missing_required_version_fields() {
        let complete = serde_json::json!({
            "schema_version": 1,
            "name": "amm",
            "namespace": "cellscript",
            "versions": [{
                "version": "1.0.0",
                "tag": "v1.0.0",
                "source_hash": "hash-v100",
                "cellscript_version": "0.20.0",
                "edition": "2027",
                "compatibility_profile_hash": "test-compatibility-profile",
                "dependencies": {},
                "status": "source_published",
                "yanked": false
            }]
        });

        for field in ["dependencies", "status", "yanked"] {
            let mut incomplete = complete.clone();
            incomplete["versions"][0].as_object_mut().unwrap().remove(field);
            let error = serde_json::from_value::<RegistryIndex>(incomplete).unwrap_err();
            assert!(error.to_string().contains(&format!("missing field `{field}`")));
        }
    }

    #[test]
    fn registry_index_rejects_unknown_schema() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("registry.json"),
            r#"{
              "schema_version": 2,
              "name": "amm",
              "namespace": "cellscript",
              "versions": [{
                "version": "1.0.0",
                "tag": "v1.0.0",
                "source_hash": "hash-v100",
                "cellscript_version": "0.23.0",
                "edition": "2027",
                "compatibility_profile_hash": "test-compatibility-profile",
                "dependencies": {},
                "status": "source_published",
                "yanked": false
              }]
            }"#,
        )
        .unwrap();

        let error = RegistryIndex::read_from_repo(dir.path()).unwrap_err();
        assert!(error.to_string().contains("current registry contract requires schema_version 1"));
    }

    #[test]
    fn discovery_entry_serialization_round_trip() {
        let entry = DiscoveryEntry {
            name: "amm".to_string(),
            namespace: "cellscript".to_string(),
            source: "https://github.com/cellscript/amm".to_string(),
        };

        let json = serde_json::to_string_pretty(&entry).unwrap();
        let parsed: DiscoveryEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.name, "amm");
        assert_eq!(parsed.namespace, "cellscript");
        assert_eq!(parsed.source, "https://github.com/cellscript/amm");
    }

    #[test]
    fn registry_index_serialization_round_trip() {
        let index = RegistryIndex {
            schema_version: RegistryIndex::CURRENT_SCHEMA_VERSION,
            name: "amm_pool".to_string(),
            namespace: "cellscript".to_string(),
            versions: vec![RegistryVersion {
                edition: crate::CURRENT_EDITION,
                compatibility_profile_hash: "test-compatibility-profile".to_string(),
                version: "1.2.0".to_string(),
                tag: "v1.2.0".to_string(),
                source_hash: "blake2b:0xabcd".to_string(),
                cellscript_version: "0.19.0".to_string(),
                dependencies: BTreeMap::from([(
                    "token".to_string(),
                    RegistryDependencyRef { namespace: "cellscript".to_string(), version: "0.3.0".to_string() },
                )]),
                abi_index: Some("blake2b:0xdef0".to_string()),
                schema_hash: Some("blake2b:0x9abc".to_string()),
                license: Some("MIT".to_string()),
                released_at: Some("2026-05-06T00:00:00Z".to_string()),
                status: RegistryEntryStatus::VerifiedBuild,
                yanked: false,
                yanked_at: None,
                yanked_reason: None,
                replaced_by: None,
                audit: Some(RegistryAuditInfo {
                    report_hash: Some("blake2b:0x5555".to_string()),
                    acceptance_gate: Some("passed".to_string()),
                }),
                compiler_requirement: format!(">={}", crate::VERSION),
            }],
        };

        let json = serde_json::to_string_pretty(&index).unwrap();
        let parsed: RegistryIndex = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.name, "amm_pool");
        assert_eq!(parsed.versions.len(), 1);
        assert_eq!(parsed.versions[0].version, "1.2.0");
        assert_eq!(parsed.versions[0].dependencies.len(), 1);
    }
}
