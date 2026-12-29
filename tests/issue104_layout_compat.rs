//! Compare ordinary-source machine output with the frozen 0.35 baseline.
//! Baseline recording is an explicit local operation, not automatic approval.
use cellscript::{compile_with_executable_surface_policy, CompileOptions, CompilerDiagnostics, ExecutableSurfacePolicy};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::PathBuf};

// Aligned Cell data uses word loads and stores. Keep the original 0.35
// observations in the fixture and pin the affected executable identities here.
const ALIGNED_CELL_DATA_LAYOUTS: [(&str, usize, &str); 8] = [
    ("document_cache_scalar_forwarding/default", 3152, "e0d79ef06aa1f2d4aab875cf730d3da1b10dda089d50deaba95ab3f3138751ef"),
    ("document_cache_scalar_forwarding/unoptimized", 3160, "d3f576b03026d480c2797ea2914e4e9fa8ae8d6a96cc568faf6b58b02d78f129"),
    ("document_product_sum_relation/default", 4640, "f1d1207f521ba8aa1c4f3749462bd423e174401596c2c4a34d55d06a869b6207"),
    ("document_product_sum_relation/unoptimized", 4648, "a0efd6e3738aa2190bb05db3eacb2396ac751a57e1c6eb391d8fafc64c2a1ee1"),
    ("nested_migration/default", 20208, "114381a4da03b9771b2b14dca44d9f4891c419c4c62de8a5d5cff7bb1778dc94"),
    ("nested_migration/unoptimized", 20448, "fd24ed8252b15d4de524addb2ee487ea43d21d994992e683d39a456bf5c0559e"),
    ("typed_cell_predicate/default", 1768, "70e998fc13b84d941a1cc6c54903f7691b592b853ab654ddde3826706f77a122"),
    ("typed_cell_predicate/unoptimized", 1776, "f0074e756b46b4aad6351787b3b985ea43056609eb7676959e31b610f28c63a1"),
];

// Capturing the syscall index in a3 before address setup changes instruction
// order, while preserving these layouts and ELF sizes. Keep the earlier
// alignment observations above and pin this separate backend correction here.
const DYNAMIC_SYSCALL_INDEX_HASHES: [(&str, &str); 2] = [
    ("nested_migration/default", "c3b15d33e262bc276545146f206d4d4e7ff4f8cfbdd968dbf7db518d80ed5bf3"),
    ("nested_migration/unoptimized", "d5d5e0fab82c3da4e245edfce1bdd133ee43d1be06ec74d295132e15f7711599"),
];

// Preserve the frozen 0.35 observations and the alignment/index corrections
// above. These are the admitted artifacts after the 0.36 helper lowering
// changes, including the two affected diagnostic builds. The standard
// product-sum fixture includes the inlined destinationless relation check.
const HELPER_CALL_LAYOUTS: [(&str, usize, &str); 8] = [
    ("document_cache_scalar_forwarding/default", 3024, "21fcbcca17b998940826e20eb1dd68e7755862ef8f61fce41ef579c38e08357c"),
    ("document_cache_scalar_forwarding/unoptimized", 3192, "1d9efab5f39b101041a82986913ed6497c42a324f96d7db6d9beb2e62635039a"),
    ("document_product_sum_relation/default", 4336, "149f9e5d5d04cbdaa4ebd11060aa8f9089227aed5920147d1823cadfc68523d4"),
    ("document_product_sum_relation/unoptimized", 4680, "3f0c8083c1bace52741553250b9c04559620e723882bf2543d848fb6832b2fe1"),
    ("scalar_cfg/default", 1704, "aa47f06c552e54860d9c0ecf5dd251fccfc132d1435e9c82e4597e97cc27b5c3"),
    ("typed_cell_predicate/default", 1624, "61babbb7b239d6f5cd67c70ce65cfa4311951c66fcee0167dbabe37e2c861e3a"),
    ("typed_cell_predicate/unoptimized", 1808, "e49132e713ee69d0de678e35e46fb60e9359369f7a1ff721ef694313101538f8"),
    ("wide_record_return/default", 4776, "db2e205beb79e2961cc4eef3ed049d9c2e7c34227ffc5bf3781d590e94336683"),
];

