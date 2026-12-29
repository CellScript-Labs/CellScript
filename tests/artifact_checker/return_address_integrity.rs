//! CRIT-08 and HIGH-10 at the artifact level: `ra` is written only by calls and
//! by restores that read a slot saved on every path, control enters a block and
//! a function only at their first instruction, and read-only data is never
//! mapped executable.
use super::*;
use cellscript_artifact_checker::{check_bundle_values, parse_elf, CheckerBudgets, CheckerRejectionCode, EdgeKind, ParsedElf};

const PF_X: u32 = 1;
const PF_R: u32 = 4;
const NOP: u32 = 0x0000_0013;
const RET: u32 = 0x0000_8067;

const INTEGRITY_SOURCE: &str = "module integrity;\npub action run(witness probe: bool) -> u64 {\n    let h = Hash::zero();\n    require h == h;\n    if probe { return 1; }\n    return 7;\n}\n";

fn parsed(fixture: &Fixture) -> ParsedElf {
    parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap()
}

/// Why the checker rejects `fixture`: `what` names the change under test.
fn rejection(fixture: &Fixture, what: &str) -> cellscript_artifact_checker::CheckerError {
    check_bundle_values(&fixture.artifact, &fixture.metadata, &fixture.record, &fixture.source_map, &CheckerBudgets::default())
        .err()
        .unwrap_or_else(|| panic!("the checker admitted {what}"))
}

fn rejected(fixture: &Fixture, code: CheckerRejectionCode, reason: &str, what: &str) {
    let error = rejection(fixture, what);
    assert_eq!(error.code, code, "{what}: {error}");
    assert!(error.message.contains(reason), "{what}: expected {reason:?} in: {error}");
}

/// Why the ELF reader rejects `fixture`'s image.
fn unreadable(fixture: &Fixture, reason: &str) {
    let error = parse_elf(&fixture.artifact, CheckerBudgets::default().instructions)
        .err()
        .unwrap_or_else(|| panic!("the ELF reader admitted {reason}"));
    assert!(error.message.contains(reason), "expected {reason:?} in: {error}");
}

fn addi(rd: u32, rs1: u32, immediate: i32) -> u32 {
    ((immediate as u32) << 20) | (rs1 << 15) | (rd << 7) | 0x13
}

/// `ld rd, offset(base)`.
fn load_double(rd: u32, base: u32, offset: i32) -> u32 {
    ((offset as u32) << 20) | (base << 15) | (3 << 12) | (rd << 7) | 0x03
}

/// `sd rs2, offset(base)`.
fn store_double(rs2: u32, base: u32, offset: i32) -> u32 {
    (((offset as u32) & 0xfe0) << 20) | (rs2 << 20) | (base << 15) | (3 << 12) | (((offset as u32) & 0x1f) << 7) | 0x23
}

fn is_load_double_into_ra(word: u32) -> bool {
    word & 0x7f == 0x03 && (word >> 12) & 7 == 3 && (word >> 7) & 31 == 1
}

fn is_store_double_of_ra(word: u32) -> bool {
    word & 0x7f == 0x23 && (word >> 12) & 7 == 3 && (word >> 20) & 31 == 1
}

