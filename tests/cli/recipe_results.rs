//! Combine a native typed result and an independently derived creation ID
//! in one candidate. These controls cover artifact and role admission.
use cellscript::protocol_bundle::{
    composition::Verdict,
    recipe::{Recipe, RecipeResultContract, RecipeResultRequirement, RecipeRole},
    ProtocolBundleInput, ProtocolBundleVerifier, ProtocolPhysicalRoleRef,
};
use ckb_testtool::ckb_types::{bytes::Bytes, packed, prelude::*};
use serde_json::json;
use std::{collections::BTreeMap, path::Path, process::Command};

pub(super) fn build_creation_reader(root: &Path, anchor: u32) -> String {
    std::fs::write(
        root.join("reader.cell"),
        format!(
            r#"
module example::reader;
pub action accept() {{
    let expected = Hash::from_bytes(ckb::cell_type_args32(source::output({anchor})));
    require ckb::cell_type_hash(source::output(1)) == expected;
}}
"#
        ),
    )
    .unwrap();
    for args in [
        &[
            "reader.cell",
            "--target",
            "riscv64-elf",
            "--target-profile",
            "ckb",
            "--artifact-assurance",
            "independent",
            "-o",
            "reader.elf",
        ][..],
        &[
            "gen-builder",
            "--metadata",
            "reader.elf.meta.json",
            "--target",
            "typescript",
            "--action",
            "accept",
            "--output",
            "builder",
            "--json",
        ],
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_cellc")).current_dir(root).args(args).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    }
    hex::encode(cellscript::ckb_blake2b256(&std::fs::read(root.join("reader.elf")).unwrap()))
}

pub(super) fn check_mixed_recipe_results(
    root: &Path,
    recipe: &Recipe,
    native: &ProtocolBundleInput,
    approvals: &BTreeMap<String, RecipeResultRequirement>,
) {
    let code = build_creation_reader(root, 2);
    let mut input = native.clone();
    let network = &native.network;
    // The original fixture spends (0x44..44, 0) at since 0. Output
    // zero already carries the native result. The identifier uses one.
    let first = packed::CellInput::new_builder().since(0u64).previous_output(packed::OutPoint::new([0x44; 32].pack(), 0)).build();
    let mut preimage = first.as_slice().to_vec();
    preimage.extend_from_slice(&1u64.to_le_bytes());
    let hash = cellscript::ckb_blake2b256(&preimage);
    let identifier = format!("0x{}", hex::encode(&hash[..20]));
    let producer = packed::Script::new_builder()
        .code_hash([0x88; 32].pack())
        .hash_type(2u8)
        .args(Bytes::copy_from_slice(&hash[..20]).pack())
        .build();
    let script = json!({"hash_type":"data1","code_hash":format!("0x{}","8".repeat(64)),"args":identifier});
    let reader = json!({
        "hash_type":"data2","code_hash":format!("0x{code}"),
        "args":format!("0x{}", hex::encode(producer.calc_script_hash().as_slice()))
    });
    let dep = |digit: &str| json!({"dep_type":"code", "out_point":{"tx_hash":format!("0x{}",digit.repeat(64)),"index":1}});
    input.artifacts.push(
        serde_json::from_value(json!({
            "id":"reader","package_coordinate":"example/reader@1.0.0",
            "lock_node_id":"reader@1.0.0|path:reader|env=default|features=default",
            "entry":{"kind":"action","name":"accept"},"script_role":"type",
            "files":{"artifact":"reader.elf","metadata":"reader.elf.meta.json","source_map":"reader.elf.sourcemap.json",
                "lowering_record":"reader.elf.lowering.json","builder_manifest":"builder/cellscript-builder-manifest.json"},
            "deployment":{"network":network,"artifact_hash":code,"script":reader,"code_cell_dep":dep("a")}
        }))
        .unwrap(),
    );
    for (digit, ty) in [("6", &script), ("7", &reader)] {
        let mut output = native.transaction.outputs[0].clone();
        output.cell_commitment = format!("0x{}", digit.repeat(64));
        output.capacity = 16_000_000_000;
        output.r#type = Some(serde_json::from_value(ty.clone()).unwrap());
        output.data = Some("0x".into());
        input.transaction.outputs.push(output);
    }
    input.transaction.inputs[0].capacity = 140_000_000_000;
    for digit in ["a", "b"] {
        input.transaction.cell_deps.push(serde_json::from_value(dep(digit)).unwrap());
    }
    input.cell_deps.push(
        serde_json::from_value(json!({
            "artifact":"reader","name":"reader-code","index":3,"cell_dep":dep("a")
        }))
        .unwrap(),
    );
    for (name, index, ownership, expected) in [("read", 1, "shared-read", &script), ("anchor", 2, "exclusive", &reader)] {
        input.roles.push(
            serde_json::from_value(json!({
                "artifact":"reader","name":name,"location":"output","index":index,"ownership":ownership,"expected_type":expected
            }))
            .unwrap(),
        );
    }
    let mut recipe = recipe.clone();
    recipe.roots.push("creation".into());
    recipe.actions.insert(
        "creation".into(),
        serde_json::from_value(json!({
            "outputs":["producer","anchor"],
            "entry":{"location":"output","port":"anchor","entry":{"kind":"action","name":"accept"},
                "script_role":"type","script":reader}
        }))
        .unwrap(),
    );
    let plan = recipe.plan().unwrap();
    let mut verifier = ProtocolBundleVerifier::default();
    let baseline = verifier.analyze_roles(&input, root, &BTreeMap::new()).unwrap();
    let handle = baseline.bundle.bundle.artifacts.iter().find(|a| a.id == "reader").unwrap().exact_handle_hash.clone().unwrap();
    let mut requirements = approvals.clone();
    requirements.insert(
        "identifier".into(),
        RecipeResultRequirement {
            reader_action: "creation".into(),
            reader: ProtocolPhysicalRoleRef { artifact: "reader".into(), claim: "read".into() },
            reader_handle_hash: handle,
            contract: RecipeResultContract::DerivedTypeId {
                output: RecipeRole::new("creation", "producer"),
                producer: Box::new(
                    serde_json::from_value(json!({
                        "network":network,"artifact_hash":"8".repeat(64),"script":script,"code_cell_dep":dep("b")
                    }))
                    .unwrap(),
                ),
            },
        },
    );
    let approved = plan.check_results(&mut verifier, &input, root, &requirements).unwrap();
    assert_eq!(approved.produced.len(), 1);
    assert_eq!(approved.produced["record"].index, 0);
    assert_eq!(approved.produced["record"].reader.role.artifact, "order");
    assert_eq!(approved.derived_type_ids["identifier"].identifier, identifier);
    assert_eq!(approved.verdict, Verdict::Unknown);
    assert!(approved.unknown.iter().all(|issue| issue.code == "RC302"));
    assert!(approved.require_compatible().is_err());
    // Changing the opaque producer's data grants no new interpretation.
    // The two mandatory relations concern different physical observations.
    let mut unrelated = input.clone();
    unrelated.transaction.outputs[1].data = Some("0x1122".into());
    let other = plan.check_results(&mut verifier, &unrelated, root, &requirements).unwrap();
    assert_eq!(other.produced, approved.produced);
    assert_eq!(other.verdict, Verdict::Unknown);
    for case in ["stale", "opaque", "missing", "substitute", "unknown"] {
        let mut changed = input.clone();
        match case {
            "stale" => changed.transaction.outputs[0].data = Some("0x0200000000000000".into()),
            "opaque" => changed.closed_roles.clear(),
            "missing" => changed.transaction.inputs[0].since = None,
            "substitute" => changed.transaction.cell_deps[4].out_point.index = 3,
            _ => changed.transaction.outputs[0].data = None,
        }
        assert!(plan.check_results(&mut verifier, &changed, root, &requirements).is_err(), "{case}");
    }
}