// Materializing checked u128 literals as register limbs changes both profiles.
const WIDE_LITERAL_LAYOUTS: [(&str, usize, &str); 2] = [
    ("document_product_sum_relation/default", 4152, "4406c49e208287d897b9d862fe0089334224026328213700a6757acc1039ab5e"),
    ("document_product_sum_relation/unoptimized", 4496, "26393bc5966d05bf2d0ef61f05e166ba56ee3d640dc2a23a409f0d6068b24e17"),
];

// Owned wide locals use aligned limb loads and keep live operands in
// registers across constant and owned right operands in both profiles.
const OWNED_WIDE_LAYOUTS: [(&str, usize, &str); 4] = [
    ("document_product_sum_relation/default", 4136, "413285c99b419e8ca160a0beab332152da07cb54749cf96f1252dd4c0b78949b"),
    ("document_product_sum_relation/unoptimized", 4480, "0986ad278341ce8fb89c73ad20c18473f1c38b180c8caba183e595337be1070d"),
    ("wide_record_return/default", 3816, "f5d3ac8cf834369239e94f20c64c1720e38b3bb1bca2e44e4b2752b7a4f9a136"),
    ("wide_record_return/unoptimized", 4272, "c116be1fd012a0fc081fec6120891b5b034d964457a4dfb98805f3dbece9b859"),
];

const WITNESS_WIDE_LAYOUTS: [(&str, usize, &str); 3] = [
    ("document_product_sum_relation/default", 3568, "8b3fef093190c7ba0ff5ed6aaa438f1577934cd7829f519586eddc20fa09c61c"),
    ("wide_record_return/default", 2080, "36af9cadc50b2b297e7e7c8f0845f737ae6a4628b780b71a0b696507ca4a3cb4"),
    ("wide_record_return/unoptimized", 3872, "3f4775ac1818b4f317e4747b4cb3365a4b48ef87ce47f3dac350be83b250e2fc"),
];

const WIDE_COMPARE_LAYOUTS: [(&str, usize, &str); 4] = [
    ("document_product_sum_relation/default", 3528, "998d6e2594e64a45d1390aa05c03e53f37b2d540ffa9cb84cee4f0b92c3bfd0c"),
    ("document_product_sum_relation/unoptimized", 4440, "d2baf063ee4019c0bcb9041fb042fddf69e895c4c7e429adfa4b2114c9ccc0e9"),
    ("wide_record_return/default", 2032, "eaa6da66c2856dd299ebc0ac25c38be7b277ff82fe8010d4f0e415ec89367a83"),
    ("wide_record_return/unoptimized", 3824, "4b01ddf517eddf2e9a23b144c3acc76f00a6ab6757278d6fe1158b7a09d2ac95"),
];

// The optimized caller projects the returned record's fields directly and
// drops the unused pack. Keep the frozen and unoptimized observations intact.
const PROJECTED_WIDE_RECORD_LAYOUT: (&str, usize, &str) =
    ("wide_record_return/default", 1944, "73e1539a1aafeea7662979913a3ec88eacc86519d962779b2bfea852dd12ed91");

// Follow unused storage dependencies after removing the record pack.
const PRUNED_RECORD_STORAGE_LAYOUT: (&str, usize, &str) =
    ("wide_record_return/default", 1896, "23aafe6a02a0e2693f7c3c25a21134d93ffb2d765c604ec62d218c6375ff0c76");

const COMPACT_WIDE_AND_NESTED_LAYOUTS: [(&str, usize, &str); 4] = [
    ("document_product_sum_relation/default", 3312, "b20074b60270b11f4e0b22fcf90821fb0106e80aa7f23d8d588a034d136869dc"),
    ("document_product_sum_relation/unoptimized", 4216, "5b7613e83b8e1d3ec3733487e1f21a98d1c9b367c10be0afeaa1a95f1773cc8d"),
    ("nested_migration/default", 20184, "4228aba591c5bf2a13f6d3c12a9ca2406c92cb65cfa9567994c6c63569fb142f"),
    ("nested_migration/unoptimized", 20424, "03febb6afca521f83184db1fc2600b06687b646e14aa73207d65d9ea2ad69081"),
];

// Compact scalar frames change slot offsets in both profiles.
const COMPACT_SCALAR_FRAME_HASHES: [(&str, &str); 2] = [
    ("scalar_cfg/default", "b32de22ec73df255ed3d69ac92f8ab69f2da2ed15b5b62a87c473555d9ed53bd"),
    ("scalar_cfg/unoptimized", "25066d747bf1f3fc1102ca331cd4099ac63230647fd6b47c3ed7ff596ed58bd4"),
];

