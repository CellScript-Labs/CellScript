//! HIGH-11: a HeaderDep syscall keeps its source, argument and width checks on
//! every path into and out of the syscall, and its result is read only after
//! the returned length was checked.
use super::*;
use cellscript_artifact_checker::{parse_elf, CheckerBudgets, CheckerRejectionCode, EdgeKind, ParsedElf};

const SOURCE: &str = "module header_dep_machine;\npub action run() -> u64 {\n    let header = ckb::header_dep(0);\n    let a = ckb::epoch_number_to_u64(header.epoch_number);\n    let b = ckb::block_number_to_u64(header.block_number);\n    return a + b;\n}\n";

fn fixture() -> Fixture {
    let compiled = compile(
        SOURCE,
        CompileOptions { target: Some("riscv64-elf".into()), target_profile: Some("ckb".into()), ..Default::default() },
    )
    .expect("the header-dep program compiles");
    Fixture::from_result(compiled)
}

fn parsed(fixture: &Fixture) -> ParsedElf {
    parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap()
}

fn word(elf: &ParsedElf, address: u64) -> u32 {
    elf.instructions.iter().find(|instruction| instruction.address == address).expect("decoded instruction").word
}

fn site(fixture: &Fixture, contract: &str) -> u64 {
    fixture.record.syscall_sites.iter().find(|site| site.contract == contract).expect(contract).address
}

/// The helper's first conditional branch around `site`: a check of the source
/// that leaves for an error instead of reaching the syscall.
fn first_check(fixture: &Fixture, site: u64) -> u64 {
    let elf = parsed(fixture);
    let owner = &fixture.record.blocks.iter().find(|block| block.range.contains(site)).expect("the syscall block").owner_entry;
    let owned = |address: u64| fixture.record.blocks.iter().any(|block| &block.owner_entry == owner && block.range.contains(address));
    elf.control_flow
        .iter()
        .find(|flow| word(&elf, flow.address) & 0x7f == 0x63 && owned(flow.address))
        .expect("the helper's first check")
        .address
}

/// The conditional branch `word` at `address`, to `target` instead.
fn redirected(word: u32, address: u64, target: u64) -> u32 {
    let immediate = (target as i64 - address as i64) as u32;
    (word & 0x01ff_f07f)
        | (((immediate >> 11) & 1) << 7)
        | (((immediate >> 1) & 15) << 8)
        | (((immediate >> 5) & 0x3f) << 25)
        | (((immediate >> 12) & 1) << 31)
}

fn addi(rd: u32, rs1: u32, immediate: i32) -> u32 {
    ((immediate as u32) << 20) | (rs1 << 15) | (rd << 7) | 0x13
}

/// Re-aim the conditional branch at `address` and keep the lowering record's
/// CFG consistent with it, as a bundle author controls both.
fn retarget(fixture: &mut Fixture, address: u64, target: u64) {
    let elf = parsed(fixture);
    let word = word(&elf, address);
    assert_eq!(word & 0x7f, 0x63, "a conditional branch at {address:#x}");
    let block = fixture.record.blocks.iter().find(|block| block.range.contains(address)).expect("branch block");
    // A conditional terminator is `branch` alone or the pair `branch; j`.
    let kind = if address + 4 == block.range.end { EdgeKind::ConditionalTaken } else { EdgeKind::ConditionalFallthrough };
    let origin = block.id.clone();
    let destination =
        fixture.record.blocks.iter().find(|block| block.range.contains(target)).expect("a block at the target").id.clone();
    fixture
        .record
        .edges
        .iter_mut()
        .find(|edge| edge.from == origin && edge.kind == kind)
        .expect("the branch's edge")
        .to
        .clone_from(&destination);
    let mut reachable = std::collections::BTreeSet::new();
    let mut pending = fixture.record.entries.iter().map(|entry| entry.entry_block.clone()).collect::<Vec<_>>();
    while let Some(id) = pending.pop() {
        if reachable.insert(id.clone()) {
            pending.extend(fixture.record.edges.iter().filter(|edge| edge.from == id).map(|edge| edge.to.clone()));
        }
    }
    for block in &mut fixture.record.blocks {
        block.reachable = reachable.contains(&block.id);
    }
    fixture.record.canonicalize();
    fixture.replace_machine_word(address, redirected(word, address, target));
}