/// The sign-extended store offset of an S-type `word`.
fn store_offset(word: u32) -> i32 {
    ((((word >> 25) << 5) | ((word >> 7) & 31)) << 20) as i32 >> 20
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

fn word(elf: &ParsedElf, address: u64) -> u32 {
    elf.instructions.iter().find(|instruction| instruction.address == address).expect("decoded instruction").word
}

/// Program header `index` of the image, as `(flags, offset, vaddr, file_size, memory_size)`.
fn program_header(artifact: &[u8], index: usize) -> (u32, u64, u64, u64, u64) {
    let at = 64 + 56 * index;
    let read = |offset: usize| u64::from_le_bytes(artifact[at + offset..at + offset + 8].try_into().unwrap());
    (u32::from_le_bytes(artifact[at + 4..at + 8].try_into().unwrap()), read(8), read(16), read(32), read(40))
}

fn set_program_header(artifact: &mut [u8], index: usize, header: (u32, u64, u64, u64, u64)) {
    let at = 64 + 56 * index;
    artifact[at + 4..at + 8].copy_from_slice(&header.0.to_le_bytes());
    for (offset, value) in [(8usize, header.1), (16, header.2), (32, header.3), (40, header.4)] {
        artifact[at + offset..at + offset + 8].copy_from_slice(&value.to_le_bytes());
    }
}

const PT_LOAD: u32 = 1;

fn set_program_count(artifact: &mut [u8], count: usize) {
    artifact[56..58].copy_from_slice(&(count as u16).to_le_bytes());
}

/// Move the `.rodata` section header to `address`.
fn set_rodata_address(artifact: &mut [u8], from: u64, to: u64) {
    let table = u64::from_le_bytes(artifact[40..48].try_into().unwrap()) as usize;
    let count = usize::from(u16::from_le_bytes([artifact[60], artifact[61]]));
    let size = usize::from(u16::from_le_bytes([artifact[58], artifact[59]]));
    for index in 0..count {
        let at = table + index * size;
        if u64::from_le_bytes(artifact[at + 16..at + 24].try_into().unwrap()) == from {
            artifact[at + 16..at + 24].copy_from_slice(&to.to_le_bytes());
            return;
        }
    }
    panic!(".rodata section header at {from:#x}");
}

#[test]
fn read_only_data_has_its_own_non_executable_image_and_the_text_image_is_exact() {
    let fixture = Fixture::from_source(INTEGRITY_SOURCE);
    let elf = parsed(&fixture);
    let [text, data] = elf.segments.as_slice()[..] else { panic!("text and read-only data are two load images: {:?}", elf.segments) };
    assert_eq!((text.flags, data.flags), (PF_R | PF_X, PF_R));
    // Each image is exactly its section: no header, padding or neighbouring
    // byte is ever executed, and no byte is mapped but absent from the file.
    for (image, section) in [(&text, &elf.text), (&data, &elf.rodata)] {
        assert_eq!(
            (image.offset, image.virtual_address, image.file_size, image.memory_size),
            (section.offset, section.address, section.size, section.size)
        );
    }
    assert_eq!(text.file_size, elf.instructions.len() as u64 * 4, "every executable byte is decoded text");
    assert!(text.offset >= 64 + 2 * 56, "the headers are not mapped");
    assert!(data.virtual_address % 4096 == 0, "data begins on a page of its own");
    assert!(data.virtual_address >= text.virtual_address + text.memory_size, "no page is both executable and data");

    let data_executable = {
        let mut changed = fixture.clone();
        let header = program_header(&changed.artifact, 1);
        set_program_header(&mut changed.artifact, 1, (header.0 | PF_X, header.1, header.2, header.3, header.4));
        changed
    };
    unreadable(&data_executable, "one executable PT_LOAD image and at most one read-only data image");

    let data_writable = {
        let mut changed = fixture.clone();
        let header = program_header(&changed.artifact, 1);
        set_program_header(&mut changed.artifact, 1, (PF_R | 2, header.1, header.2, header.3, header.4));
        changed
    };
    unreadable(&data_writable, "never writable");

    // One executable image spanning both sections, the layout before the split.
    let merged = {
        let mut changed = fixture.clone();
        let (flags, _, vaddr, _, _) = program_header(&changed.artifact, 0);
        let span = elf.rodata.offset + elf.rodata.size - elf.text.offset;
        set_program_header(&mut changed.artifact, 0, (flags, elf.text.offset, vaddr, span, span));
        set_program_count(&mut changed.artifact, 1);
        changed
    };
    unreadable(&merged, "ELF section '.text' differs from its file-backed PT_LOAD mapping");

    // The read-only data left out of every image.
    let unmapped = {
        let mut changed = fixture.clone();
        set_program_count(&mut changed.artifact, 1);
        changed
    };
    unreadable(&unmapped, "checker requires a separate read-only PT_LOAD image for .rodata");

    // Data mapped on the last page of the text.
    let shared_page = {
        let mut changed = fixture.clone();
        let address = elf.text.address + elf.text.size;
        let header = program_header(&changed.artifact, 1);
        set_program_header(&mut changed.artifact, 1, (header.0, header.1, address, header.3, header.4));
        set_rodata_address(&mut changed.artifact, elf.rodata.address, address);
        changed
    };
    unreadable(&shared_page, ".rodata must begin on a page of its own");

    // A byte more mapped than the section holds, in the file or in memory.
    for (file_size, memory_size) in [(text.file_size + 4, text.memory_size + 4), (text.file_size, text.memory_size + 8)] {
        let mut changed = fixture.clone();
        set_program_header(&mut changed.artifact, 0, (text.flags, text.offset, text.virtual_address, file_size, memory_size));
        unreadable(&changed, "ELF section '.text' differs from its file-backed PT_LOAD mapping");
    }
    let mut hidden = fixture.clone();
    set_program_header(&mut hidden.artifact, 1, (data.flags, data.offset, data.virtual_address, data.file_size, data.memory_size + 8));
    unreadable(&hidden, "ELF section '.rodata' differs from its file-backed PT_LOAD mapping");

    // A third image, a copy of the read-only one.
    assert!(text.offset >= 64 + 3 * 56, "a third header fits before the text");
    let third = {
        let mut changed = fixture.clone();
        let (flags, offset, vaddr, file_size, memory_size) = program_header(&changed.artifact, 1);
        set_program_header(&mut changed.artifact, 2, (flags, offset, vaddr, file_size, memory_size));
        changed.artifact[64 + 2 * 56..64 + 2 * 56 + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        set_program_count(&mut changed.artifact, 3);
        changed
    };
    unreadable(&third, "one executable PT_LOAD image and at most one read-only data image");
}

#[test]
fn only_calls_and_restores_write_the_return_address() {
    let fixture = Fixture::from_source(INTEGRITY_SOURCE);
    let elf = parsed(&fixture);
    // The frame adjustment of a function prologue.
    let prologue = elf
        .instructions
        .iter()
        .find(|instruction| {
            instruction.word & 0x7f == 0x13
                && (instruction.word >> 15) & 31 == 2
                && (instruction.word >> 7) & 31 == 2
                && (instruction.word as i32) >> 20 < 0
        })
        .expect("a function frame");
    for (replacement, why) in [
        (addi(1, 2, 8), "a frame address aimed at `ret`"),
        ((1 << 12) | (1 << 7) | 0x37, "`lui ra`"),
        ((4 << 12) | (2 << 15) | (1 << 7) | 0x03, "a one-byte load"),
        ((6 << 20) | (5 << 15) | (1 << 7) | 0x33, "`add ra, t0, t1`"),
    ] {
        let mut changed = fixture.clone();
        changed.replace_machine_word(prologue.address, replacement);
        let error =
            parse_elf(&changed.artifact, CheckerBudgets::default().instructions).err().unwrap_or_else(|| panic!("{why} wrote ra"));
        assert!(error.message.contains("outside the call and restore forms"), "{why}: {error}");
    }
    // The address half of a call is admitted only as the first half.
    let pair = elf
        .instructions
        .windows(2)
        .find(|pair| pair[0].word & 0x7f == 0x17 && (pair[0].word >> 7) & 31 == 1)
        .expect("an auipc/jalr call");
    let pair = (pair[0].address, pair[1].address);
    let mut separated = fixture.clone();
    separated.replace_machine_word(pair.1, NOP);
    let error = parse_elf(&separated.artifact, CheckerBudgets::default().instructions).expect_err("an unpaired auipc");
    assert!(error.message.contains("not immediately followed by the jalr call"), "{error}");
}

#[test]
fn a_restore_reads_only_a_slot_the_function_saved_on_every_path() {
    let fixture = Fixture::from_source(INTEGRITY_SOURCE);
    let elf = parsed(&fixture);
    let restore = elf
        .instructions
        .iter()
        .find(|instruction| is_load_double_into_ra(instruction.word) && (instruction.word >> 15) & 31 == 2)
        .expect("a frame restore");
    // An I-type immediate is the top twelve bits of the word.
    let offset = (restore.word as i32) >> 20;
    let save = elf
        .instructions
        .iter()
        .rfind(|instruction| {
            instruction.address < restore.address
                && is_store_double_of_ra(instruction.word)
                && store_offset(instruction.word) == offset
        })
        .expect("the matching save");
    // The store and the load are two spellings of the same frame slot.
    assert_eq!(store_offset(store_double(1, 2, offset)), offset);

    // Another slot was never saved.
    let mut other_slot = fixture.clone();
    other_slot.replace_machine_word(restore.address, load_double(1, 2, offset + 8));
    rejected(&other_slot, CheckerRejectionCode::V2414ControlFlowInvalid, "ld ra at", "a restore of a frame slot nothing saved");

    // A register that is no frame address names no slot.
    let mut alien_base = fixture.clone();
    alien_base.replace_machine_word(restore.address, load_double(1, 5, offset));
    rejected(
        &alien_base,
        CheckerRejectionCode::V2414ControlFlowInvalid,
        "restores the return address through a register that holds no proven frame address",
        "a restore through a register that is no frame address",
    );

    // The save moved to another slot.
    let mut moved_save = fixture.clone();
    moved_save.replace_machine_word(save.address, store_double(1, 2, offset + 16));
    rejected(
        &moved_save,
        CheckerRejectionCode::V2414ControlFlowInvalid,
        "which no `sd ra` on every path",
        "a save that no longer writes the restored slot",
    );
}

#[test]
fn control_enters_blocks_and_functions_only_at_their_first_instruction() {
    let fixture = Fixture::from_source(INTEGRITY_SOURCE);
    let elf = parsed(&fixture);
    // A conditional terminator of the action's own code: the pair `branch; j`.
    let branch = elf
        .control_flow
        .iter()
        .find(|flow| {
            word(&elf, flow.address) & 0x7f == 0x63
                && word(&elf, flow.address + 4) & 0x7f == 0x6f
                && fixture
                    .record
                    .blocks
                    .iter()
                    .any(|block| block.range.contains(flow.address) && block.owner_entry.starts_with("action:"))
        })
        .expect("a conditional terminator");
    let block = fixture.record.blocks.iter().find(|block| block.range.contains(branch.address)).unwrap();
    let original = word(&elf, branch.address);
    let aim = |changed: &mut Fixture, target: u64| {
        let displacement = target as i64 - branch.address as i64;
        assert!((-4096..4096).contains(&displacement), "the re-aimed branch reaches {displacement}");
        changed.replace_machine_word(branch.address, redirected(original, branch.address, target));
    };

    // The `j` of the pair is a block of its own, entered at its first
    // instruction by the branch's own fall-through. Aiming the branch there
    // changes nothing, and is admitted.
    assert_eq!(block.range.end, branch.address + 4, "the branch ends its block");
    let mut to_the_next_block = fixture.clone();
    aim(&mut to_the_next_block, branch.address + 4);
    to_the_next_block.check().expect("a branch to the next block's first instruction");

    // Into a block past its first instruction.
    let victim = fixture
        .record
        .blocks
        .iter()
        .find(|candidate| {
            candidate.owner_entry == block.owner_entry
                && candidate.range.end - candidate.range.start >= 8
                && !candidate.range.contains(branch.address)
        })
        .expect("a block with an instruction before its terminator");
    let mut interior = fixture.clone();
    aim(&mut interior, victim.range.start + 4);
    rejected(
        &interior,
        CheckerRejectionCode::V2414ControlFlowInvalid,
        "past its first instruction",
        "a branch into a block past its first instruction",
    );

    // Back to its own block's first instruction: a loop with no declared edge.
    let mut undeclared = fixture.clone();
    aim(&mut undeclared, block.range.start);
    rejected(
        &undeclared,
        CheckerRejectionCode::V2414ControlFlowInvalid,
        "is absent from the lowering CFG",
        "a branch into its own block with no declared edge",
    );

    // A `ret` before a block ends: an instruction of a body that is no half
    // of a call, whose other half would be orphaned.
    let body = fixture
        .record
        .blocks
        .iter()
        .filter(|candidate| candidate.owner_entry == block.owner_entry)
        .flat_map(|candidate| (candidate.range.start..candidate.range.end - 4).step_by(4))
        .find(|&address| {
            let (here, next) = (word(&elf, address) & 0x7f, word(&elf, address + 4) & 0x7f);
            here != 0x17 && here != 0x67 && next != 0x67
        })
        .expect("an instruction before a block's terminator");
    let mut early_return = fixture.clone();
    early_return.replace_machine_word(body, RET);
    rejected(
        &early_return,
        CheckerRejectionCode::V2414ControlFlowInvalid,
        "transfers control before block",
        "a return from the middle of a block",
    );

    // A function that calls itself recurses without a static bound.
    let call = fixture.record.edges.iter().find(|edge| edge.kind == EdgeKind::Call).expect("a call");
    let caller = fixture.record.blocks.iter().find(|candidate| candidate.id == call.from).unwrap();
    let mut recursive = fixture.clone();
    let edge = recursive.record.edges.iter_mut().find(|edge| edge.kind == EdgeKind::Call && edge.from == caller.id).unwrap();
    edge.to.clone_from(&caller.id);
    recursive.record.canonicalize();
    recursive.bind_artifact_identity();
    rejected(&recursive, CheckerRejectionCode::V2418RecursionPolicyInvalid, "calls itself directly", "an entry that calls itself");

    // Another function is entered at its first block too, by a call: the
    // shared u128 divider's zero-divisor guard lives in its first block.
    let divider = DividerFixture::new();
    divider.assert_call_past_the_guard_is_rejected();
}

/// A program that reaches the shared u128 divider.
struct DividerFixture {
    fixture: Fixture,
    first: String,
    second: String,
    call_site: u64,
}

impl DividerFixture {
    fn new() -> Self {
        let fixture = Fixture::from_source(
            "module divider;\npub action run(witness numerator: u128, witness divisor: u128, witness expected: u128) {\n    let quotient = numerator / divisor;\n    let residue = numerator % divisor;\n    let again = quotient / divisor;\n    require again + residue == expected;\n}\n",
        );
        let entry = "runtime:__cellscript_u128_div_rem";
        let mut blocks = fixture.record.blocks.iter().filter(|block| block.owner_entry == entry).collect::<Vec<_>>();
        blocks.sort_by_key(|block| block.range.start);
        let (first, second) = (blocks[0].id.clone(), blocks[1].id.clone());
        let elf = parsed(&fixture);
        // A call is the pair `auipc ra, high; jalr ra, low(ra)`.
        // The decoder records the pair at its `jalr`.
        let call = elf.control_flow.iter().find(|flow| flow.target == blocks[0].range.start).expect("a call into the divider");
        let call_site = call.address;
        assert_eq!((word(&elf, call_site - 4) & 0x7f, word(&elf, call_site) & 0x7f), (0x17, 0x67), "an auipc/jalr call");
        Self { fixture, first, second, call_site }
    }

    fn assert_call_past_the_guard_is_rejected(&self) {
        assert_ne!(self.first, self.second);
        let elf = parsed(&self.fixture);
        let target = self.fixture.record.blocks.iter().find(|block| block.id == self.second).unwrap().range.start;
        let address = self.call_site - 4;
        let high = ((target as i64 - address as i64 + 0x800) >> 12) << 12;
        let low = target as i64 - address as i64 - high;
        let mut changed = self.fixture.clone();
        let caller = self.fixture.record.blocks.iter().find(|block| block.range.contains(self.call_site)).unwrap().id.clone();
        let edge = changed
            .record
            .edges
            .iter_mut()
            .find(|edge| edge.kind == EdgeKind::Call && edge.from == caller && edge.to == self.first)
            .expect("the call's edge");
        edge.to.clone_from(&self.second);
        changed.record.canonicalize();
        changed.replace_machine_words(&[
            (address, ((high as u32) & 0xffff_f000) | (1 << 7) | 0x17),
            (self.call_site, (((low as u32) & 0xfff) << 20) | (1 << 15) | (1 << 7) | 0x67),
        ]);
        assert_ne!(word(&elf, self.call_site), word(&parsed(&changed), self.call_site), "the call was re-aimed");
        rejected(
            &changed,
            CheckerRejectionCode::V2414ControlFlowInvalid,
            "past its first block",
            "a call into a function past its first block",
        );
    }
}