// Removing unused type descriptors changes the read-only data extent.
// Keep the previous layouts above and check the exact reduction per profile.
const REMOVED_TYPE_DESCRIPTORS: [(&str, u64, &str); 9] = [
    ("document_cache_scalar_forwarding/default", 24, "06a66fc73c27470a70868582b2b67a2ed5aef9b149630a56d981e990f068bb84"),
    ("document_cache_scalar_forwarding/unoptimized", 24, "833f9667346d4a5a775b9ede20139bf94f2e72d3832e2bbc80fb574bb7467e55"),
    ("document_product_sum_relation/default", 24, "ef50808022c8cde59cf05d33dece102b36a0acd733fdd5e2a5e92aae43013e03"),
    ("document_product_sum_relation/unoptimized", 24, "7f6620689d949cd61f11f80deaaaa2c76c626c0f970f445f636c353d2536f5f2"),
    ("nested_migration/default", 80, "a84a24793a55a584c9b887168f5e72373ff2d74cad3ff47fdf561ad5bf5de8f8"),
    ("nested_migration/unoptimized", 80, "04187367b8c9d7559bcafd689fe81d50a44d8eda2d82843c2c6e1100cec95193"),
    ("typed_cell_predicate/default", 32, "bca03052f9acbf4a4b5e34da58ec22bd99a1b465474df50686a8e731c288de2c"),
    ("typed_cell_predicate/unoptimized", 32, "1f55c55206734f406f02588462d2a71228493df484685937d0b755057cde7dcd"),
    ("wide_record_return/unoptimized", 40, "d6bed3c96f6548b2708f3a68f301cbaeba0b89a3d6412fe6ac69e039c79b56fb"),
];

// Dropping unused scratch changes prologues and epilogues. Only the cache
// forwarding diagnostic profile crosses the signed immediate boundary.
const COMPACT_RUNTIME_TAILS: [(&str, u64, &str); 9] = [
    // Optimized Boolean forwarding shares the short-circuit return slot.
    ("typed_cell_predicate/default", 40, "a348a655331a2f6d19d07d6b771442e4cc09eae75c52b2996245c1e2ae3e3ea9"),
    ("document_cache_scalar_forwarding/unoptimized", 72, "f217c68cc31367dde089990508ab083b29ca0b02ee0142c9eee79cd176bf8738"),
    ("document_product_sum_relation/unoptimized", 0, "fbc9417f76ec96afdc8edb87d33d7de385a86c53749b69e10432d115e36ba579"),
    ("nested_migration/default", 0, "d0aafe56574ff5372e1d5d7d6daaec1fbf8cd8bb527dddd08dd7bbf2bc76f316"),
    ("nested_migration/unoptimized", 0, "aa301db7ea2830d62bbf48b69099c19d28dfb36f5b0aeec630f36bbcc3330135"),
    ("scalar_cfg/unoptimized", 0, "66f9ddc2504ec823b2a425b8bc4eaa802a39f53c6ce31cb811e15ca05ada58e8"),
    ("typed_cell_predicate/unoptimized", 0, "ab7069c0f762e08f618911df6fc6eea90e7b5654ad75905f2ff33e86ba8029d6"),
    ("wide_record_return/default", 0, "64eeb190e89eb586ea1626b6d0041bd7dfab7979b983e144cd63f205b9e47266"),
    ("wide_record_return/unoptimized", 0, "f96aa8d75f9a39c2d6b0b7827cee5621996986359dae12ff6443110e275fb31b"),
];

// The v17 runs agree on checker admission and reduce four ordinary ELF images.
// Pin each delta against the preceding observation, including unoptimized code.
const V17_LAYOUT_REDUCTIONS: [(&str, u64, &str); 4] = [
    ("document_cache_scalar_forwarding/default", 288, "64ea3952a53c45e2f0fce50040c33c52d483a052e01f8db8b469c9fd4d02aa08"),
    ("document_cache_scalar_forwarding/unoptimized", 288, "84e59b48d5e4ff4dfbecc22c7ee2f2464357758662332ee1fd31fa3864b95dcb"),
    ("document_product_sum_relation/unoptimized", 568, "421d531e6ecfb2806785332ef58b104e8e8aceedbf637c63d15b1b387072db94"),
    ("wide_record_return/unoptimized", 1520, "1e6d9e125fc0a0be95dec7c02bd41b2d400ef4917d29940d86be3690b8613bcb"),
];

