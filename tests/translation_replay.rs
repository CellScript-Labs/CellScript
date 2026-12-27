//! External, pinned 69-entry comparison. The invocation is separate from CI
//! because it needs the 20 repositories and two native compiler binaries.
//! The local empty-witness probe is an execution control, not a receipt.
use ckb_testtool::{
    ckb_script::ScriptGroupType,
    ckb_types::{bytes::Bytes, core::TransactionBuilder, packed, prelude::*},
    context::Context,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{env, fs, path::Path};

#[path = "support/cost_measurement.rs"]
#[allow(dead_code)]
mod cost_measurement;
#[path = "support/cost_trace.rs"]
mod cost_trace;

fn probe(elf: &[u8], lock: bool) -> Value {
    let mut ctx = Context::new_with_deterministic_rng();
    let out = ctx.deploy_cell(Bytes::copy_from_slice(elf));
    let script = ctx.build_script(&out, Bytes::new()).unwrap();
    let mut input = packed::CellOutput::new_builder().capacity(100_000_000_000u64);
    let role = if lock {
        input = input.lock(script.clone());
        ScriptGroupType::Lock
    } else {
        input = input.type_(Some(script.clone()).pack());
        ScriptGroupType::Type
    };
    let point = packed::OutPoint::new([17u8; 32].pack(), 0);
    ctx.create_cell_with_out_point(point.clone(), input.build(), Bytes::new());
    let tx = TransactionBuilder::default()
        .input(packed::CellInput::new(point, 0))
        .cell_dep(packed::CellDep::new_builder().out_point(out).build())
        .witness(Bytes::new().pack())
        .build();
    let trace = cost_trace::measure(&ctx, &tx, &script, role, 10_000_000);
    assert_eq!(trace.status, "measured", "{:?}", trace.unavailable_reason);
    assert_eq!(trace.authoritative_cycles, trace.stepped_cycles);
    assert_eq!(trace.vms[0].program_sha256, hex::encode(Sha256::digest(elf)));
    json!({"tx":hex::encode(Sha256::digest(tx.data().as_slice())),"group_cycles":trace.authoritative_cycles.unwrap(),
        "exit":trace.exit_code.unwrap(),"stack":trace.vms.iter().map(|vm|vm.observed_stack_bytes).collect::<Vec<_>>(),
        "guest_pages":trace.vms.iter().map(|vm|vm.touched_guest_page_bytes).collect::<Vec<_>>()})
}

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
#[ignore = "requires two full pinned Grand Translation replays at the same paths"]
fn pinned_translations_match_all_artifacts_builders_and_vm_probes() {
    let baseline = env::var_os("CELLSCRIPT_TRANSLATION_BASE").unwrap();
    let candidate = env::var_os("CELLSCRIPT_TRANSLATION_CANDIDATE").unwrap();
    let projects: Vec<Value> = serde_json::from_str(include_str!("support/translation/translations.json")).unwrap();
    let mut results = Vec::new();
    assert_eq!(projects.len(), 20);
    assert_ne!(baseline, candidate);
    for pin in projects {
        let project = pin["project"].as_str().unwrap();
        let [left, right] = [&baseline, &candidate].map(|root| Path::new(root).join(project));
        let a = read(&left.join("result.json"));
        let b = read(&right.join("result.json"));
        assert_eq!(a["locks"], b["locks"], "{project}");
        let rows = a["rows"].as_array().unwrap();
        assert_eq!(rows.len(), pin["entries"].as_u64().unwrap() as usize * 2);
        assert_eq!(a["rows"], b["rows"], "ABI, effect, builder or frame mismatch for {project}");
        let mut seen = std::collections::BTreeSet::new();
        for pair in rows.chunks_exact(2) {
            let entry = pair[0]["entry"].as_str().unwrap();
            assert!(seen.insert(entry));
            let mut bytes = None;
            for (row, mode) in pair.iter().zip(["compiled", "independent"]) {
                assert_eq!(row["entry"], entry);
                assert_eq!(row["source"], pin["source"]);
                assert_eq!(row["driver"], pin["driver"]);
                assert_eq!(row["mode"], mode);
                assert_eq!(row["tests"][1], 0);
                let (old, new) = (left.join(entry), right.join(entry));
                let same = |name: &str| {
                    let before = fs::read(old.join(name)).unwrap();
                    let after = fs::read(new.join(name)).unwrap();
                    assert!(before == after, "{project}/{entry}/{name} bytes differ");
                    before
                };
                let elf = same(&format!("{mode}.elf"));
                assert_eq!(hex::encode(Sha256::digest(&elf)), row["elf"]);
                same(&format!("{mode}.elf.meta.json"));
                same(&format!("{mode}/cellscript-builder-manifest.json"));
                if let Some(first) = bytes.replace(elf) {
                    assert!(first == *bytes.as_ref().unwrap());
                }
            }
            let elf = bytes.unwrap();
            let lock = pair[1]["kind"] == "lock";
            let before = probe(&elf, lock);
            let after = probe(&fs::read(right.join(entry).join("independent.elf")).unwrap(), lock);
            assert_eq!(before, after, "{project}/{entry}");
            results.push(json!({"project":project,"entry":entry,"elf":pair[1]["elf"],"outcome":before,
                "frames":pair[1]["frames"],"contract":pair[1]["contract"],"abi":pair[1]["abi"],"tests":pair[1]["tests"]}));
        }
    }
    assert_eq!(results.len(), 69);
    fs::write(Path::new(&candidate).join("vm.json"), serde_json::to_vec_pretty(&results).unwrap()).unwrap();
}