#[test]
fn a_header_dep_syscall_keeps_its_checks_on_every_path() {
    let fixture = fixture();
    let scalar = site(&fixture, "ckb-header-dep-epoch-number-v1");
    let full = site(&fixture, "ckb-header-dep-block-number-v1");
    let elf = parsed(&fixture);
    for site in [scalar, full] {
        assert_eq!(word(&elf, site), 0x0000_0073, "the site is the syscall");
    }
    // The untouched helper is admitted.
    fixture.check().unwrap();

    let branches: [(&str, u64, u64, &str); 8] = [
        // The status branch over its handler, to the result.
        ("the scalar status branch", scalar + 4, scalar + 40, "the HeaderDep syscall status does not terminate with error 45"),
        ("the full status branch", full + 4, full + 28, "the HeaderDep syscall status does not terminate with error 45"),
        // The width check onto its handler, or a short read onto the result.
        ("the scalar width check", scalar + 28, scalar + 32, "the HeaderDep scalar exact-width check does not terminate with error 4"),
        ("the full width check", full + 24, full + 28, "the full HeaderDep exact-width or RawHeader field-offset contract changed"),
        // An earlier check of the source, into the syscall sequence.
        (
            "the scalar first check",
            first_check(&fixture, scalar),
            scalar - 40,
            "control flow enters the HeaderDep syscall sequence past its source check",
        ),
        (
            "the full first check",
            first_check(&fixture, full),
            full - 36,
            "control flow enters the HeaderDep syscall sequence past its source check",
        ),
        // The source check itself, into the syscall sequence it guards.
        (
            "the scalar source check",
            scalar - 44,
            scalar - 40,
            "control flow enters the HeaderDep syscall sequence past its source check",
        ),
        ("the full source check", full - 40, full - 36, "control flow enters the HeaderDep syscall sequence past its source check"),
    ];
    for (what, address, target, reason) in branches {
        let mut changed = fixture.clone();
        retarget(&mut changed, address, target);
        let error = check_bundle_values(
            &changed.artifact,
            &changed.metadata,
            &changed.record,
            &changed.source_map,
            &CheckerBudgets::default(),
        )
        .err()
        .unwrap_or_else(|| panic!("{what}, re-aimed from {address:#x} to {target:#x}, was admitted"));
        assert_eq!(error.code, CheckerRejectionCode::V2417SyscallContractInvalid, "{what}: {error}");
        assert!(error.message.contains(reason), "{what}, re-aimed to {target:#x}: {error}");
    }

    let arguments: [(&str, u64, u32, &str); 6] = [
        // The 8-byte buffer, its length pointer and the zero offset.
        ("the scalar buffer", scalar - 32, addi(10, 2, 8), "8-byte buffer contract changed"),
        ("the scalar length pointer", scalar - 28, addi(11, 2, 16), "8-byte buffer contract changed"),
        ("the scalar offset", scalar - 24, addi(12, 0, 4), "8-byte buffer contract changed"),
        // The 208-byte buffer, its length pointer and the zero offset.
        ("the full buffer", full - 28, addi(10, 2, 8), "208-byte buffer contract changed"),
        ("the full length pointer", full - 24, addi(11, 2, 8), "208-byte buffer contract changed"),
        ("the full offset", full - 20, addi(12, 0, 8), "208-byte buffer contract changed"),
    ];
    for (what, address, replacement, reason) in arguments {
        let mut changed = fixture.clone();
        assert_eq!(word(&elf, address) & 0x7f, 0x13, "an argument setup at {address:#x}");
        assert_ne!(word(&elf, address), replacement, "{what}: the replacement differs");
        changed.replace_machine_word(address, replacement);
        let error = check_bundle_values(
            &changed.artifact,
            &changed.metadata,
            &changed.record,
            &changed.source_map,
            &CheckerBudgets::default(),
        )
        .err()
        .unwrap_or_else(|| panic!("{what}, the setup at {address:#x}, was admitted"));
        assert_eq!(error.code, CheckerRejectionCode::V2417SyscallContractInvalid, "{what}: {error}");
        assert!(error.message.contains(reason), "{what}, the setup at {address:#x}: {error}");
    }
}