fn embedded_wide_source() -> &'static str {
    let test = include_str!("value_return_abi.rs");
    test.split_once("r#\"module wide_arguments").unwrap().1.split_once("\"#;").map(|(body, _)| body).unwrap()
}

// Keep the historical baseline intact. Restrict the executable segment to
// text. These layouts retain the same byte counts and checker outcomes.
const CHECKED_RUNTIME_LAYOUTS: [(&str, &str); 12] = [
    ("document_cache_scalar_forwarding/default", "57f72bde3a8ce0c269998f68c23b7174865ba968739eea3645084b3d26253a0d"),
    ("document_cache_scalar_forwarding/unoptimized", "eec1dbc9adf049df0dfb3c3db79b7c081438ebdbc055f3fefecf82dbedb6a741"),
    ("document_product_sum_relation/default", "7d1a2dfa8da2cc9bdc7e267a60de182f6eb17631eeb2b49dd35c4ad0200182b9"),
    ("document_product_sum_relation/unoptimized", "f67b20faffc12d5bb25cdfe434d0d56fa22924f40541f93c3b42b36ed291f183"),
    ("nested_migration/default", "db9c816d44cf49febf065ed2ea4dcd2a11395c6db0d0d7b37be5b817950431fd"),
    ("nested_migration/unoptimized", "c88ff362889ebd48bafa02abb847d194d85eac36e513ac192e3b5a4e5ff43d5a"),
    ("scalar_cfg/default", "3fb33f9f2c98281b50292e74a78c5fe0b47cc0f80ceff3567bc4ba87c8ed0e3a"),
    ("scalar_cfg/unoptimized", "722d3e1fa53950ef1e1ccd1ae44ea1a2644882ffed1ed1c3f7ea3054dcfd0307"),
    ("typed_cell_predicate/default", "5f479e1f8fb6802bef86da745c44df8cb691001d5164d6c3b7de18dc0e3e8be3"),
    ("typed_cell_predicate/unoptimized", "211a15bea05147d832f63ee49e66e6e715776e55e1d8e01fcb0c7fc26f4aa92e"),
    ("wide_record_return/default", "2683b9f95aef9fddef7ed67e320a5ead096cb78a40ed4caafec3aef831714571"),
    ("wide_record_return/unoptimized", "ab2b02155b4eb692544f26dca7f8f13cfd5caac9ec4c3ce19cb271ea792e1270"),
];

#[test]
fn ordinary_source_layout_matches_frozen_baseline() {
    let wide = format!("module wide_arguments{}", embedded_wide_source());
    let scalar = "module slot_compat;\npub fn choose(a: u64, b: u64, flag: bool) -> u64 { if flag { return a + b; } return a; }\npub action verify(witness a: u64, witness b: u64, witness flag: bool, witness expected: u64) {  require choose(a, b, flag) == expected; }";
    let cases = [
        ("typed_cell_predicate", include_str!("../examples/language/ckb/typed_cell_predicate.cell")),
        ("document_product_sum_relation", include_str!("fixtures/document_product_sum_relation.cell")),
        ("document_cache_scalar_forwarding", include_str!("fixtures/document_cache_scalar_forwarding.cell")),
        ("nested_migration", include_str!("../examples/language/batches/nested_migration.cell")),
        ("wide_record_return", wide.as_str()),
        ("scalar_cfg", scalar),
    ];
    let mut observations = BTreeMap::new();
    let mut compiled_count = 0;
    for (name, source) in cases {
        for (profile, diagnostics) in
            [("default", CompilerDiagnostics::default()), ("unoptimized", CompilerDiagnostics::without_optimizations())]
        {
            let result = compile_with_executable_surface_policy(
                source,
                CompileOptions { target: Some("riscv64-elf".into()), diagnostics, ..Default::default() },
                ExecutableSurfacePolicy::DenyFailClosed,
            );
            let observation = match result {
                Ok(compiled) => {
                    compiled_count += 1;
                    let checked = cellscript_artifact_checker::check_bundle_values(
                        &compiled.artifact_bytes,
                        &serde_json::to_value(&compiled.metadata).unwrap(),
                        compiled.verified_lowering_record.as_ref().unwrap(),
                        compiled.source_artifact_map.as_ref().unwrap(),
                        &Default::default(),
                    );
                    json!({
                        "status":"compiled", "elf_bytes":compiled.artifact_bytes.len(),
                        "elf_sha256":hex::encode(Sha256::digest(&compiled.artifact_bytes)),
                        "checker":match checked { Ok(_) => "accepted".to_owned(), Err(error) => format!("{error}") },
                    })
                }
                Err(error) => json!({"status":"rejected", "code":error.code, "message":error.message}),
            };
            observations.insert(format!("{name}/{profile}"), observation);
        }
    }
    assert!(compiled_count >= 8, "snapshot must include actual admitted compilation paths");
    let actual = json!({
        "schema":"cellscript-layout-compatibility-v1", "baseline_commit":"c31e31754ac455ea3f071d21efd1ea05af4ec378",
        "scope":"finite ordinary-source ELF and independent-checker compatibility; not VM execution or whole-language equivalence",
        "cases":observations,
    });
    if let Some(path) = std::env::var_os("CELLSCRIPT_RECORD_LAYOUT_BASELINE") {
        std::fs::write(PathBuf::from(path), serde_json::to_vec_pretty(&actual).unwrap()).unwrap();
        return;
    }
    let mut expected: Value = serde_json::from_str(include_str!("fixtures/layout_compatibility_baseline.json")).unwrap();
    let cases = expected["cases"].as_object_mut().unwrap();
    for (name, bytes, sha256) in ALIGNED_CELL_DATA_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        assert!(u64::try_from(bytes).unwrap() < entry["elf_bytes"].as_u64().unwrap(), "aligned field copy should reduce {name}");
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, sha256) in DYNAMIC_SYSCALL_INDEX_HASHES {
        cases.get_mut(name).unwrap()["elf_sha256"] = json!(sha256);
    }
    for (name, bytes, sha256) in HELPER_CALL_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, bytes, sha256) in WIDE_LITERAL_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        assert!(u64::try_from(bytes).unwrap() < entry["elf_bytes"].as_u64().unwrap(), "literal limbs should reduce {name}");
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, bytes, sha256) in OWNED_WIDE_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        assert!(u64::try_from(bytes).unwrap() < entry["elf_bytes"].as_u64().unwrap(), "aligned wide limbs should reduce {name}");
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, bytes, sha256) in WITNESS_WIDE_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        assert!(u64::try_from(bytes).unwrap() < entry["elf_bytes"].as_u64().unwrap(), "decoded witness limbs should reduce {name}");
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, bytes, sha256) in WIDE_COMPARE_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        assert!(
            u64::try_from(bytes).unwrap() < entry["elf_bytes"].as_u64().unwrap(),
            "straight-line wide comparisons should reduce {name}"
        );
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, bytes, sha256) in [PROJECTED_WIDE_RECORD_LAYOUT, PRUNED_RECORD_STORAGE_LAYOUT] {
        let entry = cases.get_mut(name).unwrap();
        assert!(u64::try_from(bytes).unwrap() < entry["elf_bytes"].as_u64().unwrap());
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, bytes, sha256) in COMPACT_WIDE_AND_NESTED_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        assert!(u64::try_from(bytes).unwrap() < entry["elf_bytes"].as_u64().unwrap());
        entry["elf_bytes"] = json!(bytes);
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, sha256) in COMPACT_SCALAR_FRAME_HASHES {
        cases.get_mut(name).unwrap()["elf_sha256"] = json!(sha256);
    }
    for (name, removed_bytes, sha256) in REMOVED_TYPE_DESCRIPTORS.into_iter().chain(COMPACT_RUNTIME_TAILS).chain(V17_LAYOUT_REDUCTIONS)
    {
        let entry = cases.get_mut(name).unwrap();
        let previous = entry["elf_bytes"].as_u64().unwrap();
        entry["elf_bytes"] = json!(previous.checked_sub(removed_bytes).unwrap());
        entry["elf_sha256"] = json!(sha256);
    }
    for (name, sha256) in CHECKED_RUNTIME_LAYOUTS {
        let entry = cases.get_mut(name).unwrap();
        entry["elf_sha256"] = json!(sha256);
    }
    assert_eq!(actual, expected, "ordinary layout diverged from the recorded ELF or checker expectations");
}
