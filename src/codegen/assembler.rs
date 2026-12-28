use super::*;
use cellscript_artifact_checker::runtime_contract::RuntimeHelper;

mod immediate;
mod layout;
#[cfg(test)]
mod layout_tests;

const ELF_HEADER_SIZE: usize = 64;
const ELF_PROGRAM_HEADER_SIZE: usize = 56;
const ELF_SECTION_HEADER_SIZE: usize = 64;
/// The load segment keeps `p_vaddr ≡ p_offset (mod align)` like lld-emitted
/// CKB contracts, but only needs enough room for the payload start: the
/// headers end at byte 120 and the payload begins at 128. The previous 4 KiB
/// alignment inserted 3,976 zero bytes into every deployed artifact.
const ELF_SEGMENT_ALIGN: usize = 0x80;
/// The VM maps a whole page with one segment's permissions.
const ELF_PAGE_SIZE: usize = 0x1000;
const ELF_PF_X: u32 = 1;
#[cfg(test)]
const ELF_PF_W: u32 = 2;
const ELF_PF_R: u32 = 4;
const ELF_BASE_ADDR: u64 = 0x10000;
const START_TRAMPOLINE_SIZE: usize = 20;
const EXIT_SYSCALL_NUMBER: i64 = 93;
const ELF_SECTION_NAMES: &[u8] = b"\0.text\0.rodata\0.shstrtab\0";

fn layout_overflow() -> CompileError {
    CompileError::new("assembly layout exceeds the checked addressable extent", crate::error::Span::default())
}

fn checked_layout_add(left: usize, right: usize) -> Result<usize> {
    left.checked_add(right).filter(|size| *size <= isize::MAX as usize).ok_or_else(layout_overflow)
}

fn checked_align_up(offset: usize, alignment: usize) -> Result<usize> {
    if !alignment.is_power_of_two() {
        return Err(CompileError::new("assembly alignment must be a nonzero power of two", crate::error::Span::default()));
    }
    Ok(checked_layout_add(offset, alignment - 1)? & !(alignment - 1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SectionKind {
    Text,
    Rodata,
}

#[derive(Debug, Clone)]
enum AsmOp {
    Label(String),
    Instruction(Instruction),
    Word(u32),
    Byte(u8),
    Ascii(Vec<u8>),
    Align(usize),
}

#[derive(Debug, Clone)]
struct LocatedAsmOp {
    op: AsmOp,
    provenance: GeneratedAssemblyProvenance,
    // Freeze the selected immediate construction at the parse boundary.
    immediate_plan: Option<Vec<immediate::Step>>,
}

#[derive(Debug, Clone)]
struct GeneratedAssemblyProvenance {
    line: usize,
    text: String,
    section: SectionKind,
    op_index: usize,
}

impl GeneratedAssemblyProvenance {
    fn attach(&self, error: CompileError) -> CompileError {
        use crate::error::{GeneratedAssemblyDiagnostic, GeneratedAssemblySection};
        error.with_generated_assembly(GeneratedAssemblyDiagnostic {
            line: self.line,
            text: self.text.clone(),
            section: match self.section {
                SectionKind::Text => GeneratedAssemblySection::Text,
                SectionKind::Rodata => GeneratedAssemblySection::Rodata,
            },
            op_index: self.op_index,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct SymbolDef {
    section: SectionKind,
    offset: usize,
    line: usize,
}

#[derive(Debug, Clone, Copy)]
struct SectionLayout {
    text_base: u64,
    text_user_base: u64,
    /// `.rodata` starts on the first page after the text. The VM maps whole
    /// pages with one segment's permissions, so the read-only data image
    /// never shares a page with the executable one.
    rodata_base: u64,
    /// Where `.rodata` sits in the file: right after the text, aligned to
    /// the segment alignment so `p_vaddr - p_offset` stays a multiple of it.
    rodata_offset: usize,
}

impl SectionLayout {
    fn for_text_user_size(text_user_size: usize, rodata_alignment: usize) -> Result<Self> {
        let text_size = checked_layout_add(START_TRAMPOLINE_SIZE, text_user_size)?;
        let text_end = ELF_BASE_ADDR.checked_add(text_size as u64).ok_or_else(layout_overflow)?;
        // Data keeps the alignment its own directives ask for.
        let page = ELF_PAGE_SIZE.max(rodata_alignment);
        let rodata_base = text_end.checked_add(page as u64 - 1).map(|end| end & !(page as u64 - 1)).ok_or_else(layout_overflow)?;
        let rodata_offset = checked_align_up(text_size, rodata_alignment.max(ELF_SEGMENT_ALIGN))?;
        Ok(Self { text_base: ELF_BASE_ADDR, text_user_base: ELF_BASE_ADDR + START_TRAMPOLINE_SIZE as u64, rodata_base, rodata_offset })
    }

    fn rodata_offset(&self) -> Result<usize> {
        Ok(self.rodata_offset)
    }

    /// An artifact with no read-only data has nothing to separate from the
    /// text, so it keeps neither the alignment padding that precedes the
    /// data image nor room for a second segment header.
    fn without_rodata(mut self, text_user_size: usize) -> Result<Self> {
        self.rodata_offset = checked_layout_add(START_TRAMPOLINE_SIZE, text_user_size)?;
        Ok(self)
    }
}

#[derive(Debug)]
pub(super) struct MachineLayoutPlan {
    parsed: ParsedAssembly,
    layout: SectionLayout,
    cfg: MachineCfg,
    order: MachineLayoutOrder,
    pub(super) metrics: BackendLayoutMetrics,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct BackendLayoutMetrics {
    text_size: usize,
    rodata_size: usize,
    executable_text_op_count: usize,
    covered_text_op_count: usize,
    relaxed_branch_count: usize,
    max_cond_branch_abs_distance: u64,
    machine_block_count: usize,
    max_machine_block_size: usize,
    conditional_branch_block_count: usize,
    labeled_machine_block_count: usize,
    machine_cfg_edge_count: usize,
    machine_call_edge_count: usize,
    unreachable_machine_block_count: usize,
    layout_order_block_count: usize,
    layout_order_text_size: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct BackendShapeMetrics {
    pub text_size: usize,
    pub rodata_size: usize,
    pub executable_text_op_count: usize,
    pub covered_text_op_count: usize,
    pub relaxed_branch_count: usize,
    pub max_cond_branch_abs_distance: u64,
    pub machine_block_count: usize,
    pub max_machine_block_size: usize,
    pub conditional_branch_block_count: usize,
    pub labeled_machine_block_count: usize,
    pub machine_cfg_edge_count: usize,
    pub machine_call_edge_count: usize,
    pub unreachable_machine_block_count: usize,
    pub layout_order_block_count: usize,
    pub layout_order_text_size: usize,
}

impl From<BackendLayoutMetrics> for BackendShapeMetrics {
    fn from(metrics: BackendLayoutMetrics) -> Self {
        Self {
            text_size: metrics.text_size,
            rodata_size: metrics.rodata_size,
            executable_text_op_count: metrics.executable_text_op_count,
            covered_text_op_count: metrics.covered_text_op_count,
            relaxed_branch_count: metrics.relaxed_branch_count,
            max_cond_branch_abs_distance: metrics.max_cond_branch_abs_distance,
            machine_block_count: metrics.machine_block_count,
            max_machine_block_size: metrics.max_machine_block_size,
            conditional_branch_block_count: metrics.conditional_branch_block_count,
            labeled_machine_block_count: metrics.labeled_machine_block_count,
            machine_cfg_edge_count: metrics.machine_cfg_edge_count,
            machine_call_edge_count: metrics.machine_call_edge_count,
            unreachable_machine_block_count: metrics.unreachable_machine_block_count,
            layout_order_block_count: metrics.layout_order_block_count,
            layout_order_text_size: metrics.layout_order_text_size,
        }
    }
}

#[derive(Debug, Clone)]
enum Instruction {
    Addi { rd: u8, rs1: u8, imm: i64 },
    Add { rd: u8, rs1: u8, rs2: u8 },
    Sub { rd: u8, rs1: u8, rs2: u8 },
    And { rd: u8, rs1: u8, rs2: u8 },
    Andi { rd: u8, rs1: u8, imm: i64 },
    Or { rd: u8, rs1: u8, rs2: u8 },
    Xor { rd: u8, rs1: u8, rs2: u8 },
    Mul { rd: u8, rs1: u8, rs2: u8 },
    Mulhu { rd: u8, rs1: u8, rs2: u8 },
    Div { rd: u8, rs1: u8, rs2: u8 },
    Divu { rd: u8, rs1: u8, rs2: u8 },
    Rem { rd: u8, rs1: u8, rs2: u8 },
    Remu { rd: u8, rs1: u8, rs2: u8 },
    Slt { rd: u8, rs1: u8, rs2: u8 },
    Sltu { rd: u8, rs1: u8, rs2: u8 },
    Sgt { rd: u8, rs1: u8, rs2: u8 },
    Xori { rd: u8, rs1: u8, imm: i64 },
    Seqz { rd: u8, rs: u8 },
    Snez { rd: u8, rs: u8 },
    Neg { rd: u8, rs: u8 },
    Ld { rd: u8, rs1: u8, imm: i64 },
    Lbu { rd: u8, rs1: u8, imm: i64 },
    Sb { rs2: u8, rs1: u8, imm: i64 },
    Sh { rs2: u8, rs1: u8, imm: i64 },
    Sw { rs2: u8, rs1: u8, imm: i64 },
    Sd { rs2: u8, rs1: u8, imm: i64 },
    Slli { rd: u8, rs1: u8, shamt: i64 },
    Srai { rd: u8, rs1: u8, shamt: i64 },
    Srli { rd: u8, rs1: u8, shamt: i64 },
    Rori { rd: u8, rs1: u8, shamt: i64 },
    Roriw { rd: u8, rs1: u8, shamt: i64 },
    Sll { rd: u8, rs1: u8, rs2: u8 },
    Srl { rd: u8, rs1: u8, rs2: u8 },
    Sra { rd: u8, rs1: u8, rs2: u8 },
    Li { rd: u8, imm: i128 },
    La { rd: u8, label: String },
    Call { label: String },
    Jump { label: String },
    Beq { rs1: u8, rs2: u8, label: String },
    Bne { rs1: u8, rs2: u8, label: String },
    Blt { rs1: u8, rs2: u8, label: String },
    Bge { rs1: u8, rs2: u8, label: String },
    Bltu { rs1: u8, rs2: u8, label: String },
    Bgeu { rs1: u8, rs2: u8, label: String },
    Beqz { rs: u8, label: String },
    Bnez { rs: u8, label: String },
    Ret,
    Ecall,
}

// One producer syntax inventory drives operand admission and the emitted
// surface regression corpus. Independent checker instruction effects remain
// separately maintained; this table grants no machine-proof authority.
macro_rules! assembler_instruction_forms {
    ($(($mnemonic:literal, $operands:literal, $fixture:literal)),* $(,)?) => {
        const INSTRUCTION_OPERANDS: &[(&str, usize)] = &[$(($mnemonic, $operands)),*];
        #[cfg(test)]
        const SUPPORTED_INTERNAL_ASSEMBLER_MNEMONICS: &[(&str, &str)] = &[$(($mnemonic, $fixture)),*];
    };
}

assembler_instruction_forms! {
    ("add", 3, "add t0, a0, a1"),
    ("addi", 3, "addi t0, t0, -1"),
    ("and", 3, "and t2, a0, a1"),
    ("andi", 3, "andi t2, a0, 7"),
    ("beq", 3, "beq a0, a1, branch_target"),
    ("bge", 3, "bge a0, a1, branch_target"),
    ("bgeu", 3, "bgeu a0, a1, branch_target"),
    ("bgez", 2, "bgez a0, branch_target"),
    ("bgt", 3, "bgt a0, a1, branch_target"),
    ("blt", 3, "blt a1, a0, branch_target"),
    ("bltu", 3, "bltu a1, a0, branch_target"),
    ("bne", 3, "bne a0, a1, branch_target"),
    ("bnez", 2, "bnez a0, branch_target"),
    ("beqz", 2, "beqz a0, branch_target"),
    ("call", 1, "call helper"),
    ("div", 3, "div t5, a0, a1"),
    ("divu", 3, "divu t5, a0, a1"),
    ("ecall", 0, "ecall"),
    ("j", 1, "j done"),
    ("la", 2, "la t3, data_label"),
    ("lbu", 2, "lbu t2, 8(sp)"),
    ("ld", 2, "ld t1, 0(sp)"),
    ("li", 2, "li a0, 8"),
    ("mul", 3, "mul t4, a0, a1"),
    ("mulhu", 3, "mulhu t4, a0, a1"),
    ("mv", 2, "mv s9, a0"),
    ("neg", 2, "neg s6, a0"),
    ("or", 3, "or t3, a0, a1"),
    ("rem", 3, "rem t6, a0, a1"),
    ("remu", 3, "remu t6, a0, a1"),
    ("ret", 0, "ret"),
    ("rori", 3, "rori s3, s3, 32"),
    ("roriw", 3, "roriw s3, s3, 17"),
    ("sb", 2, "sb t1, 8(sp)"),
    ("sd", 2, "sd t0, 0(sp)"),
    ("seqz", 2, "seqz s4, a0"),
    ("sgt", 3, "sgt s2, a0, a1"),
    ("sh", 2, "sh t1, 10(sp)"),
    ("sll", 3, "sll a0, a0, a1"),
    ("slli", 3, "slli s7, a0, 3"),
    ("slt", 3, "slt s0, a1, a0"),
    ("sltu", 3, "sltu s1, a1, a0"),
    ("snez", 2, "snez s5, a0"),
    ("sra", 3, "sra a0, a0, a1"),
    ("srai", 3, "srai a0, a0, 1"),
    ("srl", 3, "srl a0, a0, a1"),
    ("srli", 3, "srli s8, a0, 1"),
    ("sub", 3, "sub t1, a0, a1"),
    ("sw", 2, "sw t1, 12(sp)"),
    ("xor", 3, "xor a0, a0, a1"),
    ("xori", 3, "xori s3, a0, 1"),
}

/// One parsed and frozen plan supplies both the deployed bytes and their
/// machine-layout evidence. The independent checker still decodes those bytes.
pub(super) fn assemble_generated_elf_with_evidence(
    lines: &[String],
    entry_frame_sizes: &BTreeMap<String, u32>,
    ir: &IrModule,
) -> Result<(Vec<u8>, MachineLayoutEvidence)> {
    let plan =
        MachineLayoutPlan::build_production(lines).map_err(|error| with_codegen_code(error, crate::error::DiagnosticCode::E2201))?;
    let bytes = encode_elf(&plan)?;
    let evidence = machine_layout_evidence_from_plan(&plan, entry_frame_sizes, ir)?;
    Ok((bytes, evidence))
}

pub(super) fn assemble_generated_elf(lines: &[String]) -> Result<Vec<u8>> {
    let plan =
        MachineLayoutPlan::build_production(lines).map_err(|error| with_codegen_code(error, crate::error::DiagnosticCode::E2201))?;
    encode_elf(&plan)
}

#[cfg(test)]
pub(super) fn assemble_elf_internal(lines: &[String]) -> Result<Vec<u8>> {
    let plan = MachineLayoutPlan::build(lines).map_err(|error| with_codegen_code(error, crate::error::DiagnosticCode::E2201))?;
    encode_elf(&plan)
}

fn encode_elf(plan: &MachineLayoutPlan) -> Result<Vec<u8>> {
    let parsed = &plan.parsed;
    let layout = plan.layout;
    let _layout_control_metrics = (
        plan.metrics.executable_text_op_count,
        plan.metrics.covered_text_op_count,
        plan.metrics.relaxed_branch_count,
        plan.metrics.max_cond_branch_abs_distance,
        plan.metrics.machine_block_count,
        plan.metrics.max_machine_block_size,
        plan.metrics.conditional_branch_block_count,
        plan.metrics.labeled_machine_block_count,
        plan.metrics.machine_cfg_edge_count,
        plan.metrics.machine_call_edge_count,
        plan.metrics.unreachable_machine_block_count,
        plan.metrics.layout_order_block_count,
        plan.metrics.layout_order_text_size,
        plan.cfg.blocks.len(),
        plan.cfg.edges.len(),
        plan.order.block_order.len(),
        plan.order.placed_blocks.len(),
        plan.order.text_size,
    );
    let entry_label = parsed.entry_label.as_deref().ok_or_else(|| {
        CompileError::new("ELF target requires at least one action or lock entry point", crate::error::Span::default())
    })?;
    let text_user_size = plan.metrics.text_size;
    let rodata_size = plan.metrics.rodata_size;
    let rodata_offset = layout.rodata_offset()?;
    let mut text_bytes = Vec::new();
    text_bytes.try_reserve_exact(checked_layout_add(START_TRAMPOLINE_SIZE, text_user_size)?).map_err(|_| layout_overflow())?;
    // The trampoline is a fixed-size ABI surface: both paths must encode to
    // exactly START_TRAMPOLINE_SIZE, so its `li` keeps the two-instruction
    // form regardless of the immediates. User code uses the optimal forms.
    if parsed.explicit_parameter_entries.contains(entry_label) {
        encode_fixed_li_sequence(&mut text_bytes, 10, 25)?;
    } else {
        let entry_addr = parsed.symbol_address(entry_label, &layout)?;
        encode_call_sequence(&mut text_bytes, layout.text_base, entry_addr)?;
    }
    encode_fixed_li_sequence(&mut text_bytes, 17, i128::from(EXIT_SYSCALL_NUMBER))?;
    text_bytes.extend_from_slice(&encode_ecall().to_le_bytes());
    if text_bytes.len() != START_TRAMPOLINE_SIZE {
        return Err(CompileError::without_span("entry trampoline differs from its fixed twenty-byte contract"));
    }
    parsed
        .encode_section(SectionKind::Text, &mut text_bytes, &layout, START_TRAMPOLINE_SIZE)
        .map_err(|error| with_codegen_code(error, crate::error::DiagnosticCode::E2202))?;

    let mut rodata_bytes = Vec::new();
    rodata_bytes.try_reserve_exact(rodata_size).map_err(|_| layout_overflow())?;
    parsed
        .encode_section(SectionKind::Rodata, &mut rodata_bytes, &layout, 0)
        .map_err(|error| with_codegen_code(error, crate::error::DiagnosticCode::E2202))?;

    if text_bytes.len() > rodata_offset {
        return Err(CompileError::without_span("executable text overlaps the planned read-only data section"));
    }
    let has_rodata = !rodata_bytes.is_empty();
    let header_count = if has_rodata { 2u16 } else { 1 };
    let text_file_offset = checked_align_up(
        checked_layout_add(ELF_HEADER_SIZE, usize::from(header_count) * ELF_PROGRAM_HEADER_SIZE)?,
        ELF_SEGMENT_ALIGN,
    )?;
    // The text image maps exactly the text. The headers before it and the
    // padding around it are never executable.
    let rodata_file_offset = checked_layout_add(text_file_offset, rodata_offset)?;
    let file_end = checked_layout_add(rodata_file_offset, rodata_bytes.len())?;
    let section_names_offset = checked_align_up(file_end, 8)?;
    let section_header_offset = checked_align_up(checked_layout_add(section_names_offset, ELF_SECTION_NAMES.len())?, 8)?;
    let section_count = 4usize;
    let elf_size = checked_layout_add(section_header_offset, section_count * ELF_SECTION_HEADER_SIZE)?;
    let mut elf = Vec::new();
    elf.try_reserve_exact(elf_size).map_err(|_| layout_overflow())?;
    elf.resize(elf_size, 0);
    write_elf_header(
        &mut elf[..ELF_HEADER_SIZE],
        layout.text_base,
        header_count,
        section_header_offset as u64,
        section_count as u16,
        3,
    )?;
    write_segment_header(&mut elf, 0, ELF_PF_R | ELF_PF_X, text_file_offset, layout.text_base, text_bytes.len())?;
    if has_rodata {
        // Read-only data on its own pages: no byte of it is ever executable.
        write_segment_header(&mut elf, 1, ELF_PF_R, rodata_file_offset, layout.rodata_base, rodata_bytes.len())?;
    }

    elf[text_file_offset..text_file_offset + text_bytes.len()].copy_from_slice(&text_bytes);
    elf[rodata_file_offset..rodata_file_offset + rodata_bytes.len()].copy_from_slice(&rodata_bytes);
    elf[section_names_offset..section_names_offset + ELF_SECTION_NAMES.len()].copy_from_slice(ELF_SECTION_NAMES);
    let section_headers = &mut elf[section_header_offset..section_header_offset + section_count * ELF_SECTION_HEADER_SIZE];
    write_section_header(
        &mut section_headers[ELF_SECTION_HEADER_SIZE..2 * ELF_SECTION_HEADER_SIZE],
        1,
        1,
        0x2 | 0x4,
        layout.text_base,
        text_file_offset as u64,
        text_bytes.len() as u64,
        4,
    )?;
    write_section_header(
        &mut section_headers[2 * ELF_SECTION_HEADER_SIZE..3 * ELF_SECTION_HEADER_SIZE],
        7,
        1,
        0x2,
        layout.rodata_base,
        rodata_file_offset as u64,
        rodata_bytes.len() as u64,
        8,
    )?;
    write_section_header(
        &mut section_headers[3 * ELF_SECTION_HEADER_SIZE..4 * ELF_SECTION_HEADER_SIZE],
        15,
        3,
        0,
        0,
        section_names_offset as u64,
        ELF_SECTION_NAMES.len() as u64,
        1,
    )?;
    Ok(elf)
}

#[derive(Debug, Default)]
struct ParsedAssembly {
    text_ops: Vec<LocatedAsmOp>,
    rodata_ops: Vec<LocatedAsmOp>,
    text_size: usize,
    rodata_size: usize,
    symbols: HashMap<String, SymbolDef>,
    globals: BTreeSet<String>,
    entry_label: Option<String>,
    relaxed_text_branches: BTreeSet<usize>,
    text_layouts: Vec<TextOpLayout>,
    rodata_layouts: Vec<TextOpLayout>,
    explicit_parameter_entries: BTreeSet<String>,
}

impl ParsedAssembly {
    fn section_size(&self, section: SectionKind) -> usize {
        match section {
            SectionKind::Text => self.text_size,
            SectionKind::Rodata => self.rodata_size,
        }
    }

    fn symbol_address(&self, label: &str, layout: &SectionLayout) -> Result<u64> {
        let symbol = self
            .symbols
            .get(label)
            .ok_or_else(|| CompileError::new(format!("unknown assembly label '{}'", label), crate::error::Span::default()))?;
        let base = match symbol.section {
            SectionKind::Text => layout.text_user_base,
            SectionKind::Rodata => layout.rodata_base,
        };
        base.checked_add(symbol.offset as u64).ok_or_else(layout_overflow)
    }

    fn encode_section(&self, section: SectionKind, out: &mut Vec<u8>, layout: &SectionLayout, base_bias: usize) -> Result<()> {
        let (ops, placements, section_base) = match section {
            SectionKind::Text => (&self.text_ops, &self.text_layouts, layout.text_user_base),
            SectionKind::Rodata => (&self.rodata_ops, &self.rodata_layouts, layout.rodata_base),
        };
        if ops.len() != placements.len() {
            return Err(CompileError::without_span("assembly layout has no one-to-one operation inventory"));
        }
        for (op, placed) in ops.iter().zip(placements) {
            let expected = checked_layout_add(base_bias, placed.offset).map_err(|error| op.provenance.attach(error))?;
            if out.len() != expected {
                return Err(op.provenance.attach(CompileError::without_span(format!(
                    "assembly layout mismatch: planned offset {expected}, actual offset {}",
                    out.len()
                ))));
            }
            out.try_reserve(placed.size).map_err(|_| op.provenance.attach(layout_overflow()))?;
            match &op.op {
                AsmOp::Label(_) => {}
                AsmOp::Word(word) => out.extend_from_slice(&word.to_le_bytes()),
                AsmOp::Byte(byte) => out.push(*byte),
                AsmOp::Ascii(bytes) => out.extend_from_slice(bytes),
                AsmOp::Align(_) if section == SectionKind::Text => {
                    // Text alignment is explicit whole-instruction NOP fill.
                    // A label before the directive denotes the first NOP;
                    // a label after it denotes the aligned next operation.
                    if placed.size % 4 != 0 {
                        return Err(op.provenance.attach(CompileError::without_span("executable padding is not a whole instruction")));
                    }
                    for _ in 0..placed.size / 4 {
                        out.extend_from_slice(&0x0000_0013u32.to_le_bytes());
                    }
                }
                AsmOp::Align(_) => out.resize(checked_layout_add(expected, placed.size)?, 0),
                AsmOp::Instruction(inst) => {
                    let pc = section_base.checked_add(placed.offset as u64).ok_or_else(layout_overflow)?;
                    encode_instruction(
                        out,
                        inst,
                        pc,
                        self,
                        layout,
                        section == SectionKind::Text && self.relaxed_text_branches.contains(&placed.op_index),
                        op.immediate_plan.as_deref(),
                    )
                    .map_err(|error| op.provenance.attach(error))?;
                }
            }
            let end = checked_layout_add(expected, placed.size).map_err(|error| op.provenance.attach(error))?;
            if out.len() != end {
                return Err(op.provenance.attach(CompileError::without_span(format!(
                    "assembly layout mismatch: planned end {end}, actual end {}",
                    out.len()
                ))));
            }
        }
        let end = checked_layout_add(base_bias, self.section_size(section))?;
        if out.len() != end {
            return Err(CompileError::without_span("assembly section size differs from the frozen layout"));
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn machine_layout_evidence(
    lines: &[String],
    entry_frame_sizes: &BTreeMap<String, u32>,
    ir: &IrModule,
) -> Result<MachineLayoutEvidence> {
    let plan = MachineLayoutPlan::build(lines)?;
    machine_layout_evidence_from_plan(&plan, entry_frame_sizes, ir)
}

fn machine_layout_evidence_from_plan(
    plan: &MachineLayoutPlan,
    entry_frame_sizes: &BTreeMap<String, u32>,
    ir: &IrModule,
) -> Result<MachineLayoutEvidence> {
    let runtime_error_labels = ir_runtime_error_labels(ir);
    let text_start = plan.layout.text_user_base;
    let text_end = text_start
        .checked_add(plan.metrics.text_size as u64)
        .ok_or_else(|| CompileError::new("machine evidence text range overflows u64", crate::error::Span::default()))?;
    let entry_label = plan
        .parsed
        .entry_label
        .clone()
        .ok_or_else(|| CompileError::new("machine evidence requires an entry label", crate::error::Span::default()))?;
    let blocks = plan
        .cfg
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| MachineBlockEvidence {
            index,
            label: block.label.clone(),
            start: text_start + block.byte_start as u64,
            end: text_start + block.byte_start as u64 + block.byte_size as u64,
            terminator: match block.terminator {
                MachineTerminator::Fallthrough => MachineTerminatorEvidence::Fallthrough,
                MachineTerminator::Jump { .. } => MachineTerminatorEvidence::Jump,
                MachineTerminator::ConditionalBranch { .. } => MachineTerminatorEvidence::ConditionalBranch,
                MachineTerminator::Return => MachineTerminatorEvidence::Return,
            },
            runtime_error_codes: block.label.as_ref().and_then(|label| runtime_error_labels.get(label)).cloned().unwrap_or_default(),
        })
        .collect();
    let edges = plan
        .cfg
        .edges
        .iter()
        .map(|edge| MachineEdgeEvidence {
            from: edge.from,
            to: edge.to,
            kind: match edge.kind {
                MachineCfgEdgeKind::Fallthrough => MachineEdgeKindEvidence::Fallthrough,
                MachineCfgEdgeKind::Jump => MachineEdgeKindEvidence::Jump,
                MachineCfgEdgeKind::ConditionalTaken => MachineEdgeKindEvidence::ConditionalTaken,
                MachineCfgEdgeKind::ConditionalFallthrough => MachineEdgeKindEvidence::ConditionalFallthrough,
                MachineCfgEdgeKind::Call => MachineEdgeKindEvidence::Call,
            },
        })
        .collect();
    let symbols = plan
        .parsed
        .symbols
        .iter()
        .filter_map(|(name, symbol)| {
            (symbol.section == SectionKind::Text).then_some((name.clone(), text_start + symbol.offset as u64))
        })
        .collect();
    Ok(MachineLayoutEvidence {
        text_start,
        text_end,
        entry_label,
        blocks,
        edges,
        symbols,
        symbol_order: plan
            .parsed
            .text_ops
            .iter()
            .filter_map(|op| match &op.op {
                AsmOp::Label(label) => Some(label.clone()),
                _ => None,
            })
            .collect(),
        globals: plan.parsed.globals.clone(),
        entry_frame_sizes: entry_frame_sizes.clone(),
        fixed_result_frames: BTreeMap::new(),
    })
}

fn ir_runtime_error_labels(ir: &IrModule) -> BTreeMap<String, Vec<u64>> {
    let mut labels = BTreeMap::new();
    for item in &ir.items {
        let (name, body) = match item {
            IrItem::Action(action) => (action.name.as_str(), &action.body),
            IrItem::Lock(lock) => (lock.name.as_str(), &lock.body),
            IrItem::Function(function) => (function.name.as_str(), &function.body),
            IrItem::TypeDef(_) | IrItem::Invariant(_) => continue,
        };
        for block in &body.blocks {
            if let Some(error) = &block.failure {
                labels.insert(format!(".L{}_block_{}", name, block.id.0), vec![error.code()]);
            }
        }
    }
    labels
}

#[derive(Debug, Clone, Copy)]
struct TextOpLayout {
    op_index: usize,
    offset: usize,
    size: usize,
}

#[derive(Debug, Clone)]
struct MachineBlock {
    label: Option<String>,
    op_start: usize,
    op_end: usize,
    byte_start: usize,
    byte_size: usize,
    terminator: MachineTerminator,
}

#[derive(Debug, Clone)]
struct MachineCfg {
    blocks: Vec<MachineBlock>,
    edges: Vec<MachineCfgEdge>,
}

#[derive(Debug, Clone, Copy, Default)]
struct MachineBlockCoverage {
    executable_text_op_count: usize,
    covered_text_op_count: usize,
}

#[derive(Debug, Clone)]
struct MachineLayoutOrder {
    block_order: Vec<usize>,
    placed_blocks: Vec<MachinePlacedBlock>,
    text_size: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MachinePlacedBlock {
    block_index: usize,
    byte_start: usize,
    byte_size: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MachineCfgEdge {
    from: usize,
    to: usize,
    kind: MachineCfgEdgeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MachineCfgEdgeKind {
    Fallthrough,
    Jump,
    ConditionalTaken,
    ConditionalFallthrough,
    Call,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MachineTerminator {
    Fallthrough,
    Jump { target: String },
    ConditionalBranch { target: String },
    Return,
}

fn text_op_layouts(parsed: &ParsedAssembly) -> Result<Vec<TextOpLayout>> {
    Ok(parsed.text_layouts.clone())
}

fn machine_blocks(parsed: &ParsedAssembly) -> Result<Vec<MachineBlock>> {
    let layouts = text_op_layouts(parsed)?;
    let mut blocks = Vec::new();
    let mut block_start = 0usize;
    let mut block_label = None;

    for (op_index, op) in parsed.text_ops.iter().enumerate() {
        if let AsmOp::Label(label) = &op.op {
            if block_has_executable_ops(&parsed.text_ops[block_start..op_index]) {
                blocks.push(build_machine_block(parsed, &layouts, block_start, op_index, block_label.take()));
                block_start = op_index;
            }
            if block_label.is_none() {
                block_label = Some(label.clone());
            }
            continue;
        }

        if instruction_terminator(op).is_some() {
            blocks.push(build_machine_block(parsed, &layouts, block_start, op_index + 1, block_label.take()));
            block_start = op_index + 1;
        }
    }

    if block_start < parsed.text_ops.len() && block_has_executable_ops(&parsed.text_ops[block_start..]) {
        blocks.push(build_machine_block(parsed, &layouts, block_start, parsed.text_ops.len(), block_label));
    }

    Ok(blocks)
}

fn machine_cfg(parsed: &ParsedAssembly) -> Result<MachineCfg> {
    let blocks = machine_blocks(parsed)?;
    let label_to_block = machine_label_to_block(parsed, &blocks);
    let mut edges = Vec::new();

    for (index, block) in blocks.iter().enumerate() {
        for (op_index, target) in machine_block_call_targets(parsed, block) {
            let target_block = label_to_block.get(&target).copied().ok_or_else(|| {
                parsed.text_ops[op_index]
                    .provenance
                    .attach(CompileError::without_span(format!("assembly call target '{target}' does not start a text machine block")))
            })?;
            edges.push(MachineCfgEdge { from: index, to: target_block, kind: MachineCfgEdgeKind::Call });
        }
        match &block.terminator {
            MachineTerminator::Fallthrough => {
                if index + 1 < blocks.len() {
                    edges.push(MachineCfgEdge { from: index, to: index + 1, kind: MachineCfgEdgeKind::Fallthrough });
                }
            }
            MachineTerminator::Jump { target } => {
                let op_index = block.op_end.saturating_sub(1);
                edges.push(MachineCfgEdge {
                    from: index,
                    to: machine_cfg_target_block(parsed, target, &label_to_block, index, op_index)?,
                    kind: MachineCfgEdgeKind::Jump,
                });
            }
            MachineTerminator::ConditionalBranch { target } => {
                let op_index = block.op_end.saturating_sub(1);
                edges.push(MachineCfgEdge {
                    from: index,
                    to: machine_cfg_target_block(parsed, target, &label_to_block, index, op_index)?,
                    kind: MachineCfgEdgeKind::ConditionalTaken,
                });
                if index + 1 < blocks.len() {
                    edges.push(MachineCfgEdge { from: index, to: index + 1, kind: MachineCfgEdgeKind::ConditionalFallthrough });
                }
            }
            MachineTerminator::Return => {}
        }
    }

    Ok(MachineCfg { blocks, edges })
}

fn validate_machine_block_coverage(parsed: &ParsedAssembly, cfg: &MachineCfg) -> Result<MachineBlockCoverage> {
    let executable_text_op_count = parsed.text_ops.iter().filter(|op| !matches!(&op.op, AsmOp::Label(_))).count();
    let mut covered = BTreeSet::new();

    for block in &cfg.blocks {
        if block.op_start >= block.op_end || block.op_end > parsed.text_ops.len() {
            return Err(CompileError::new(
                format!("machine block has invalid op range {}..{}", block.op_start, block.op_end),
                crate::error::Span::default(),
            ));
        }
        if !block_has_executable_ops(&parsed.text_ops[block.op_start..block.op_end]) {
            return Err(CompileError::new("machine block contains no executable instructions", crate::error::Span::default()));
        }
        for op_index in block.op_start..block.op_end {
            if matches!(&parsed.text_ops[op_index].op, AsmOp::Label(_)) {
                continue;
            }
            if !covered.insert(op_index) {
                return Err(CompileError::new(
                    format!("machine block coverage overlaps text op {}", op_index),
                    crate::error::Span::default(),
                ));
            }
        }
    }

    if covered.len() != executable_text_op_count {
        return Err(CompileError::new(
            format!("machine blocks cover {} executable text ops but assembly contains {}", covered.len(), executable_text_op_count),
            crate::error::Span::default(),
        ));
    }

    Ok(MachineBlockCoverage { executable_text_op_count, covered_text_op_count: covered.len() })
}

fn machine_layout_order(cfg: &MachineCfg) -> Result<MachineLayoutOrder> {
    let block_order = (0..cfg.blocks.len()).collect::<Vec<_>>();
    build_machine_layout_order(cfg, block_order)
}

fn build_machine_layout_order(cfg: &MachineCfg, block_order: Vec<usize>) -> Result<MachineLayoutOrder> {
    validate_machine_layout_order(cfg, &block_order)?;
    let mut byte_start = 0usize;
    let mut placed_blocks = Vec::with_capacity(block_order.len());
    for &block_index in &block_order {
        let block = &cfg.blocks[block_index];
        placed_blocks.push(MachinePlacedBlock { block_index, byte_start, byte_size: block.byte_size });
        byte_start = checked_layout_add(byte_start, block.byte_size)?;
    }
    Ok(MachineLayoutOrder { block_order, placed_blocks, text_size: byte_start })
}

fn validate_machine_layout_order(cfg: &MachineCfg, block_order: &[usize]) -> Result<()> {
    if block_order.len() != cfg.blocks.len() {
        return Err(CompileError::new(
            format!("machine layout order contains {} blocks but CFG contains {}", block_order.len(), cfg.blocks.len()),
            crate::error::Span::default(),
        ));
    }

    let mut seen = BTreeSet::new();
    for &block_index in block_order {
        if block_index >= cfg.blocks.len() {
            return Err(CompileError::new(
                format!("machine layout order references missing block {}", block_index),
                crate::error::Span::default(),
            ));
        }
        if !seen.insert(block_index) {
            return Err(CompileError::new(
                format!("machine layout order repeats block {}", block_index),
                crate::error::Span::default(),
            ));
        }
    }

    Ok(())
}

fn machine_label_to_block(parsed: &ParsedAssembly, blocks: &[MachineBlock]) -> HashMap<String, usize> {
    let mut label_to_block = HashMap::new();
    for (label, symbol) in &parsed.symbols {
        if symbol.section != SectionKind::Text {
            continue;
        }
        if let Some((block_index, _)) = blocks.iter().enumerate().find(|(_, block)| block.byte_start == symbol.offset) {
            label_to_block.insert(label.clone(), block_index);
        }
    }
    label_to_block
}

fn machine_cfg_target_block(
    parsed: &ParsedAssembly,
    target: &str,
    label_to_block: &HashMap<String, usize>,
    block_index: usize,
    op_index: usize,
) -> Result<usize> {
    label_to_block.get(target).copied().ok_or_else(|| {
        let error = CompileError::new(
            format!(
                "assembly branch target '{}' from machine block {} text op {} does not start a machine block",
                target, block_index, op_index
            ),
            crate::error::Span::default(),
        );
        parsed.text_ops.get(op_index).map_or(error.clone(), |op| op.provenance.attach(error))
    })
}

fn machine_block_call_targets(parsed: &ParsedAssembly, block: &MachineBlock) -> Vec<(usize, String)> {
    parsed.text_ops[block.op_start..block.op_end]
        .iter()
        .enumerate()
        .filter_map(|(index, op)| match &op.op {
            AsmOp::Instruction(Instruction::Call { label }) => Some((block.op_start + index, label.clone())),
            _ => None,
        })
        .collect()
}

fn unreachable_machine_block_count(parsed: &ParsedAssembly, cfg: &MachineCfg) -> usize {
    if cfg.blocks.is_empty() {
        return 0;
    }
    let label_to_block = machine_label_to_block(parsed, &cfg.blocks);
    let mut roots = parsed.entry_label.as_ref().and_then(|label| label_to_block.get(label).copied()).into_iter().collect::<Vec<_>>();
    if roots.is_empty() {
        roots.push(0);
    }
    let mut reachable = BTreeSet::new();
    let mut stack = roots;
    while let Some(block) = stack.pop() {
        if !reachable.insert(block) {
            continue;
        }
        for edge in cfg.edges.iter().filter(|edge| edge.from == block) {
            stack.push(edge.to);
        }
    }
    cfg.blocks.len().saturating_sub(reachable.len())
}

fn block_has_executable_ops(ops: &[LocatedAsmOp]) -> bool {
    ops.iter().any(|op| !matches!(&op.op, AsmOp::Label(_)))
}

fn build_machine_block(
    parsed: &ParsedAssembly,
    layouts: &[TextOpLayout],
    op_start: usize,
    op_end: usize,
    label: Option<String>,
) -> MachineBlock {
    let byte_start = layouts.get(op_start).map(|layout| layout.offset).unwrap_or(0);
    let byte_end =
        op_end.checked_sub(1).and_then(|last| layouts.get(last).map(|layout| layout.offset + layout.size)).unwrap_or(byte_start);
    let terminator =
        parsed.text_ops[op_start..op_end].iter().rev().find_map(instruction_terminator).unwrap_or(MachineTerminator::Fallthrough);
    MachineBlock { label, op_start, op_end, byte_start, byte_size: byte_end.saturating_sub(byte_start), terminator }
}

fn instruction_terminator(op: &LocatedAsmOp) -> Option<MachineTerminator> {
    match &op.op {
        AsmOp::Instruction(Instruction::Jump { label }) => Some(MachineTerminator::Jump { target: label.clone() }),
        AsmOp::Instruction(Instruction::Ret) => Some(MachineTerminator::Return),
        AsmOp::Instruction(inst) => {
            conditional_branch_parts(inst).map(|(_, _, label, _)| MachineTerminator::ConditionalBranch { target: label.to_string() })
        }
        _ => None,
    }
}

impl ParsedAssembly {
    fn layout_metrics(
        &self,
        layout: &SectionLayout,
        machine_cfg: &MachineCfg,
        machine_order: &MachineLayoutOrder,
        coverage: MachineBlockCoverage,
    ) -> Result<BackendLayoutMetrics> {
        let text_op_layouts = text_op_layouts(self)?;
        let text_size = self.text_size;
        let mut max_cond_branch_abs_distance = 0u64;
        for op_layout in text_op_layouts {
            let op = &self.text_ops[op_layout.op_index];
            let AsmOp::Instruction(inst) = &op.op else {
                continue;
            };
            if conditional_branch_parts(inst).is_none() {
                continue;
            };
            let pc = layout.text_user_base + op_layout.offset as u64;
            let target = branch_target(inst, self, layout).map_err(|error| op.provenance.attach(error))?;
            let distance = relative_offset(pc, target).map_err(|error| op.provenance.attach(error))?.unsigned_abs();
            max_cond_branch_abs_distance = max_cond_branch_abs_distance.max(distance);
        }
        let machine_block_count = machine_cfg.blocks.len();
        let max_machine_block_size = machine_cfg.blocks.iter().map(|block| block.byte_size).max().unwrap_or_default();
        let conditional_branch_block_count =
            machine_cfg.blocks.iter().filter(|block| matches!(block.terminator, MachineTerminator::ConditionalBranch { .. })).count();
        let labeled_machine_block_count = machine_cfg.blocks.iter().filter(|block| block.label.is_some()).count();
        let machine_cfg_edge_count = machine_cfg.edges.len();
        let machine_call_edge_count = machine_cfg.edges.iter().filter(|edge| edge.kind == MachineCfgEdgeKind::Call).count();
        let unreachable_machine_block_count = unreachable_machine_block_count(self, machine_cfg);
        let layout_order_block_count = machine_order.block_order.len();
        let layout_order_text_size = machine_order.text_size;
        let _covered_text_ops = machine_cfg.blocks.iter().map(|block| block.op_end.saturating_sub(block.op_start)).sum::<usize>();
        let _first_block_byte_start = machine_cfg.blocks.first().map(|block| block.byte_start).unwrap_or_default();
        Ok(BackendLayoutMetrics {
            text_size,
            rodata_size: self.section_size(SectionKind::Rodata),
            executable_text_op_count: coverage.executable_text_op_count,
            covered_text_op_count: coverage.covered_text_op_count,
            relaxed_branch_count: self.relaxed_text_branches.len(),
            max_cond_branch_abs_distance,
            machine_block_count,
            max_machine_block_size,
            conditional_branch_block_count,
            labeled_machine_block_count,
            machine_cfg_edge_count,
            machine_call_edge_count,
            unreachable_machine_block_count,
            layout_order_block_count,
            layout_order_text_size,
        })
    }
}

fn parse_section_directive(line: &str) -> Result<Option<SectionKind>> {
    if let Some(section) = line.strip_prefix(".section ") {
        return match section.trim() {
            ".text" => Ok(Some(SectionKind::Text)),
            ".rodata" => Ok(Some(SectionKind::Rodata)),
            other => Err(CompileError::new(format!("unsupported assembly section '{}'", other), crate::error::Span::default())),
        };
    }
    Ok(None)
}

fn parse_asm_op(line: &str) -> Result<AsmOp> {
    if let Some(value) = line.strip_prefix(".word ") {
        let value = parse_immediate(value.trim())?;
        return Ok(AsmOp::Word(
            u32::try_from(value).map_err(|_| {
                CompileError::new(format!("'.word' value '{}' does not fit u32", value), crate::error::Span::default())
            })?,
        ));
    }
    if let Some(value) = line.strip_prefix(".byte ") {
        let value = parse_immediate(value.trim())?;
        return Ok(AsmOp::Byte(
            u8::try_from(value)
                .map_err(|_| CompileError::new(format!("'.byte' value '{}' does not fit u8", value), crate::error::Span::default()))?,
        ));
    }
    if let Some(value) = line.strip_prefix(".ascii ") {
        return Ok(AsmOp::Ascii(parse_ascii_literal(value.trim())?));
    }
    if let Some(value) = line.strip_prefix(".align ") {
        let align_pow = parse_immediate(value.trim())?;
        if !(0..=16).contains(&align_pow) {
            return Err(CompileError::new(format!("unsupported .align value '{}'", align_pow), crate::error::Span::default()));
        }
        return Ok(AsmOp::Align(1usize << (align_pow as usize)));
    }
    Ok(AsmOp::Instruction(parse_instruction(line)?))
}

fn parse_instruction(line: &str) -> Result<Instruction> {
    let (opcode, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let opcode = opcode.trim();
    let args = args.trim();
    let args = if args.is_empty() { Vec::new() } else { args.split(',').map(|arg| arg.trim().to_string()).collect() };

    let expected = INSTRUCTION_OPERANDS.iter().find_map(|(mnemonic, operands)| (*mnemonic == opcode).then_some(*operands));
    if let Some(expected) = expected
        && (args.len() != expected || args.iter().any(String::is_empty))
    {
        return Err(CompileError::without_span(format!(
            "assembly instruction '{opcode}' expects exactly {expected} operands, received {}",
            args.len()
        )));
    }

    match opcode {
        "addi" => Ok(Instruction::Addi {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            imm: parse_immediate(arg(&args, 2)?)?,
        }),
        "add" => Ok(Instruction::Add {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "sub" => Ok(Instruction::Sub {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "and" => Ok(Instruction::And {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "andi" => Ok(Instruction::Andi {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            imm: parse_immediate(arg(&args, 2)?)?,
        }),
        "or" => Ok(Instruction::Or {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "xor" => Ok(Instruction::Xor {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "mul" => Ok(Instruction::Mul {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "mulhu" => Ok(Instruction::Mulhu {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "div" => Ok(Instruction::Div {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "divu" => Ok(Instruction::Divu {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "rem" => Ok(Instruction::Rem {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "remu" => Ok(Instruction::Remu {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "slt" => Ok(Instruction::Slt {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "sltu" => Ok(Instruction::Sltu {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "sgt" => Ok(Instruction::Sgt {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "xori" => Ok(Instruction::Xori {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            imm: parse_immediate(arg(&args, 2)?)?,
        }),
        "seqz" => Ok(Instruction::Seqz { rd: parse_register(arg(&args, 0)?)?, rs: parse_register(arg(&args, 1)?)? }),
        "snez" => Ok(Instruction::Snez { rd: parse_register(arg(&args, 0)?)?, rs: parse_register(arg(&args, 1)?)? }),
        "neg" => Ok(Instruction::Neg { rd: parse_register(arg(&args, 0)?)?, rs: parse_register(arg(&args, 1)?)? }),
        "ld" => {
            let (imm, rs1) = parse_memory_operand(arg(&args, 1)?)?;
            Ok(Instruction::Ld { rd: parse_register(arg(&args, 0)?)?, rs1, imm })
        }
        "lbu" => {
            let (imm, rs1) = parse_memory_operand(arg(&args, 1)?)?;
            Ok(Instruction::Lbu { rd: parse_register(arg(&args, 0)?)?, rs1, imm })
        }
        "sb" => {
            let (imm, rs1) = parse_memory_operand(arg(&args, 1)?)?;
            Ok(Instruction::Sb { rs2: parse_register(arg(&args, 0)?)?, rs1, imm })
        }
        "sh" => {
            let (imm, rs1) = parse_memory_operand(arg(&args, 1)?)?;
            Ok(Instruction::Sh { rs2: parse_register(arg(&args, 0)?)?, rs1, imm })
        }
        "sw" => {
            let (imm, rs1) = parse_memory_operand(arg(&args, 1)?)?;
            Ok(Instruction::Sw { rs2: parse_register(arg(&args, 0)?)?, rs1, imm })
        }
        "sd" => {
            let (imm, rs1) = parse_memory_operand(arg(&args, 1)?)?;
            Ok(Instruction::Sd { rs2: parse_register(arg(&args, 0)?)?, rs1, imm })
        }
        "slli" => Ok(Instruction::Slli {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            shamt: parse_immediate(arg(&args, 2)?)?,
        }),
        "srai" => Ok(Instruction::Srai {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            shamt: parse_immediate(arg(&args, 2)?)?,
        }),
        "srli" => Ok(Instruction::Srli {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            shamt: parse_immediate(arg(&args, 2)?)?,
        }),
        "rori" => Ok(Instruction::Rori {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            shamt: parse_immediate(arg(&args, 2)?)?,
        }),
        "roriw" => Ok(Instruction::Roriw {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            shamt: parse_immediate(arg(&args, 2)?)?,
        }),
        "sll" => Ok(Instruction::Sll {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "srl" => Ok(Instruction::Srl {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "sra" => Ok(Instruction::Sra {
            rd: parse_register(arg(&args, 0)?)?,
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 2)?)?,
        }),
        "li" => Ok(Instruction::Li { rd: parse_register(arg(&args, 0)?)?, imm: parse_li_immediate(arg(&args, 1)?)? }),
        "mv" => Ok(Instruction::Addi { rd: parse_register(arg(&args, 0)?)?, rs1: parse_register(arg(&args, 1)?)?, imm: 0 }),
        "la" => Ok(Instruction::La { rd: parse_register(arg(&args, 0)?)?, label: arg(&args, 1)?.to_string() }),
        "call" => Ok(Instruction::Call { label: arg(&args, 0)?.to_string() }),
        "j" => Ok(Instruction::Jump { label: arg(&args, 0)?.to_string() }),
        "bgt" => Ok(Instruction::Blt {
            rs1: parse_register(arg(&args, 1)?)?,
            rs2: parse_register(arg(&args, 0)?)?,
            label: arg(&args, 2)?.to_string(),
        }),
        "bgez" => Ok(Instruction::Bge { rs1: parse_register(arg(&args, 0)?)?, rs2: 0, label: arg(&args, 1)?.to_string() }),
        "beq" | "bne" | "blt" | "bge" | "bltu" | "bgeu" => {
            let rs1 = parse_register(arg(&args, 0)?)?;
            let rs2 = parse_register(arg(&args, 1)?)?;
            let label = arg(&args, 2)?.to_string();
            match opcode {
                "beq" => Ok(Instruction::Beq { rs1, rs2, label }),
                "bne" => Ok(Instruction::Bne { rs1, rs2, label }),
                "blt" => Ok(Instruction::Blt { rs1, rs2, label }),
                "bge" => Ok(Instruction::Bge { rs1, rs2, label }),
                "bltu" => Ok(Instruction::Bltu { rs1, rs2, label }),
                "bgeu" => Ok(Instruction::Bgeu { rs1, rs2, label }),
                _ => unreachable!("branch opcode matched above"),
            }
        }
        "beqz" => Ok(Instruction::Beqz { rs: parse_register(arg(&args, 0)?)?, label: arg(&args, 1)?.to_string() }),
        "bnez" => Ok(Instruction::Bnez { rs: parse_register(arg(&args, 0)?)?, label: arg(&args, 1)?.to_string() }),
        "ret" => Ok(Instruction::Ret),
        "ecall" => Ok(Instruction::Ecall),
        other => Err(CompileError::new(format!("unsupported assembly instruction '{}'", other), crate::error::Span::default())),
    }
}

#[derive(Debug, Clone, Copy)]
enum BranchSizeMode<'a> {
    Conservative,
    Exact(&'a BTreeSet<usize>),
}

fn branch_target(inst: &Instruction, parsed: &ParsedAssembly, layout: &SectionLayout) -> Result<u64> {
    if let Some((_, _, label, _)) = conditional_branch_parts(inst) {
        parsed.symbol_address(label, layout)
    } else {
        Err(CompileError::new("instruction is not a conditional branch", crate::error::Span::default()))
    }
}

fn conditional_branch_parts(inst: &Instruction) -> Option<(u8, u8, &str, u32)> {
    match inst {
        Instruction::Beq { rs1, rs2, label } => Some((*rs1, *rs2, label.as_str(), 0b000)),
        Instruction::Bne { rs1, rs2, label } => Some((*rs1, *rs2, label.as_str(), 0b001)),
        Instruction::Blt { rs1, rs2, label } => Some((*rs1, *rs2, label.as_str(), 0b100)),
        Instruction::Bge { rs1, rs2, label } => Some((*rs1, *rs2, label.as_str(), 0b101)),
        Instruction::Bltu { rs1, rs2, label } => Some((*rs1, *rs2, label.as_str(), 0b110)),
        Instruction::Bgeu { rs1, rs2, label } => Some((*rs1, *rs2, label.as_str(), 0b111)),
        Instruction::Beqz { rs, label } => Some((*rs, 0, label.as_str(), 0b000)),
        Instruction::Bnez { rs, label } => Some((*rs, 0, label.as_str(), 0b001)),
        _ => None,
    }
}

fn inverse_branch_funct3(funct3: u32) -> u32 {
    match funct3 {
        0b000 => 0b001,
        0b001 => 0b000,
        0b100 => 0b101,
        0b101 => 0b100,
        0b110 => 0b111,
        0b111 => 0b110,
        _ => unreachable!("unsupported branch funct3"),
    }
}

fn encode_instruction(
    out: &mut Vec<u8>,
    inst: &Instruction,
    pc: u64,
    parsed: &ParsedAssembly,
    layout: &SectionLayout,
    relaxed_branch: bool,
    immediate_plan: Option<&[immediate::Step]>,
) -> Result<()> {
    match inst {
        Instruction::Addi { rd, rs1, imm } => out.extend_from_slice(&encode_i_type(0x13, *rd, 0b000, *rs1, *imm)?.to_le_bytes()),
        Instruction::Add { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b000, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Sub { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b000, *rs1, *rs2, 0b0100000).to_le_bytes())
        }
        Instruction::And { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b111, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Andi { rd, rs1, imm } => out.extend_from_slice(&encode_i_type(0x13, *rd, 0b111, *rs1, *imm)?.to_le_bytes()),
        Instruction::Or { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b110, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Xor { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b100, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Mul { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b000, *rs1, *rs2, 0b0000001).to_le_bytes())
        }
        Instruction::Mulhu { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b011, *rs1, *rs2, 0b0000001).to_le_bytes())
        }
        Instruction::Div { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b100, *rs1, *rs2, 0b0000001).to_le_bytes())
        }
        Instruction::Divu { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b101, *rs1, *rs2, 0b0000001).to_le_bytes())
        }
        Instruction::Rem { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b110, *rs1, *rs2, 0b0000001).to_le_bytes())
        }
        Instruction::Remu { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b111, *rs1, *rs2, 0b0000001).to_le_bytes())
        }
        Instruction::Slt { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b010, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Sltu { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b011, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Sgt { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b010, *rs2, *rs1, 0b0000000).to_le_bytes())
        }
        Instruction::Xori { rd, rs1, imm } => out.extend_from_slice(&encode_i_type(0x13, *rd, 0b100, *rs1, *imm)?.to_le_bytes()),
        Instruction::Seqz { rd, rs } => out.extend_from_slice(&encode_i_type(0x13, *rd, 0b011, *rs, 1)?.to_le_bytes()),
        Instruction::Snez { rd, rs } => out.extend_from_slice(&encode_r_type(0x33, *rd, 0b011, 0, *rs, 0b0000000).to_le_bytes()),
        Instruction::Neg { rd, rs } => out.extend_from_slice(&encode_r_type(0x33, *rd, 0b000, 0, *rs, 0b0100000).to_le_bytes()),
        Instruction::Ld { rd, rs1, imm } => out.extend_from_slice(&encode_i_type(0x03, *rd, 0b011, *rs1, *imm)?.to_le_bytes()),
        Instruction::Lbu { rd, rs1, imm } => out.extend_from_slice(&encode_i_type(0x03, *rd, 0b100, *rs1, *imm)?.to_le_bytes()),
        Instruction::Sb { rs2, rs1, imm } => out.extend_from_slice(&encode_s_type(0x23, 0b000, *rs1, *rs2, *imm)?.to_le_bytes()),
        Instruction::Sh { rs2, rs1, imm } => out.extend_from_slice(&encode_s_type(0x23, 0b001, *rs1, *rs2, *imm)?.to_le_bytes()),
        Instruction::Sw { rs2, rs1, imm } => out.extend_from_slice(&encode_s_type(0x23, 0b010, *rs1, *rs2, *imm)?.to_le_bytes()),
        Instruction::Sd { rs2, rs1, imm } => out.extend_from_slice(&encode_s_type(0x23, 0b011, *rs1, *rs2, *imm)?.to_le_bytes()),
        Instruction::Slli { rd, rs1, shamt } => {
            if !(0..=63).contains(shamt) {
                return Err(CompileError::new("slli shift amount must be in 0..=63", crate::error::Span::default()));
            }
            out.extend_from_slice(&encode_i_type(0x13, *rd, 0b001, *rs1, *shamt)?.to_le_bytes());
        }
        Instruction::Srai { rd, rs1, shamt } => {
            if !(0..=63).contains(shamt) {
                return Err(CompileError::new("srai shift amount must be in 0..=63", crate::error::Span::default()));
            }
            let imm = (0b0100000_i64 << 5) | *shamt;
            out.extend_from_slice(&encode_i_type(0x13, *rd, 0b101, *rs1, imm)?.to_le_bytes());
        }
        Instruction::Srli { rd, rs1, shamt } => {
            if !(0..=63).contains(shamt) {
                return Err(CompileError::new("srli shift amount must be in 0..=63", crate::error::Span::default()));
            }
            out.extend_from_slice(&encode_i_type(0x13, *rd, 0b101, *rs1, *shamt)?.to_le_bytes());
        }
        Instruction::Rori { rd, rs1, shamt } => {
            if !(0..=63).contains(shamt) {
                return Err(CompileError::new("rori shift amount must be in 0..=63", crate::error::Span::default()));
            }
            let imm = (0b011000_i64 << 6) | *shamt;
            out.extend_from_slice(&encode_i_type(0x13, *rd, 0b101, *rs1, imm)?.to_le_bytes());
        }
        Instruction::Roriw { rd, rs1, shamt } => {
            if !(0..=31).contains(shamt) {
                return Err(CompileError::new("roriw shift amount must be in 0..=31", crate::error::Span::default()));
            }
            let imm = (0b0110000_i64 << 5) | *shamt;
            out.extend_from_slice(&encode_i_type(0x1b, *rd, 0b101, *rs1, imm)?.to_le_bytes());
        }
        Instruction::Sll { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b001, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Srl { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b101, *rs1, *rs2, 0b0000000).to_le_bytes())
        }
        Instruction::Sra { rd, rs1, rs2 } => {
            out.extend_from_slice(&encode_r_type(0x33, *rd, 0b101, *rs1, *rs2, 0b0100000).to_le_bytes())
        }
        Instruction::Li { rd, .. } => encode_immediate_steps(
            out,
            *rd,
            immediate_plan.ok_or_else(|| CompileError::without_span("immediate instruction has no frozen plan"))?,
        )?,
        Instruction::La { rd, label } => encode_address_sequence(out, *rd, pc, parsed.symbol_address(label, layout)?)?,
        Instruction::Call { label } => {
            let target = parsed.symbol_address(label, layout)?;
            encode_call_sequence(out, pc, target)?;
        }
        Instruction::Jump { label } => {
            let target = parsed.symbol_address(label, layout)?;
            out.extend_from_slice(&encode_j_type(0x6f, 0, relative_offset(pc, target)?)?.to_le_bytes());
        }
        Instruction::Beq { .. }
        | Instruction::Bne { .. }
        | Instruction::Blt { .. }
        | Instruction::Bge { .. }
        | Instruction::Bltu { .. }
        | Instruction::Bgeu { .. }
        | Instruction::Beqz { .. }
        | Instruction::Bnez { .. } => {
            let (rs1, rs2, label, funct3) = conditional_branch_parts(inst).expect("conditional branch parts");
            let target = parsed.symbol_address(label, layout)?;
            if relaxed_branch {
                out.extend_from_slice(&encode_b_type(0x63, inverse_branch_funct3(funct3), rs1, rs2, 8)?.to_le_bytes());
                out.extend_from_slice(&encode_j_type(0x6f, 0, relative_offset(pc + 4, target)?)?.to_le_bytes());
            } else {
                out.extend_from_slice(&encode_b_type(0x63, funct3, rs1, rs2, relative_offset(pc, target)?)?.to_le_bytes());
            }
        }
        Instruction::Ret => out.extend_from_slice(&encode_i_type(0x67, 0, 0b000, 1, 0)?.to_le_bytes()),
        Instruction::Ecall => out.extend_from_slice(&encode_ecall().to_le_bytes()),
    }
    Ok(())
}

/// Fixed two-instruction form for the start trampoline, whose size is part
/// of the entry ABI contract.
fn encode_fixed_li_sequence(out: &mut Vec<u8>, rd: u8, imm: i128) -> Result<()> {
    if let Some(signed) = li_signed_i64(imm)
        && li_fits_lui_addi_rv64(signed)
    {
        let (hi, lo) = split_hi_lo(signed)?;
        out.extend_from_slice(&encode_u_type(0x37, rd, hi)?.to_le_bytes());
        out.extend_from_slice(&encode_i_type(0x13, rd, 0b000, rd, lo)?.to_le_bytes());
        return Ok(());
    }
    encode_large_li_sequence(out, rd, li_bits(imm)?)
}

#[cfg(test)]
fn encode_li_sequence(out: &mut Vec<u8>, rd: u8, imm: i128) -> Result<()> {
    encode_immediate_steps(out, rd, &immediate::plan(imm)?)
}

fn encode_immediate_steps(out: &mut Vec<u8>, rd: u8, steps: &[immediate::Step]) -> Result<()> {
    for &step in steps {
        let word = match step {
            immediate::Step::AddFromZero(value) => encode_i_type(0x13, rd, 0b000, 0, value)?,
            immediate::Step::LoadUpper(value) => encode_u_type(0x37, rd, value)?,
            immediate::Step::ShiftLeft(value) => encode_i_type(0x13, rd, 0b001, rd, i64::from(value))?,
            immediate::Step::Add(value) => encode_i_type(0x13, rd, 0b000, rd, value)?,
            immediate::Step::ShiftRight(value) => encode_i_type(0x13, rd, 0b101, rd, i64::from(value))?,
        };
        out.extend_from_slice(&word.to_le_bytes());
    }
    Ok(())
}

fn encode_large_li_sequence(out: &mut Vec<u8>, rd: u8, bits: u64) -> Result<()> {
    let bytes = bits.to_be_bytes();
    out.extend_from_slice(&encode_i_type(0x13, rd, 0b000, 0, i64::from(bytes[0]))?.to_le_bytes());
    for byte in bytes.iter().skip(1) {
        out.extend_from_slice(&encode_i_type(0x13, rd, 0b001, rd, 8)?.to_le_bytes());
        out.extend_from_slice(&encode_i_type(0x13, rd, 0b000, rd, i64::from(*byte))?.to_le_bytes());
    }
    Ok(())
}

fn li_signed_i64(imm: i128) -> Option<i64> {
    i64::try_from(imm).ok()
}

fn li_bits(imm: i128) -> Result<u64> {
    if imm < i128::from(i64::MIN) || imm > i128::from(u64::MAX) {
        return Err(CompileError::new(format!("li immediate '{}' does not fit 64 bits", imm), crate::error::Span::default()));
    }
    if imm < 0 {
        Ok((imm as i64) as u64)
    } else {
        Ok(imm as u64)
    }
}

fn encode_address_sequence(out: &mut Vec<u8>, rd: u8, pc: u64, target: u64) -> Result<()> {
    let (hi, lo) = split_hi_lo(relative_offset(pc, target)?)?;
    out.extend_from_slice(&encode_u_type(0x17, rd, hi)?.to_le_bytes());
    out.extend_from_slice(&encode_i_type(0x13, rd, 0b000, rd, lo)?.to_le_bytes());
    Ok(())
}

fn encode_call_sequence(out: &mut Vec<u8>, pc: u64, target: u64) -> Result<()> {
    let (hi, lo) = split_hi_lo(relative_offset(pc, target)?)?;
    out.extend_from_slice(&encode_u_type(0x17, 1, hi)?.to_le_bytes());
    out.extend_from_slice(&encode_i_type(0x67, 1, 0b000, 1, lo)?.to_le_bytes());
    Ok(())
}

fn op_size(
    op: &AsmOp,
    current_offset: usize,
    section: SectionKind,
    op_index: usize,
    branch_size_mode: BranchSizeMode<'_>,
) -> Result<usize> {
    let size = match op {
        AsmOp::Label(_) => 0,
        AsmOp::Instruction(Instruction::Li { imm, .. }) => li_sequence_size(*imm)?,
        AsmOp::Instruction(Instruction::La { .. }) => 8,
        AsmOp::Instruction(Instruction::Call { .. }) => 8,
        AsmOp::Instruction(
            Instruction::Beq { .. }
            | Instruction::Bne { .. }
            | Instruction::Blt { .. }
            | Instruction::Bge { .. }
            | Instruction::Bltu { .. }
            | Instruction::Bgeu { .. }
            | Instruction::Beqz { .. }
            | Instruction::Bnez { .. },
        ) => match branch_size_mode {
            BranchSizeMode::Conservative => 8,
            BranchSizeMode::Exact(relaxed) if section == SectionKind::Text && relaxed.contains(&op_index) => 8,
            BranchSizeMode::Exact(_) => 4,
        },
        AsmOp::Instruction(_) => 4,
        AsmOp::Word(_) => 4,
        AsmOp::Byte(_) => 1,
        AsmOp::Ascii(bytes) => bytes.len(),
        AsmOp::Align(bytes) => {
            let origin = if section == SectionKind::Text { START_TRAMPOLINE_SIZE } else { 0 };
            let position = checked_layout_add(origin, current_offset)?;
            checked_align_up(position, *bytes)? - position
        }
    };
    Ok(size)
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiForm {
    /// `addi rd, zero, imm` for a signed 12-bit immediate.
    Addi,
    /// `lui rd, imm >> 12` when the low 12 bits are zero.
    Lui,
    /// `lui` + `addi`.
    LuiAddi,
    /// Byte-by-byte construction for wide immediates.
    Large,
}

#[cfg(test)]
fn li_form(imm: i128) -> LiForm {
    let Some(signed) = li_signed_i64(imm) else {
        return LiForm::Large;
    };
    if (-2048..=2047).contains(&signed) {
        return LiForm::Addi;
    }
    if signed & 0xfff == 0 {
        let hi = signed >> 12;
        if (-0x80000..=0x7ffff).contains(&hi) {
            return LiForm::Lui;
        }
    }
    if li_fits_lui_addi_rv64(signed) {
        LiForm::LuiAddi
    } else {
        LiForm::Large
    }
}

pub(super) fn li_sequence_size(imm: i128) -> Result<usize> {
    Ok(immediate::plan(imm)?.len() * 4)
}

fn write_elf_header(
    out: &mut [u8],
    entry: u64,
    program_header_count: u16,
    section_header_offset: u64,
    section_header_count: u16,
    section_name_index: u16,
) -> Result<()> {
    if out.len() != ELF_HEADER_SIZE {
        return Err(CompileError::new("invalid ELF header buffer size", crate::error::Span::default()));
    }
    out.fill(0);
    out[0..4].copy_from_slice(b"\x7fELF");
    out[4] = 2;
    out[5] = 1;
    out[6] = 1;
    out[16..18].copy_from_slice(&2u16.to_le_bytes());
    out[18..20].copy_from_slice(&243u16.to_le_bytes());
    out[20..24].copy_from_slice(&1u32.to_le_bytes());
    out[24..32].copy_from_slice(&entry.to_le_bytes());
    out[32..40].copy_from_slice(&(ELF_HEADER_SIZE as u64).to_le_bytes());
    out[40..48].copy_from_slice(&section_header_offset.to_le_bytes());
    out[48..52].copy_from_slice(&0u32.to_le_bytes());
    out[52..54].copy_from_slice(&(ELF_HEADER_SIZE as u16).to_le_bytes());
    out[54..56].copy_from_slice(&(ELF_PROGRAM_HEADER_SIZE as u16).to_le_bytes());
    out[56..58].copy_from_slice(&program_header_count.to_le_bytes());
    out[58..60].copy_from_slice(&(ELF_SECTION_HEADER_SIZE as u16).to_le_bytes());
    out[60..62].copy_from_slice(&section_header_count.to_le_bytes());
    out[62..64].copy_from_slice(&section_name_index.to_le_bytes());
    Ok(())
}

fn write_section_header(
    out: &mut [u8],
    name_offset: u32,
    section_type: u32,
    flags: u64,
    address: u64,
    offset: u64,
    size: u64,
    alignment: u64,
) -> Result<()> {
    if out.len() != ELF_SECTION_HEADER_SIZE {
        return Err(CompileError::new("invalid ELF section header buffer size", crate::error::Span::default()));
    }
    out.fill(0);
    out[0..4].copy_from_slice(&name_offset.to_le_bytes());
    out[4..8].copy_from_slice(&section_type.to_le_bytes());
    out[8..16].copy_from_slice(&flags.to_le_bytes());
    out[16..24].copy_from_slice(&address.to_le_bytes());
    out[24..32].copy_from_slice(&offset.to_le_bytes());
    out[32..40].copy_from_slice(&size.to_le_bytes());
    out[48..56].copy_from_slice(&alignment.to_le_bytes());
    Ok(())
}

fn write_segment_header(elf: &mut [u8], index: usize, flags: u32, offset: usize, vaddr: u64, size: usize) -> Result<()> {
    let start = checked_layout_add(ELF_HEADER_SIZE, index * ELF_PROGRAM_HEADER_SIZE)?;
    let end = checked_layout_add(start, ELF_PROGRAM_HEADER_SIZE)?;
    write_program_header(&mut elf[start..end], flags, offset as u64, vaddr, size as u64, size as u64)
}

fn write_program_header(out: &mut [u8], flags: u32, offset: u64, vaddr: u64, file_size: u64, memory_size: u64) -> Result<()> {
    if out.len() != ELF_PROGRAM_HEADER_SIZE {
        return Err(CompileError::new("invalid ELF program header buffer size", crate::error::Span::default()));
    }
    out.fill(0);
    out[0..4].copy_from_slice(&1u32.to_le_bytes());
    out[4..8].copy_from_slice(&flags.to_le_bytes());
    out[8..16].copy_from_slice(&offset.to_le_bytes());
    out[16..24].copy_from_slice(&vaddr.to_le_bytes());
    out[24..32].copy_from_slice(&vaddr.to_le_bytes());
    out[32..40].copy_from_slice(&file_size.to_le_bytes());
    out[40..48].copy_from_slice(&memory_size.to_le_bytes());
    out[48..56].copy_from_slice(&(ELF_SEGMENT_ALIGN as u64).to_le_bytes());
    Ok(())
}

pub(super) fn strip_comment(line: &str) -> Option<&str> {
    let mut in_string = false;
    let mut escape = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' if !escape => in_string = !in_string,
            '#' if !in_string => return Some(line[..idx].trim()),
            '\\' if in_string => {
                escape = !escape;
                continue;
            }
            _ => {}
        }
        escape = false;
    }
    let trimmed = line.trim();
    (!trimmed.is_empty()).then_some(trimmed)
}

fn parse_ascii_literal(value: &str) -> Result<Vec<u8>> {
    let Some(inner) = value.strip_prefix('"').and_then(|value| value.strip_suffix('"')) else {
        return Err(CompileError::new(format!("invalid .ascii literal '{}'", value), crate::error::Span::default()));
    };

    let mut out = Vec::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.extend_from_slice(ch.to_string().as_bytes());
            continue;
        }

        let escaped = chars
            .next()
            .ok_or_else(|| CompileError::new("unterminated escape sequence in .ascii literal", crate::error::Span::default()))?;
        match escaped {
            'n' => out.push(b'\n'),
            'r' => out.push(b'\r'),
            't' => out.push(b'\t'),
            '\\' => out.push(b'\\'),
            '"' => out.push(b'"'),
            'x' => {
                let hi = chars
                    .next()
                    .ok_or_else(|| CompileError::new("incomplete hex escape in .ascii literal", crate::error::Span::default()))?;
                let lo = chars
                    .next()
                    .ok_or_else(|| CompileError::new("incomplete hex escape in .ascii literal", crate::error::Span::default()))?;
                let hex = format!("{}{}", hi, lo);
                let byte = u8::from_str_radix(&hex, 16)
                    .map_err(|_| CompileError::new(format!("invalid hex escape '\\x{}'", hex), crate::error::Span::default()))?;
                out.push(byte);
            }
            other => {
                return Err(CompileError::new(
                    format!("unsupported escape sequence '\\{}' in .ascii literal", other),
                    crate::error::Span::default(),
                ));
            }
        }
    }

    Ok(out)
}

fn parse_memory_operand(value: &str) -> Result<(i64, u8)> {
    let (imm, base) = memory_operand_offset_and_base(value)
        .ok_or_else(|| CompileError::new(format!("invalid memory operand '{}'", value), crate::error::Span::default()))?;
    let rs1 = parse_register(base)?;
    Ok((imm, rs1))
}

pub(super) fn memory_operand_offset_and_base(value: &str) -> Option<(i64, &str)> {
    let value = value.trim();
    let open = value.find('(')?;
    let close = value.rfind(')')?;
    if open >= close || close + 1 != value.len() || value[open + 1..close].contains(['(', ')']) {
        return None;
    }
    let offset = parse_immediate(value[..open].trim()).ok()?;
    let base = value[open + 1..close].trim();
    (!base.is_empty()).then_some((offset, base))
}

pub(super) fn small_signed_immediate(value: i64) -> bool {
    (-2048..=2047).contains(&value)
}

pub(super) fn scratch_register_avoiding(registers: &[&str]) -> Option<&'static str> {
    for candidate in ["t6", "t5", "t3", "t2", "t1", "t0"] {
        let candidate_id = parse_register(candidate).expect("scratch register name should be valid");
        if registers.iter().all(|register| parse_register(register).ok() != Some(candidate_id)) {
            return Some(candidate);
        }
    }
    None
}

pub(super) fn parse_register(name: &str) -> Result<u8> {
    let reg = match name {
        "zero" | "x0" => 0,
        "ra" | "x1" => 1,
        "sp" | "x2" => 2,
        "gp" | "x3" => 3,
        "tp" | "x4" => 4,
        "t0" | "x5" => 5,
        "t1" | "x6" => 6,
        "t2" | "x7" => 7,
        "s0" | "fp" | "x8" => 8,
        "s1" | "x9" => 9,
        "a0" | "x10" => 10,
        "a1" | "x11" => 11,
        "a2" | "x12" => 12,
        "a3" | "x13" => 13,
        "a4" | "x14" => 14,
        "a5" | "x15" => 15,
        "a6" | "x16" => 16,
        "a7" | "x17" => 17,
        "s2" | "x18" => 18,
        "s3" | "x19" => 19,
        "s4" | "x20" => 20,
        "s5" | "x21" => 21,
        "s6" | "x22" => 22,
        "s7" | "x23" => 23,
        "s8" | "x24" => 24,
        "s9" | "x25" => 25,
        "s10" | "x26" => 26,
        "s11" | "x27" => 27,
        "t3" | "x28" => 28,
        "t4" | "x29" => 29,
        "t5" | "x30" => 30,
        "t6" | "x31" => 31,
        other => return Err(CompileError::new(format!("unknown register '{}'", other), crate::error::Span::default())),
    };
    Ok(reg)
}

pub(super) fn parse_immediate(value: &str) -> Result<i64> {
    if let Some(hex) = value.strip_prefix("-0x") {
        return i64::from_str_radix(hex, 16)
            .map(|value| -value)
            .map_err(|_| CompileError::new(format!("invalid immediate '{}'", value), crate::error::Span::default()));
    }
    if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("+0x")) {
        return i64::from_str_radix(hex, 16)
            .map_err(|_| CompileError::new(format!("invalid immediate '{}'", value), crate::error::Span::default()));
    }
    value.parse::<i64>().map_err(|_| CompileError::new(format!("invalid immediate '{}'", value), crate::error::Span::default()))
}

fn parse_li_immediate(value: &str) -> Result<i128> {
    if let Some(hex) = value.strip_prefix("-0x") {
        let parsed = i128::from_str_radix(hex, 16)
            .map_err(|_| CompileError::new(format!("invalid immediate '{}'", value), crate::error::Span::default()))?;
        return validate_li_immediate(-parsed, value);
    }
    if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("+0x")) {
        let parsed = u128::from_str_radix(hex, 16)
            .map_err(|_| CompileError::new(format!("invalid immediate '{}'", value), crate::error::Span::default()))?;
        if parsed <= u128::from(u64::MAX) {
            return Ok(parsed as i128);
        }
        return Err(CompileError::new(format!("li immediate '{}' does not fit 64 bits", value), crate::error::Span::default()));
    }
    if value.starts_with('-') {
        let parsed = value
            .parse::<i128>()
            .map_err(|_| CompileError::new(format!("invalid immediate '{}'", value), crate::error::Span::default()))?;
        validate_li_immediate(parsed, value)
    } else {
        value
            .parse::<u128>()
            .map_err(|_| CompileError::new(format!("invalid immediate '{}'", value), crate::error::Span::default()))
            .and_then(|parsed| {
                if parsed <= u128::from(u64::MAX) {
                    Ok(parsed as i128)
                } else {
                    Err(CompileError::new(format!("li immediate '{}' does not fit 64 bits", value), crate::error::Span::default()))
                }
            })
    }
}

fn validate_li_immediate(parsed: i128, source: &str) -> Result<i128> {
    if (i64::MIN as i128..=u64::MAX as i128).contains(&parsed) {
        Ok(parsed)
    } else {
        Err(CompileError::new(format!("li immediate '{}' does not fit 64 bits", source), crate::error::Span::default()))
    }
}

fn arg(args: &[String], index: usize) -> Result<&str> {
    args.get(index)
        .map(|value| value.as_str())
        .ok_or_else(|| CompileError::new("malformed assembly instruction", crate::error::Span::default()))
}

fn encode_r_type(opcode: u32, rd: u8, funct3: u32, rs1: u8, rs2: u8, funct7: u32) -> u32 {
    (funct7 << 25) | ((rs2 as u32) << 20) | ((rs1 as u32) << 15) | (funct3 << 12) | ((rd as u32) << 7) | opcode
}

fn encode_i_type(opcode: u32, rd: u8, funct3: u32, rs1: u8, imm: i64) -> Result<u32> {
    let imm = encode_signed_bits(imm, 12)?;
    Ok((imm << 20) | ((rs1 as u32) << 15) | (funct3 << 12) | ((rd as u32) << 7) | opcode)
}

fn encode_s_type(opcode: u32, funct3: u32, rs1: u8, rs2: u8, imm: i64) -> Result<u32> {
    let imm = encode_signed_bits(imm, 12)?;
    let imm_lo = imm & 0x1f;
    let imm_hi = (imm >> 5) & 0x7f;
    Ok((imm_hi << 25) | ((rs2 as u32) << 20) | ((rs1 as u32) << 15) | (funct3 << 12) | (imm_lo << 7) | opcode)
}

fn encode_b_type(opcode: u32, funct3: u32, rs1: u8, rs2: u8, imm: i64) -> Result<u32> {
    if imm % 2 != 0 {
        return Err(CompileError::new("branch target is not 2-byte aligned", crate::error::Span::default()));
    }
    let imm = encode_signed_bits(imm, 13)?;
    let bit12 = (imm >> 12) & 0x1;
    let bits10_5 = (imm >> 5) & 0x3f;
    let bits4_1 = (imm >> 1) & 0xf;
    let bit11 = (imm >> 11) & 0x1;
    Ok((bit12 << 31)
        | (bits10_5 << 25)
        | ((rs2 as u32) << 20)
        | ((rs1 as u32) << 15)
        | (funct3 << 12)
        | (bits4_1 << 8)
        | (bit11 << 7)
        | opcode)
}

/// A U-type immediate is the signed high part of a 32-bit value. A value
/// outside the twenty-bit range would lose its top bits silently and encode
/// another address.
fn encode_u_type(opcode: u32, rd: u8, imm: i64) -> Result<u32> {
    if !(-0x80000..=0x7ffff).contains(&imm) {
        return Err(CompileError::new(format!("lui/auipc immediate '{imm}' does not fit 20 bits"), crate::error::Span::default()));
    }
    Ok((((imm as i32 as u32) & 0x000f_ffff) << 12) | ((rd as u32) << 7) | opcode)
}

fn encode_j_type(opcode: u32, rd: u8, imm: i64) -> Result<u32> {
    if imm % 2 != 0 {
        return Err(CompileError::new("jump target is not 2-byte aligned", crate::error::Span::default()));
    }
    let imm = encode_signed_bits(imm, 21)?;
    let bit20 = (imm >> 20) & 0x1;
    let bits10_1 = (imm >> 1) & 0x3ff;
    let bit11 = (imm >> 11) & 0x1;
    let bits19_12 = (imm >> 12) & 0xff;
    Ok((bit20 << 31) | (bits10_1 << 21) | (bit11 << 20) | (bits19_12 << 12) | ((rd as u32) << 7) | opcode)
}

fn encode_ecall() -> u32 {
    0x0000_0073
}

fn encode_signed_bits(value: i64, bits: u32) -> Result<u32> {
    if !signed_bits_fit(value, bits) {
        return Err(CompileError::new(
            format!("immediate '{}' does not fit {}-bit signed field", value, bits),
            crate::error::Span::default(),
        ));
    }
    Ok((value as i32 as u32) & ((1u32 << bits) - 1))
}

fn signed_bits_fit(value: i64, bits: u32) -> bool {
    let min = -(1i64 << (bits - 1));
    let max = (1i64 << (bits - 1)) - 1;
    value >= min && value <= max
}

fn split_hi_lo(value: i64) -> Result<(i64, i64)> {
    if !li_fits_lui_addi_rv64(value) {
        return Err(CompileError::new(
            format!("value '{}' is outside the supported RV64 LUI/ADDI immediate range", value),
            crate::error::Span::default(),
        ));
    }
    let adjusted = value.checked_add(0x800).ok_or_else(|| {
        CompileError::new(format!("value '{}' overflowed while splitting its immediate", value), crate::error::Span::default())
    })?;
    let hi = adjusted >> 12;
    let lo = value - (hi << 12);
    if !(-2048..=2047).contains(&lo) {
        return Err(CompileError::new(format!("low immediate '{}' is out of range after split", lo), crate::error::Span::default()));
    }
    Ok((hi, lo))
}

fn li_fits_lui_addi_rv64(value: i64) -> bool {
    if !(i32::MIN as i64..=i32::MAX as i64).contains(&value) {
        return false;
    }
    let hi = (value + 0x800) >> 12;
    (-0x80000..=0x7ffff).contains(&hi)
}

fn relative_offset(pc: u64, target: u64) -> Result<i64> {
    i64::try_from(target as i128 - pc as i128)
        .map_err(|_| CompileError::new("relative offset overflowed i64", crate::error::Span::default()))
}

/// Rounds `value` up to `align`. Saturating: an offset near `usize::MAX` must
/// not wrap to a small address.
pub(super) const fn align_up(value: usize, align: usize) -> usize {
    if align <= 1 {
        return value;
    }
    value.saturating_add(align - 1) & !(align - 1)
}

pub(super) const fn align_frame(value: usize) -> usize {
    align_up(if value < 16 { 16 } else { value }, 16)
}

pub(super) fn is_min_call(func: &str) -> bool {
    matches!(func, "min" | "math_min" | "__math_min")
}

pub(super) fn is_runtime_header_u64_call(helper: RuntimeHelper) -> bool {
    matches!(
        helper,
        RuntimeHelper::EnvCurrentTimepoint
            | RuntimeHelper::CkbHeaderEpochNumber
            | RuntimeHelper::CkbHeaderEpochStartBlockNumber
            | RuntimeHelper::CkbHeaderEpochLength
            | RuntimeHelper::CkbHeaderDepEpochNumber
            | RuntimeHelper::CkbHeaderDepEpochStartBlockNumber
            | RuntimeHelper::CkbHeaderDepEpochLength
            | RuntimeHelper::CkbHeaderDepBlockNumber
            | RuntimeHelper::CkbHeaderDepTimestampMillis
            | RuntimeHelper::CkbInputSince
    )
}

pub(super) fn ckb_source_name(source: u64) -> &'static str {
    match source {
        CKB_SOURCE_INPUT => "Input",
        CKB_SOURCE_OUTPUT => "Output",
        CKB_SOURCE_CELL_DEP => "CellDep",
        CKB_SOURCE_HEADER_DEP => "HeaderDep",
        CKB_SOURCE_GROUP_INPUT => "GroupInput",
        CKB_SOURCE_GROUP_OUTPUT => "GroupOutput",
        source if source == (CKB_SOURCE_GROUP_FLAG | CKB_SOURCE_INPUT) => "GroupInput",
        source if source == (CKB_SOURCE_GROUP_FLAG | CKB_SOURCE_OUTPUT) => "GroupOutput",
        source if source == (CKB_SOURCE_GROUP_FLAG | CKB_SOURCE_CELL_DEP) => "GroupCellDep",
        source if source == (CKB_SOURCE_GROUP_FLAG | CKB_SOURCE_HEADER_DEP) => "GroupHeaderDep",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(feature = "vm-runner")]
    fn low_mask_encoding_saves_one_executed_instruction_per_materialization() {
        use ckb_vm::{
            cost_model::estimate_cycles, machine::VERSION2, Bytes, DefaultCoreMachine, DefaultMachineBuilder, DefaultMachineRunner,
            SparseMemory, SupportMachine, TraceMachine, WXorXMemory, ISA_B, ISA_IMC, ISA_MOP,
        };

        let mut encoded = Vec::new();
        encode_li_sequence(&mut encoded, 5, 0x7fff_ffff).unwrap();
        assert_eq!(encoded, [0xfff0_0293u32.to_le_bytes(), 0x0212_d293u32.to_le_bytes()].concat());
        assert_eq!(li_sequence_size(0x7fff_ffff).expect("valid low-mask immediate"), encoded.len());

        let execute = |count: usize, previous: bool| {
            let mut lines = vec![".section .text".into(), ".global entry".into(), "entry:".into()];
            for _ in 0..count {
                if previous {
                    // Exact 0.31 expansion for this literal, kept explicit so
                    // this control cannot call the new immediate planner.
                    lines.extend(["addi t0, zero, 1".into(), "slli t0, t0, 31".into(), "addi t0, t0, -1".into()]);
                } else {
                    lines.push("li t0, 2147483647".into());
                }
                lines.extend(["la t1, expected".into(), "ld t2, 0(t1)".into(), "bne t0, t2, failed".into()]);
            }
            lines.extend([
                "li a0, 0".into(),
                "ret".into(),
                "failed:".into(),
                "li a0, 1".into(),
                "ret".into(),
                ".section .rodata".into(),
                ".align 3".into(),
                "expected:".into(),
                ".word 2147483647".into(),
                ".word 0".into(),
            ]);
            let elf = assemble_elf_internal(&lines).unwrap();
            let bytes = elf.len();
            type Machine = TraceMachine<DefaultCoreMachine<u64, WXorXMemory<SparseMemory<u64>>>>;
            let core =
                <<Machine as DefaultMachineRunner>::Inner as SupportMachine>::new(ISA_IMC | ISA_B | ISA_MOP, VERSION2, 1_000_000);
            let mut machine = Machine::new(DefaultMachineBuilder::new(core).instruction_cycle_func(Box::new(estimate_cycles)).build());
            machine.load_program(&Bytes::from(elf), std::iter::empty::<std::result::Result<Bytes, ckb_vm::Error>>()).unwrap();
            assert_eq!(machine.run().unwrap(), 0, "each constructed value equals independent read-only data");
            (bytes, machine.machine.cycles())
        };
        for count in [1, 8, 64] {
            let (old_bytes, old_cycles) = execute(count, true);
            let (new_bytes, new_cycles) = execute(count, false);
            assert_eq!(old_cycles - new_cycles, count as u64);
            assert!(new_bytes <= old_bytes, "whole ELF padding may absorb a local four-byte saving");
            eprintln!("[low-mask] {count} sites: ELF {old_bytes}->{new_bytes} bytes; VM {old_cycles}->{new_cycles} cycles");
        }
    }

    #[test]
    #[cfg(feature = "vm-runner")]
    fn immediate_plans_execute_in_ckb_vm_with_relaxed_branches_and_zero_destination() {
        use ckb_vm::{
            cost_model::estimate_cycles, machine::VERSION2, Bytes, DefaultCoreMachine, DefaultMachineBuilder, DefaultMachineRunner,
            SparseMemory, SupportMachine, TraceMachine, WXorXMemory, ISA_B, ISA_IMC, ISA_MOP,
        };
        let mut values = vec![
            0u64,
            2047,
            2048,
            (-2048i64) as u64,
            (-2049i64) as u64,
            0x7fff_f7ff,
            0x7fff_f800,
            0x7fff_ffff,
            0x8000_0000,
            1 << 56,
            1 << 63,
            u64::MAX,
        ];
        let mut state = 0x6d75_a6e7_c4a4_ec17u64;
        for width in 1..64 {
            let mask = (1u64 << width) - 1;
            values.extend([mask - 1, mask, mask + 1, !mask]);
        }
        for _ in 0..512 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            values.push(state);
        }
        let mut lines = vec![".section .text".into(), ".global entry".into(), "entry:".into()];
        for (index, value) in values.iter().enumerate() {
            lines.extend([
                format!("li t0, {value}"),
                format!("la t1, expected_{index}"),
                "ld t2, 0(t1)".into(),
                "bne t0, t2, failed".into(),
                format!("li zero, {value}"),
                "bnez zero, failed".into(),
            ]);
        }
        lines.extend(["li a0, 0".into(), "ret".into(), "failed:".into(), "li a0, 1".into(), "ret".into(), ".section .rodata".into()]);
        for (index, value) in values.iter().enumerate() {
            lines.extend([
                ".align 3".into(),
                format!("expected_{index}:"),
                format!(".word {}", *value as u32),
                format!(".word {}", value >> 32),
            ]);
        }
        let elf = assemble_elf_internal(&lines).expect("immediate VM fixture with far branches");
        type Machine = TraceMachine<DefaultCoreMachine<u64, WXorXMemory<SparseMemory<u64>>>>;
        let core = <<Machine as DefaultMachineRunner>::Inner as SupportMachine>::new(ISA_IMC | ISA_B | ISA_MOP, VERSION2, 10_000_000);
        let mut machine = Machine::new(DefaultMachineBuilder::new(core).instruction_cycle_func(Box::new(estimate_cycles)).build());
        machine.load_program(&Bytes::from(elf), std::iter::empty::<std::result::Result<Bytes, ckb_vm::Error>>()).unwrap();
        assert_eq!(machine.run().unwrap(), 0, "encoded RV64 immediates must equal independent .rodata values");
        assert_eq!(START_TRAMPOLINE_SIZE, 20);
        assert!(li_sequence_size(1 << 56).expect("valid immediate") <= 8);
    }

    fn assert_generated_assembly_error(error: &CompileError, expected_line: usize, expected_message: &str) {
        assert!(error.message.contains(expected_message), "unexpected diagnostic: {}", error.message);
        assert!(
            error.message.contains(&format!("generated assembly line {}", expected_line)),
            "diagnostic must name the generated line: {}",
            error.message
        );
        assert_eq!(error.span.line, 0, "generated assembly provenance must not masquerade as a CellScript source span");
        let provenance = error
            .details
            .as_ref()
            .and_then(|details| details.get("generated_assembly"))
            .expect("generated assembly diagnostics must expose structured provenance");
        assert_eq!(provenance["kind"], "generated_assembly");
        assert_eq!(provenance["line"], expected_line);
        assert!(provenance["text"].as_str().is_some_and(|text| !text.is_empty()));
        assert!(provenance["section"].as_str().is_some());
        assert!(provenance["op_index"].as_u64().is_some());
    }

    #[test]
    fn generated_assembly_context_cannot_be_spoofed_by_prose_or_replaced_by_outer_context() {
        let inner = GeneratedAssemblyProvenance { line: 7, text: "unknown t0".into(), section: SectionKind::Text, op_index: 3 };
        let outer = GeneratedAssemblyProvenance { line: 12, text: ".word 0".into(), section: SectionKind::Rodata, op_index: 5 };
        let mut error = inner.attach(CompileError::without_span("generated assembly line 999: misleading original text"));
        assert!(error.message.starts_with("generated assembly line 7: generated assembly line 999:"));
        error.message = "translated diagnostic".into();
        let error = outer.attach(error);
        assert_eq!(error.message, "translated diagnostic");
        let context = &error.details.as_ref().unwrap()["generated_assembly"];
        assert_eq!(context["line"], 7);
        assert_eq!(context["text"], "unknown t0");
        assert_eq!(context["section"], ".text");
        assert_eq!(context["op_index"], 3);
    }

    const INTENTIONALLY_UNSUPPORTED_INTERNAL_ASSEMBLER_MNEMONICS: &[(&str, &str)] = &[
        ("addiw", "addiw a0, a0, 1"),
        ("addw", "addw a0, a0, a1"),
        ("amoadd.w", "amoadd.w a0, a1, (a2)"),
        ("auipc", "auipc a0, 0"),
        ("ble", "ble a0, a1, target"),
        ("bleu", "bleu a0, a1, target"),
        ("blez", "blez a0, target"),
        ("bgtu", "bgtu a0, a1, target"),
        ("bgtz", "bgtz a0, target"),
        ("bltz", "bltz a0, target"),
        ("c.nop", "c.nop"),
        ("csrr", "csrr a0, cycle"),
        ("fence", "fence"),
        ("flw", "flw fa0, 0(sp)"),
        ("jal", "jal ra, target"),
        ("jalr", "jalr zero, 0(ra)"),
        ("jr", "jr ra"),
        ("lb", "lb a0, 0(sp)"),
        ("lh", "lh a0, 0(sp)"),
        ("lhu", "lhu a0, 0(sp)"),
        ("lui", "lui a0, 1"),
        ("lw", "lw a0, 0(sp)"),
        ("lwu", "lwu a0, 0(sp)"),
        ("nop", "nop"),
        ("not", "not a0, a1"),
        ("ori", "ori a0, a0, 1"),
        ("slti", "slti a0, a0, 1"),
        ("sltiu", "sltiu a0, a0, 1"),
        ("subw", "subw a0, a0, a1"),
        ("tail", "tail target"),
    ];

    #[derive(Debug)]
    struct TestProgramHeader {
        p_type: u32,
        flags: u32,
        offset: u64,
        vaddr: u64,
        file_size: u64,
        memory_size: u64,
    }

    fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
        let mut raw = [0u8; 2];
        raw.copy_from_slice(&bytes[offset..offset + 2]);
        u16::from_le_bytes(raw)
    }

    fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
        let mut raw = [0u8; 4];
        raw.copy_from_slice(&bytes[offset..offset + 4]);
        u32::from_le_bytes(raw)
    }

    fn read_u64_le(bytes: &[u8], offset: usize) -> u64 {
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&bytes[offset..offset + 8]);
        u64::from_le_bytes(raw)
    }

    fn elf_program_headers(elf: &[u8]) -> Vec<TestProgramHeader> {
        assert!(elf.starts_with(b"\x7fELF"), "expected ELF magic");
        let phoff = usize::try_from(read_u64_le(elf, 32)).expect("program header offset should fit usize");
        let phentsize = usize::from(read_u16_le(elf, 54));
        let phnum = usize::from(read_u16_le(elf, 56));
        assert_eq!(phentsize, ELF_PROGRAM_HEADER_SIZE);

        (0..phnum)
            .map(|index| {
                let offset = phoff + index * phentsize;
                TestProgramHeader {
                    p_type: read_u32_le(elf, offset),
                    flags: read_u32_le(elf, offset + 4),
                    offset: read_u64_le(elf, offset + 8),
                    vaddr: read_u64_le(elf, offset + 16),
                    file_size: read_u64_le(elf, offset + 32),
                    memory_size: read_u64_le(elf, offset + 40),
                }
            })
            .collect()
    }

    fn elf_text_file_offset(elf: &[u8]) -> usize {
        let header = elf_program_headers(elf)
            .into_iter()
            .find(|header| header.p_type == 1 && header.flags & ELF_PF_X != 0)
            .expect("ELF should contain an executable load segment");
        let offset_into_segment = ELF_BASE_ADDR.checked_sub(header.vaddr).expect("text base should be inside load segment");
        usize::try_from(header.offset + offset_into_segment).expect("text file offset should fit usize")
    }

    #[test]
    fn strict_audit_internal_elf_entry_preserves_ckb_stack_pointer() {
        let lines = vec![".section .text".to_string(), ".global entry".to_string(), "entry:".to_string(), "ret".to_string()];

        let elf = assemble_elf_internal(&lines).expect("internal assembler should emit a CKB-loadable ELF");
        let headers = elf_program_headers(&elf);
        assert_eq!(headers.len(), 1, "internal CKB ELF should expose one load segment");
        assert_eq!(headers[0].flags, ELF_PF_R | ELF_PF_X, "code segment should be readable and executable only");
        assert_eq!(headers[0].flags & ELF_PF_W, 0, "code segment must not be writable");
        assert_eq!(headers[0].file_size, headers[0].memory_size, "code segment should not fake stack memory in PT_LOAD");

        let text_offset = elf_text_file_offset(&elf);
        let trampoline = (0..START_TRAMPOLINE_SIZE / 4).map(|index| read_u32_le(&elf, text_offset + index * 4)).collect::<Vec<_>>();
        assert_eq!(trampoline, vec![0x0000_0097, 0x0140_80e7, 0x0000_08b7, 0x05d8_8893, 0x0000_0073]);
        assert!(trampoline[..4].iter().all(|instruction| (instruction >> 7) & 0x1f != 2), "trampoline must not write sp");

        let entry_instruction = read_u32_le(&elf, text_offset + START_TRAMPOLINE_SIZE);
        assert_eq!(entry_instruction, 0x0000_8067, "entry body should start after the 20-byte trampoline");
    }

    #[test]
    fn read_only_data_is_its_own_non_executable_image() {
        let lines = |source: &str| source.lines().map(str::to_owned).collect::<Vec<_>>();
        let elf = assemble_elf_internal(&lines(".section .text\n.global entry\nentry:\nli a0, 7\nret\n.section .rodata\n.word 42"))
            .expect("internal assembler should emit a CKB-loadable ELF");
        let headers = elf_program_headers(&elf);
        assert_eq!(headers.len(), 2, "text and read-only data are two load segments");
        assert_eq!(headers[0].flags, ELF_PF_R | ELF_PF_X);
        assert_eq!(headers[1].flags, ELF_PF_R, "read-only data is never executable");
        assert!(headers[0].flags & ELF_PF_W == 0 && headers[1].flags & ELF_PF_W == 0, "no segment is writable");
        let page = ELF_PAGE_SIZE as u64;
        let text_page_end = (headers[0].vaddr + headers[0].file_size).div_ceil(page) * page;
        assert_eq!(headers[1].vaddr % page, 0, "data begins on a page boundary");
        assert!(text_page_end <= headers[1].vaddr, "no page is both executable and data");
        for header in &headers {
            assert_eq!(header.file_size, header.memory_size, "a load segment carries no hidden memory");
            assert_eq!(
                header.offset % ELF_SEGMENT_ALIGN as u64,
                header.vaddr % ELF_SEGMENT_ALIGN as u64,
                "p_offset and p_vaddr agree modulo p_align"
            );
        }
        // The executable image maps the text and nothing else: neither the
        // ELF and program headers nor the padding before the text.
        assert!(headers[0].offset >= (ELF_HEADER_SIZE + 2 * ELF_PROGRAM_HEADER_SIZE) as u64);
        assert!(headers[0].offset + headers[0].file_size <= headers[1].offset, "the images share no file byte");
        assert_eq!(elf_text_file_offset(&elf) as u64, headers[0].offset);
        assert_eq!(headers[0].vaddr, ELF_BASE_ADDR);
    }

    #[test]
    fn text_only_images_keep_the_single_segment_file_layout() {
        let lines = |source: &str| source.lines().map(str::to_owned).collect::<Vec<_>>();
        let elf = assemble_elf_internal(&lines(".section .text\n.global entry\nentry:\nli a0, 7\nret"))
            .expect("internal assembler should emit a CKB-loadable ELF");
        let headers = elf_program_headers(&elf);
        assert_eq!(headers.len(), 1, "no data image means no data segment");
        // Only its own program header precedes the text: an artifact without
        // read-only data pays neither the room nor the alignment padding that
        // the executable/data split reserves for a data image.
        assert_eq!(
            elf_text_file_offset(&elf),
            checked_align_up(ELF_HEADER_SIZE + ELF_PROGRAM_HEADER_SIZE, ELF_SEGMENT_ALIGN).unwrap()
        );
        let with_data =
            assemble_elf_internal(&lines(".section .text\n.global entry\nentry:\nli a0, 7\nret\n.section .rodata\n.word 42"))
                .expect("internal assembler should emit a CKB-loadable ELF");
        assert!(elf.len() < with_data.len(), "an empty data image must not be padded like a real one");
    }

    #[test]
    fn internal_assembler_relaxes_out_of_range_conditional_branch() {
        let mut lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 0".to_string(),
            "beqz a0, far_target".to_string(),
        ];
        for _ in 0..1500 {
            lines.push("addi t0, t0, 0".to_string());
        }
        lines.push("far_target:".to_string());
        lines.push("ret".to_string());

        let elf = assemble_elf_internal(&lines).expect("internal assembler should relax long conditional branches");
        assert!(elf.starts_with(b"\x7fELF"));
    }

    #[test]
    fn internal_assembler_encodes_register_conditional_branches() {
        for mnemonic in ["beq", "bne", "blt", "bge", "bltu", "bgeu"] {
            let lines = vec![
                ".section .text".to_string(),
                ".global entry".to_string(),
                "entry:".to_string(),
                "li a0, 1".to_string(),
                "li a1, 1".to_string(),
                format!("{} a0, a1, target", mnemonic),
                "li a0, 2".to_string(),
                "target:".to_string(),
                "ret".to_string(),
            ];

            let elf = assemble_elf_internal(&lines).unwrap_or_else(|err| panic!("internal assembler should encode {mnemonic}: {err}"));
            assert!(elf.starts_with(b"\x7fELF"), "expected ELF output for {mnemonic}");
        }
    }

    #[test]
    fn internal_assembler_encodes_emitted_instruction_surface() {
        let lines = supported_instruction_surface_lines();

        let elf = assemble_elf_internal(&lines).expect("internal assembler should encode the emitted instruction surface");
        assert!(elf.starts_with(b"\x7fELF"));
    }

    #[test]
    fn internal_assembler_rejects_intentionally_unsupported_mnemonics() {
        for (mnemonic, instruction) in INTENTIONALLY_UNSUPPORTED_INTERNAL_ASSEMBLER_MNEMONICS {
            let lines = vec![
                ".section .text".to_string(),
                ".global entry".to_string(),
                "entry:".to_string(),
                (*instruction).to_string(),
                "target:".to_string(),
                "ret".to_string(),
            ];
            let err = match assemble_elf_internal(&lines) {
                Ok(_) => panic!("internal assembler unexpectedly accepted unsupported mnemonic {mnemonic}"),
                Err(err) => err,
            };
            assert!(
                err.message.contains("unsupported assembly instruction"),
                "unexpected error for unsupported mnemonic {mnemonic}: {err}"
            );
        }
    }

    #[test]
    fn generated_public_assembly_mnemonics_are_declared() {
        let surfaces = [
            ("stdlib", crate::stdlib::StdLib::generate_assembly()),
            ("collections", crate::stdlib::collections::Collections::generate_assembly()),
        ];
        let supported = SUPPORTED_INTERNAL_ASSEMBLER_MNEMONICS.iter().map(|(mnemonic, _)| *mnemonic).collect::<BTreeSet<_>>();
        let mut undeclared = Vec::new();

        for (surface, assembly) in surfaces {
            for (line_number, mnemonic) in emitted_mnemonics(&assembly).into_iter() {
                if !supported.contains(mnemonic.as_str()) {
                    undeclared.push(format!("{surface}:{line_number}: {mnemonic}"));
                }
            }
        }

        assert!(
            undeclared.is_empty(),
            "generated public assembly used mnemonics outside the declared internal assembler surface:\n{}",
            undeclared.join("\n")
        );
    }

    #[test]
    fn bundled_example_codegen_mnemonics_are_declared() {
        let examples = ["amm_pool.cell", "launch.cell", "multisig.cell", "nft.cell", "timelock.cell", "token.cell", "vesting.cell"];
        let supported = SUPPORTED_INTERNAL_ASSEMBLER_MNEMONICS.iter().map(|(mnemonic, _)| *mnemonic).collect::<BTreeSet<_>>();
        let mut undeclared = Vec::new();

        for example in examples {
            let path = camino::Utf8PathBuf::from(format!("{}/examples/{}", env!("CARGO_MANIFEST_DIR"), example));
            let result = crate::compile_file(
                path,
                crate::CompileOptions { target: Some("riscv64-asm".to_string()), ..crate::CompileOptions::default() },
            )
            .unwrap_or_else(|err| panic!("{example} should compile to assembly: {}", err.message));
            let assembly = std::str::from_utf8(&result.artifact_bytes)
                .unwrap_or_else(|err| panic!("{example} emitted invalid utf-8 assembly: {err}"));

            for (line_number, mnemonic) in emitted_mnemonics(assembly).into_iter() {
                if !supported.contains(mnemonic.as_str()) {
                    undeclared.push(format!("{example}:{line_number}: {mnemonic}"));
                }
            }
        }

        assert!(
            undeclared.is_empty(),
            "bundled examples used mnemonics outside the declared internal assembler surface:\n{}",
            undeclared.join("\n")
        );
    }

    fn supported_instruction_surface_lines() -> Vec<String> {
        let mut lines = vec![".section .text".to_string(), ".global entry".to_string(), "entry:".to_string(), "li a1, 4".to_string()];
        for (mnemonic, instruction) in SUPPORTED_INTERNAL_ASSEMBLER_MNEMONICS {
            if !matches!(*mnemonic, "ecall" | "ret") {
                lines.push((*instruction).to_string());
            }
        }
        lines.extend([
            "branch_target:".to_string(),
            "ecall".to_string(),
            "helper:".to_string(),
            "ret".to_string(),
            "done:".to_string(),
            "ret".to_string(),
            ".section .rodata".to_string(),
            "data_label:".to_string(),
            ".word 7".to_string(),
            ".byte 1".to_string(),
            ".ascii \"x\"".to_string(),
            ".align 3".to_string(),
        ]);
        lines
    }

    fn emitted_mnemonics(assembly: &str) -> Vec<(usize, String)> {
        assembly
            .lines()
            .enumerate()
            .filter_map(|(index, line)| {
                let clean = strip_comment(line)?;
                if clean.is_empty() || clean.starts_with('.') || clean.ends_with(':') {
                    return None;
                }
                let mnemonic = clean.split_whitespace().next()?.trim_end_matches(',');
                Some((index + 1, mnemonic.to_string()))
            })
            .collect()
    }

    #[test]
    fn internal_assembler_encodes_small_li_forms_and_boundaries() {
        // ADDI form: signed 12-bit range, one instruction.
        for (imm, size) in [(0i128, 4), (1, 4), (2047, 4), (-2048, 4)] {
            assert_eq!(li_sequence_size(imm).expect("valid immediate"), size, "imm {imm}");
            assert_eq!(li_form(imm), LiForm::Addi, "imm {imm}");
        }
        // LUI form: low 12 bits zero, 20-bit signed high part. +2^31 is
        // deliberately absent: a single LUI sign-extends its 20-bit operand,
        // so it cannot produce the positive value (the classifier correctly
        // routes it to the wide construction).
        for imm in [4096i128, -4096, -(1i128 << 31), 0x7ffff000] {
            assert_eq!(li_form(imm), LiForm::Lui, "imm {imm}");
            assert_eq!(li_sequence_size(imm).expect("valid immediate"), 4, "imm {imm}");
        }
        // Just outside both single forms: two instructions.
        for imm in [2048i128, -2049, 4097] {
            assert_eq!(li_form(imm), LiForm::LuiAddi, "imm {imm}");
            assert_eq!(li_sequence_size(imm).expect("valid immediate"), 8, "imm {imm}");
        }
        // The encoding and the size model agree on every form.
        for imm in [-2049i128, -2048, -1, 0, 1, 2047, 2048, 4095, 4096, 6144, 1 << 31, -(1 << 31), 0x7fffffff, -(1i128 << 31)] {
            let mut encoded = Vec::new();
            encode_li_sequence(&mut encoded, 10, imm).expect("encode li");
            assert_eq!(encoded.len(), li_sequence_size(imm).expect("valid immediate"), "size model diverges for imm {imm}");
        }
        // Exact ADDI word for the canonical small constant.
        let mut encoded = Vec::new();
        encode_li_sequence(&mut encoded, 10, 5).unwrap();
        assert_eq!(encoded, 0x00500513u32.to_le_bytes().to_vec());
        // Exact LUI word for 4096: lui a0, 1.
        let mut encoded = Vec::new();
        encode_li_sequence(&mut encoded, 10, 4096).unwrap();
        assert_eq!(encoded, 0x00001537u32.to_le_bytes().to_vec());
    }

    #[test]
    fn li_size_model_rejects_out_of_domain_immediates_without_panicking() {
        let invalid = i128::from(u64::MAX) + 1;
        let error = li_sequence_size(invalid).expect_err("out-of-domain immediate must be rejected");
        assert!(error.message.contains("does not fit 64 bits"), "unexpected diagnostic: {}", error.message);
    }

    #[test]
    fn internal_assembler_encodes_full_width_li_literals() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 9223372036854775808".to_string(),
            "li a1, 18446744073709551615".to_string(),
            "ret".to_string(),
        ];

        let elf = assemble_elf_internal(&lines).expect("internal assembler should encode u64-width li literals");
        assert!(elf.starts_with(b"\x7fELF"));
    }

    #[test]
    fn li_parser_enforces_the_complete_64_bit_domain() {
        assert_eq!(parse_li_immediate("-0x8000000000000000").unwrap(), i64::MIN as i128);
        assert_eq!(parse_li_immediate("+0xffffffffffffffff").unwrap(), u64::MAX as i128);
        for value in ["-0x8000000000000001", "-9223372036854775809", "0x10000000000000000", "18446744073709551616"] {
            let error = parse_li_immediate(value).expect_err("out-of-domain li literal must fail during parsing");
            assert!(error.message.contains("does not fit 64 bits"), "unexpected error for {value}: {}", error.message);
        }
    }

    #[test]
    fn signed_immediate_parser_accepts_explicit_plus() {
        assert_eq!(parse_immediate("+12").unwrap(), 12);
        assert_eq!(parse_immediate("+0x7ff").unwrap(), 0x7ff);
    }

    #[test]
    fn u_type_immediates_reject_values_that_would_lose_bits() {
        assert_eq!(encode_u_type(0x37, 10, 0x7ffff).unwrap() >> 12, 0x7ffff);
        assert_eq!(encode_u_type(0x37, 10, -0x80000).unwrap() >> 12, 0x80000);
        assert!(encode_u_type(0x37, 10, 0x80000).is_err());
        assert!(encode_u_type(0x17, 1, -0x80001).is_err());
        assert!(encode_u_type(0x37, 10, 1 << 40).is_err());
    }

    #[test]
    fn align_up_saturates_instead_of_wrapping() {
        assert_eq!(align_up(usize::MAX, 16), usize::MAX - 15);
        assert_eq!(align_up(usize::MAX - 3, 8), usize::MAX - 7);
        assert_eq!(align_up(17, 16), 32);
        assert_eq!(align_up(16, 16), 16);
        assert_eq!(align_up(17, 1), 17);
    }

    #[test]
    fn split_hi_lo_rejects_extreme_values_before_arithmetic() {
        assert!(split_hi_lo(i64::MIN).is_err());
        assert!(split_hi_lo(i64::MAX).is_err());
        assert_eq!(split_hi_lo(i32::MIN as i64).unwrap(), (-0x80000, 0));
        assert_eq!(split_hi_lo(0x7fff_f7ff).unwrap(), (0x7ffff, 0x7ff));
        assert!(split_hi_lo(0x7fff_f800).is_err());
    }

    #[test]
    fn runtime_expression_temp_offsets_are_explicitly_bounded() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.storage.frame_size = RUNTIME_EXPR_TEMP_SIZE + RUNTIME_SCRATCH_SIZE + 16;
        assert!(generator.checked_runtime_expr_temp_offset(0).is_some());
        assert!(generator.checked_runtime_expr_temp_offset(RUNTIME_EXPR_TEMP_SLOTS - 1).is_some());
        assert_eq!(generator.checked_runtime_expr_temp_offset(RUNTIME_EXPR_TEMP_SLOTS), None);
        assert_eq!(generator.checked_runtime_expr_temp_offset(usize::MAX), None);
    }

    #[test]
    fn rv64_li_boundary_values_materialize_correct_bits() {
        let cases = [(0x7fff_f7ffi128, 8usize), (0x7fff_f800i128, 12usize), (0x7fff_ffffi128, 8usize), (0x8000_0000i128, 8usize)];

        for (value, expected_size) in cases {
            let mut bytes = Vec::new();
            encode_li_sequence(&mut bytes, 10, value).expect("li should encode");
            assert_eq!(bytes.len(), expected_size, "unexpected li size for {value:#x}");
            assert_eq!(simulate_li_sequence(&bytes, 10), value as u64, "li materialized wrong bits for {value:#x}");
        }
    }

    fn simulate_li_sequence(bytes: &[u8], register: usize) -> u64 {
        let mut regs = [0u64; 32];
        for chunk in bytes.chunks_exact(4) {
            let inst = u32::from_le_bytes(chunk.try_into().expect("instruction chunk should be four bytes"));
            let opcode = inst & 0x7f;
            let rd = ((inst >> 7) & 0x1f) as usize;
            let funct3 = (inst >> 12) & 0x7;
            let rs1 = ((inst >> 15) & 0x1f) as usize;
            match (opcode, funct3) {
                (0x37, _) => {
                    regs[rd] = ((inst & 0xffff_f000) as i32 as i64) as u64;
                }
                (0x13, 0b000) => {
                    let imm = sign_extend(inst >> 20, 12);
                    regs[rd] = regs[rs1].wrapping_add(imm as u64);
                }
                (0x13, 0b001) => {
                    let shamt = (inst >> 20) & 0x3f;
                    regs[rd] = regs[rs1] << shamt;
                }
                (0x13, 0b101) if inst >> 26 == 0 => {
                    let shamt = (inst >> 20) & 0x3f;
                    regs[rd] = regs[rs1] >> shamt;
                }
                _ => panic!("unexpected instruction in li sequence: 0x{inst:08x}"),
            }
            regs[0] = 0;
        }
        regs[register]
    }

    fn sign_extend(value: u32, bits: u32) -> i64 {
        let shift = 64 - bits;
        ((u64::from(value) << shift) as i64) >> shift
    }

    #[test]
    fn stack_pointer_offsets_are_emitted_through_helpers() {
        // Ordinary emitters own caller frames. Runtime helpers own separate
        // fixed frames, and assembler sources contain assembly test fixtures.
        // Walk the module tree so extracting another emitter cannot silently
        // remove it from this guard's coverage.
        fn sources(root: &std::path::Path, directory: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(directory).expect("codegen source directory must exist") {
                let path = entry.expect("codegen source entry must be readable").path();
                if ["runtime", "assembler", "runtime.rs", "assembler.rs"].iter().any(|boundary| path == root.join(boundary)) {
                    continue;
                }
                if path.is_dir() {
                    sources(root, &path, found);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    found.push(path);
                }
            }
        }
        fn stack_emission(statement: &str) -> bool {
            statement.contains("(sp)") || (statement.contains("addi ") && statement.contains(", sp,"))
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/codegen");
        let orchestration = std::fs::read_to_string(root.join("mod.rs")).unwrap();
        for module in ["frame", "calls", "runtime", "assembler"] {
            assert!(orchestration.lines().any(|line| line == format!("mod {module};")), "missing {module} ownership boundary");
            assert!(root.join(format!("{module}.rs")).is_file(), "missing {module} module source");
        }
        let runtime = std::fs::read_to_string(root.join("runtime.rs")).unwrap();
        assert!(runtime.lines().any(|line| line == "mod dispatch;"), "missing raw runtime dispatch module");
        let dispatch = std::fs::read_to_string(root.join("runtime/dispatch.rs")).expect("missing raw runtime dispatch source");
        assert!(dispatch.contains("pub(super) fn emit_runtime_helpers("), "runtime dispatch ownership changed");
        let mut files = Vec::new();
        sources(&root, &root, &mut files);
        files.sort();
        assert!(files.contains(&root.join("frame.rs")) && files.contains(&root.join("calls.rs")));
        let mut offenders = Vec::new();
        for path in files {
            let source = std::fs::read_to_string(&path).unwrap();
            for (offset, _) in source.match_indices("self.emit(") {
                let statement = source[offset..].split(';').next().unwrap();
                if stack_emission(statement) {
                    let line = source[..offset].bytes().filter(|byte| *byte == b'\n').count() + 1;
                    offenders.push(format!("{}:{line}: {}", path.strip_prefix(&root).unwrap().display(), statement.trim()));
                }
            }
        }
        assert!(stack_emission("self.emit(\"ld t0, 8(sp)\")"));
        assert!(stack_emission("self.emit(format!(\n    \"addi t0, sp, {}\", offset))"));
        assert!(!stack_emission("self.emit(\"ld t0, 8(t1)\")"));
        assert!(offenders.is_empty(), "stack pointer accesses must go through stack helpers:\n{}", offenders.join("\n"));
    }

    #[test]
    fn large_addi_avoids_clobbering_source_register() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.emit_large_addi("t0", "t6", 2048);
        generator.emit_large_addi("t6", "t6", 4096);

        assert_eq!(generator.assembly, vec!["    li t0, 2048", "    add t0, t6, t0", "    li t5, 4096", "    add t6, t6, t5",]);
    }

    #[test]
    fn sp_addi_large_offsets_clobber_only_destination_register() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.emit_sp_addi("t4", 4096);
        generator.emit_sp_addi("t6", 8192);

        assert_eq!(generator.assembly, vec!["    li t4, 4096", "    add t4, sp, t4", "    li t6, 8192", "    add t6, sp, t6",]);
    }

    #[test]
    fn state_transition_edges_use_explicit_consumed_binding() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.consume_order = vec![1, 2];
        generator.consume_type_names.insert(1, "Offer".to_string());
        generator.consume_type_names.insert(2, "Offer".to_string());
        generator.consume_binding_ids.insert("left".to_string(), 1);
        generator.consume_binding_ids.insert("right".to_string(), 2);

        let state_edge = IrStateTransitionEdge {
            input_binding: Some("right".to_string()),
            output_binding: None,
            type_name: "Offer".to_string(),
            field_name: "state".to_string(),
            from: "Live".to_string(),
            to: "Filled".to_string(),
            from_index: 1,
            to_index: 2,
        };

        assert_eq!(generator.consumed_var_for_state_transition("Offer", &[state_edge]), Some(2));
    }

    #[test]
    fn consumed_schema_params_use_loaded_cell_size_for_field_checks() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        let binding = IrVar { id: 0, name: "auth".to_string(), ty: IrType::Named("MintAuthority".to_string()) };
        let params = vec![IrParam {
            name: "auth".to_string(),
            ty: binding.ty.clone(),
            is_mut: false,
            is_ref: false,
            is_read_ref: false,
            source: ParamSource::Default,
            binding: binding.clone(),
        }];
        let body = IrBody {
            parameter_spans: Vec::new(),
            runtime_source_spans: Vec::new(),
            source_bindings: Vec::new(),
            cell_bindings: Vec::new(),
            consume_set: vec![CellPattern {
                operation: "input".to_string(),
                type_hash: None,
                binding: "auth".to_string(),
                fields: Vec::new(),
            }],
            read_refs: Vec::new(),
            create_set: Vec::new(),
            mutate_set: Vec::new(),
            write_intents: Vec::new(),
            bounded_collection_ops: Vec::new(),
            borrow_regions: Vec::new(),
            trusted_external_calls: Vec::new(),
            enforced_claims: Vec::new(),
            materialized_branches: Vec::new(),
            zk_origins: Vec::new(),
            blocks: Vec::new(),
        };

        generator.prepare_function_layout(&body, &params).unwrap();

        let loaded_size_offset =
            generator.cell_buffer_size_offsets.get(&binding.id).copied().expect("consumed input should have size slot");
        assert_eq!(generator.schema_pointer_size_offsets.get(&binding.id), Some(&loaded_size_offset));
    }

    #[test]
    fn unaligned_scalar_load_large_offsets_preserve_live_accumulator() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.emit_unaligned_scalar_load("t4", "t6", "t2", 2048, 2);

        assert_eq!(
            generator.assembly,
            vec![
                "    li t6, 0",
                "    li t5, 2048",
                "    add t5, t4, t5",
                "    lbu t2, 0(t5)",
                "    or t6, t6, t2",
                "    li t5, 2049",
                "    add t5, t4, t5",
                "    lbu t2, 0(t5)",
                "    slli t2, t2, 8",
                "    or t6, t6, t2",
            ]
        );
    }

    #[test]
    fn typed_scalar_loads_preserve_signedness_and_the_accumulator_across_large_offsets() {
        for base in ["sp", "t4"] {
            for ty in [IrType::I32, IrType::U32] {
                let mut generator = CodeGenerator::new(CodegenOptions::default());
                generator.emit_typed_scalar_load(base, "t6", "t2", 2047, 4, &ty);
                let asm = generator.assembly.join("\n");
                assert!(asm.contains(&format!("lbu t2, 2047({base})")), "{asm}");
                assert_eq!(asm.matches(&format!("add t5, {base}, t5")).count(), 3, "{asm}");
                assert_eq!(asm.matches("or t6, t6, t2").count(), 4, "{asm}");
                assert_eq!(asm.ends_with("srai t6, t6, 32"), ty == IrType::I32, "{asm}");
            }
        }
    }

    #[test]
    fn aligned_cell_buffer_u64_load_uses_one_native_instruction() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.cell_buffer_offsets.insert(7, 64);

        generator.emit_schema_scalar_load(7, "t4", "t0", "t2", 8, 8);

        assert_eq!(generator.assembly, vec!["    # cellscript abi: aligned u64 schema load var7 offset=8", "    ld t0, 8(t4)"]);
    }

    #[test]
    fn unaligned_or_unproven_schema_u64_load_stays_bytewise() {
        let mut unaligned = CodeGenerator::new(CodegenOptions::default());
        unaligned.cell_buffer_offsets.insert(7, 64);
        unaligned.emit_schema_scalar_load(7, "t4", "t0", "t2", 1, 8);
        assert_eq!(unaligned.assembly.iter().filter(|line| line.contains("lbu t2")).count(), 8);
        assert!(!unaligned.assembly.iter().any(|line| line.contains("ld t0")));

        let mut unproven = CodeGenerator::new(CodegenOptions::default());
        unproven.emit_schema_scalar_load(7, "t4", "t0", "t2", 0, 8);
        assert_eq!(unproven.assembly.iter().filter(|line| line.contains("lbu t2")).count(), 8);
        assert!(!unproven.assembly.iter().any(|line| line.contains("ld t0")));
    }

    #[test]
    fn schema_size_facts_elide_only_until_the_size_slot_is_reused() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());

        generator.emit_dominating_schema_exact_size_check(80, 8, "Token");
        let after_first_check = generator.assembly.len();
        generator.emit_loaded_schema_exact_size_check(80, 8, "Token");
        generator.emit_loaded_schema_bounds_check(80, 8, "Token.amount");
        assert_eq!(
            generator.assembly.len(),
            after_first_check + 3,
            "only evidence comments and a zero-byte block boundary should remain"
        );
        assert!(generator.assembly.last().is_some_and(|line| line.contains("schema_proof_boundary")));

        generator.invalidate_schema_size_facts(80);
        generator.emit_loaded_schema_bounds_check(80, 8, "Token.amount reloaded");
        assert!(generator.assembly.len() > after_first_check + 2, "a reused size slot must be checked again");
    }

    #[test]
    fn structured_large_offsets_have_no_hidden_clobbers() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.emit_load(LoadOp::Double, "t6", "sp", 2056);
        generator.emit_load(LoadOp::ByteUnsigned, "t2", "t4", 2048);
        generator.emit_add_immediate("t0", "t4", 2048);
        assert!(generator.emission_error.is_none());
        assert_eq!(
            generator.assembly,
            vec![
                "    li t6, 2056",
                "    add t6, sp, t6",
                "    ld t6, 0(t6)",
                "    li t2, 2048",
                "    add t2, t4, t2",
                "    lbu t2, 0(t2)",
                "    li t0, 2048",
                "    add t0, t4, t0",
            ]
        );
        for (op, value, base, offset) in [
            (MemoryOp::Store(StoreOp::Double), "t0", "sp", 2048),
            (MemoryOp::Store(StoreOp::Byte), "t0", "t6", 4096),
            (MemoryOp::Load(LoadOp::Double), "x31", "t6", 2048),
        ] {
            let mut generator = CodeGenerator::new(CodegenOptions::default());
            generator.emit_memory(op, value, base, offset);
            assert!(generator.assembly.is_empty());
            assert!(generator.emission_error.unwrap().contains("explicit live-register contract"));
        }
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.emit_add_immediate("t0", "t0", 4096);
        assert!(generator.assembly.is_empty());
        assert!(generator.emission_error.unwrap().contains("explicit live-register contract"));
    }

    #[test]
    fn scratch_exhaustion_rejects_register_aliases_without_emitting_a_write() {
        assert_eq!(scratch_register_avoiding(&["t6", "x30", "t3", "x7", "t1", "x5"]), None);
        assert_eq!(scratch_register_avoiding(&["x31"]), Some("t5"));
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.emit_stack_store_with_avoid("a0", 4096, &["t6", "t5", "t3", "t2", "t1", "t0"]);
        assert!(generator.assembly.is_empty());
        assert!(generator.emission_error.as_ref().unwrap().contains("no scratch register available"));
        let ir = IrModule {
            name: "scratch_exhaustion".into(),
            items: vec![],
            entry_selection: Default::default(),
            external_type_defs: vec![],
            external_callable_abis: vec![],
            enum_fixed_sizes: Default::default(),
            enum_layouts: Default::default(),
            generic_contracts: Default::default(),
            source_type_origins: Default::default(),
            nominal_identities: Default::default(),
            source_callable_targets: Default::default(),
        };
        for format in [ArtifactFormat::RiscvAssembly, ArtifactFormat::RiscvElf] {
            for evidence in [false, true] {
                let mut generator = CodeGenerator::new(CodegenOptions::default());
                // Register aliases must be compared by physical identity. Later
                // successful emissions cannot reset this first failure.
                generator.emit_stack_store_with_avoid("a0", 4096, &["x31", "t5", "x28", "t2", "x6", "t0"]);
                generator.emit_add_immediate("a0", "zero", 0);
                let error = if evidence {
                    generator.generate_with_evidence(&ir, format).unwrap_err()
                } else {
                    generator.generate(&ir, format).unwrap_err()
                };
                assert!(error.message.contains("no scratch register available"), "{format:?}/{evidence}: {error}");
            }
        }
    }

    #[test]
    fn rejected_structured_scratch_contract_cannot_return_any_artifact() {
        let ast = crate::frontend::parse("module emission;\npub action main() {  }", crate::CURRENT_EDITION).unwrap();
        let ir = crate::ir::generate(&ast).unwrap();
        for format in [ArtifactFormat::RiscvAssembly, ArtifactFormat::RiscvElf] {
            for evidence in [false, true] {
                let mut generator = CodeGenerator::new(CodegenOptions::default());
                generator.emit_store(StoreOp::Double, "a0", "sp", 4096);
                // A second failure and ordinary code must not overwrite the
                // diagnostic or make a failed emitter usable again.
                generator.emit_stack_store_with_avoid("a0", 4096, &["t6", "t5", "t3", "t2", "t1", "t0"]);
                let error = if evidence {
                    generator.generate_with_evidence(&ir, format).unwrap_err()
                } else {
                    generator.generate(&ir, format).unwrap_err()
                };
                assert!(error.message.contains("explicit live-register contract"), "{format:?}/{evidence}: {error}");
            }
        }
    }

    #[test]
    fn large_addresses_preserve_live_registers_in_ckb_vm() {
        use ckb_vm::{
            cost_model::estimate_cycles, machine::VERSION2, Bytes, DefaultCoreMachine, DefaultMachineBuilder, DefaultMachineRunner,
            SparseMemory, SupportMachine, TraceMachine, WXorXMemory, ISA_B, ISA_IMC, ISA_MOP,
        };
        for diagnostics in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut g = CodeGenerator::new(CodegenOptions { diagnostics, ..Default::default() });
            g.emit(".section .text");
            g.emit(".global entry");
            g.emit_label("entry");
            g.emit_stack_adjustment(-8192);
            g.emit("li t6, 4660");
            g.emit("li t5, 22136");
            g.emit("li t0, 85");
            g.emit_memory_store_with_avoid(StoreOp::Double, "t0", "sp", 4096, &["t5", "t6"]);
            g.emit_large_addi("t2", "sp", 4096);
            g.emit_load(LoadOp::Double, "t1", "sp", 4096);
            g.emit("bne t0, t1, failed");
            g.emit("li a1, 4660");
            g.emit("bne t6, a1, failed");
            g.emit("li a1, 22136");
            g.emit("bne t5, a1, failed");
            // Alias-sensitive address construction must preserve both source
            // pointers, as used by large fixed-value collection swaps.
            g.emit_large_addi("t2", "t5", 4096);
            g.emit_large_addi("t3", "t6", 4096);
            g.emit("li a1, 8756");
            g.emit("bne t3, a1, failed");
            g.emit("li a1, 4660");
            g.emit("bne t6, a1, failed");

            let bytes = [0, 0, 0, 0, 0, 0, 0, 0, 0x01, 0x89, 0xfe, 0x23, 0x45, 0x80, 0xcd, 0xab, 0xe7];
            for offset in [2040usize, 2060, 2081] {
                g.emit("li a1, 102");
                g.emit_stack_store_byte("a1", offset - 1);
                g.emit_stack_store_byte("a1", offset + bytes.len());
                let start = g.assembly.len();
                g.emit_store_const_bytes_to_stack(&bytes, offset);
                let stores = &g.assembly[start..];
                if offset.is_multiple_of(4) {
                    assert_eq!(stores.iter().filter(|line| line.starts_with("    sw ")).count(), 4);
                    if offset == 2040 {
                        assert!(stores.iter().any(|line| line == "    sw zero, 2040(sp)"));
                    }
                    assert_eq!(stores.iter().filter(|line| line.starts_with("    sb ")).count(), 1);
                } else {
                    assert_eq!(stores.iter().filter(|line| line.starts_with("    sb ")).count(), bytes.len());
                    assert!(!stores.iter().any(|line| line.starts_with("    sw ")));
                }
                for (index, byte) in std::iter::once(102).chain(bytes).chain(std::iter::once(102)).enumerate() {
                    g.emit_stack_load_byte("t1", offset - 1 + index);
                    g.emit(format!("li a1, {byte}"));
                    g.emit("bne t1, a1, failed");
                }
            }
            g.emit("li a0, 0");
            g.emit("j done");
            g.emit_label("failed");
            g.emit("li a0, 1");
            g.emit_label("done");
            g.emit_stack_adjustment(8192);
            g.emit("li a7, 93");
            g.emit("ecall");
            assert!(g.emission_error.is_none());
            if diagnostics.is_standard() {
                eliminate_immediate_stack_reloads(&mut g.assembly);
            }
            let elf = assemble_elf_internal(&g.assembly).unwrap();
            type Machine = TraceMachine<DefaultCoreMachine<u64, WXorXMemory<SparseMemory<u64>>>>;
            let core =
                <<Machine as DefaultMachineRunner>::Inner as SupportMachine>::new(ISA_IMC | ISA_B | ISA_MOP, VERSION2, 1_000_000);
            let mut machine = Machine::new(DefaultMachineBuilder::new(core).instruction_cycle_func(Box::new(estimate_cycles)).build());
            machine.load_program(&Bytes::from(elf), std::iter::empty::<std::result::Result<Bytes, ckb_vm::Error>>()).unwrap();
            assert_eq!(machine.run().unwrap(), 0, "{diagnostics}");
        }
    }

    #[test]
    fn read_ref_runtime_fallback_records_cell_buffer_state() {
        let mut generator = CodeGenerator::new(CodegenOptions::default());
        generator.storage.frame_size = align_frame(RUNTIME_EXPR_TEMP_SIZE + RUNTIME_SCRATCH_SIZE + 16);
        let dest = IrVar { id: 42, name: "cfg".to_string(), ty: IrType::Named("Config".to_string()) };
        generator.read_ref_indices.insert(dest.id, 0);

        generator.emit_read_ref(&dest, "Config").expect("read_ref fallback should lower");

        let size_offset = generator.runtime_scratch_size_offset();
        let buffer_offset = generator.runtime_scratch_buffer_offset();
        assert_eq!(generator.schema_pointer_size_offsets.get(&dest.id), Some(&size_offset));
        assert_eq!(generator.cell_buffer_size_offsets.get(&dest.id), Some(&size_offset));
        assert_eq!(generator.cell_buffer_offsets.get(&dest.id), Some(&buffer_offset));
    }

    #[test]
    fn generated_stdlib_assembly_is_internal_assembler_clean() {
        let lines = crate::stdlib::StdLib::generate_assembly().lines().map(|line| line.to_string()).collect::<Vec<_>>();

        let elf = assemble_elf_internal(&lines).expect("generated stdlib assembly should assemble internally");
        assert!(elf.starts_with(b"\x7fELF"));
    }

    #[test]
    fn generated_collection_assembly_is_internal_assembler_clean() {
        let lines =
            crate::stdlib::collections::Collections::generate_assembly().lines().map(|line| line.to_string()).collect::<Vec<_>>();

        let elf = assemble_elf_internal(&lines).expect("generated collection assembly should assemble internally");
        assert!(elf.starts_with(b"\x7fELF"));
    }

    #[test]
    fn internal_assembler_rejects_unresolved_call_targets() {
        let lines = vec![".section .text".to_string(), ".global main".to_string(), "main:".to_string(), "call missing".to_string()];
        let err = assemble_elf_internal(&lines).unwrap_err();

        assert!(err.message.contains("unknown assembly label 'missing'"), "unexpected error: {}", err.message);
    }

    #[test]
    fn elf_assembly_classifies_unresolved_symbols() {
        let lines = vec![".section .text".to_string(), ".global main".to_string(), "main:".to_string(), "call missing".to_string()];
        let err = assemble_generated_elf(&lines).unwrap_err();

        assert_eq!(err.code.as_deref(), Some("E2200"));
        assert!(err.message.contains("unresolved call target"), "unexpected error: {}", err.message);
        assert_generated_assembly_error(&err, 4, "unresolved call target");
    }

    #[test]
    fn assembler_parse_and_symbol_errors_report_generated_line_provenance() {
        let cases = [
            (vec![".section .text", ".global entry", "entry:", "entry:", "ret"], 4, "duplicate assembly label 'entry'"),
            (vec![".section .text", ".global entry", "entry:", "addi nope, a0, 1", "ret"], 4, "unknown register 'nope'"),
            (vec![".section .text", ".global entry", "entry:", "addi a0, a0, nope", "ret"], 4, "invalid immediate 'nope'"),
            (vec![".section .text", ".section .data"], 2, "unsupported assembly section '.data'"),
            (vec![".section .text", ".global entry", "entry:", ".align 17", "ret"], 4, "unsupported .align value '17'"),
            (vec![".section .text", ".global entry", "entry:", "ld a0, not-memory", "ret"], 4, "invalid memory operand"),
            (vec![".section .text", ".global entry", "entry:", "beqz a0, missing", "ret"], 4, "unknown assembly label 'missing'"),
        ];

        for (source, expected_line, expected_message) in cases {
            let lines = source.into_iter().map(str::to_string).collect::<Vec<_>>();
            let error = MachineLayoutPlan::build(&lines).expect_err("invalid assembly must fail");
            assert_generated_assembly_error(&error, expected_line, expected_message);
        }
    }

    #[test]
    fn assembler_encoding_errors_report_generated_line_provenance() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "addi a0, a0, 2048".to_string(),
            "ret".to_string(),
        ];

        let error = assemble_elf_internal(&lines).expect_err("out-of-range encoding immediate must fail");
        assert_generated_assembly_error(&error, 4, "immediate '2048' does not fit 12-bit signed field");
    }

    #[test]
    fn assembler_out_of_range_jump_reports_generated_line_provenance() {
        let padding = "x".repeat((1 << 20) + 8);
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "j far".to_string(),
            format!(".ascii \"{}\"", padding),
            "far:".to_string(),
            "ret".to_string(),
        ];

        let error = assemble_elf_internal(&lines).expect_err("out-of-range jump must fail");
        assert_generated_assembly_error(&error, 4, "does not fit 21-bit signed field");
    }

    #[test]
    fn internal_assembler_relaxes_out_of_range_register_conditional_branch() {
        for mnemonic in ["beq", "bne", "blt", "bge", "bltu", "bgeu"] {
            let mut lines = vec![
                ".section .text".to_string(),
                ".global entry".to_string(),
                "entry:".to_string(),
                "li a0, 0".to_string(),
                "li a1, 0".to_string(),
                format!("{} a0, a1, far_target", mnemonic),
            ];
            for _ in 0..1500 {
                lines.push("addi t0, t0, 0".to_string());
            }
            lines.push("far_target:".to_string());
            lines.push("ret".to_string());

            let plan = MachineLayoutPlan::build(&lines).unwrap_or_else(|err| panic!("machine layout should relax {mnemonic}: {err}"));
            assert_eq!(plan.metrics.relaxed_branch_count, 1, "expected one relaxed branch for {mnemonic}");
            let elf = assemble_elf_internal(&lines).unwrap_or_else(|err| panic!("internal assembler should relax {mnemonic}: {err}"));
            assert!(elf.starts_with(b"\x7fELF"), "expected ELF output for relaxed {mnemonic}");
        }
    }

    #[test]
    fn machine_layout_plan_reports_branch_relaxation_metrics() {
        let mut lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 0".to_string(),
            "beqz a0, far_target".to_string(),
        ];
        for _ in 0..1500 {
            lines.push("addi t0, t0, 0".to_string());
        }
        lines.push("far_target:".to_string());
        lines.push("ret".to_string());

        let plan = MachineLayoutPlan::build(&lines).expect("machine layout plan");
        assert_eq!(plan.metrics.relaxed_branch_count, 1);
        assert!(
            plan.metrics.max_cond_branch_abs_distance > 4096,
            "synthetic branch should exceed RV64 B-type range: {:?}",
            plan.metrics
        );
        assert_eq!(plan.metrics.text_size, plan.parsed.section_size(SectionKind::Text));
        assert_eq!(plan.metrics.covered_text_op_count, plan.metrics.executable_text_op_count);
        assert!(plan.metrics.executable_text_op_count > 1500, "synthetic text ops should be visible: {:?}", plan.metrics);
        assert_eq!(plan.metrics.layout_order_block_count, plan.metrics.machine_block_count);
        assert_eq!(plan.metrics.layout_order_text_size, plan.metrics.text_size);
        assert_eq!(plan.metrics.conditional_branch_block_count, 1);
        assert!(plan.metrics.machine_cfg_edge_count >= 2, "far branch CFG edges should be visible: {:?}", plan.metrics);
        assert_eq!(plan.metrics.machine_call_edge_count, 0);
        assert_eq!(plan.metrics.unreachable_machine_block_count, 0);
        assert!(plan.metrics.machine_block_count >= 2, "far branch should produce multiple machine blocks: {:?}", plan.metrics);
        assert!(
            plan.metrics.max_machine_block_size > 4096,
            "large fallthrough block should be visible in layout metrics: {:?}",
            plan.metrics
        );
    }

    #[test]
    fn machine_layout_plan_builds_explicit_machine_blocks() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 0".to_string(),
            "beqz a0, done".to_string(),
            "li a0, 1".to_string(),
            "j done".to_string(),
            "done:".to_string(),
            "ret".to_string(),
        ];

        let plan = MachineLayoutPlan::build(&lines).expect("machine layout plan");
        let cfg = &plan.cfg;
        let blocks = &cfg.blocks;
        assert_eq!(blocks.len(), 3, "expected entry, fallthrough, and done blocks: {:?}", blocks);
        assert_eq!(blocks[0].label.as_deref(), Some("entry"));
        assert_eq!(blocks[0].terminator, MachineTerminator::ConditionalBranch { target: "done".to_string() });
        assert_eq!(blocks[1].terminator, MachineTerminator::Jump { target: "done".to_string() });
        assert_eq!(blocks[2].label.as_deref(), Some("done"));
        assert_eq!(blocks[2].terminator, MachineTerminator::Return);

        assert_eq!(cfg.blocks.len(), 3);
        assert_eq!(plan.order.block_order, vec![0, 1, 2]);
        assert_eq!(plan.order.placed_blocks.len(), 3);
        assert_eq!(
            plan.order.placed_blocks,
            vec![
                MachinePlacedBlock { block_index: 0, byte_start: 0, byte_size: cfg.blocks[0].byte_size },
                MachinePlacedBlock { block_index: 1, byte_start: cfg.blocks[0].byte_size, byte_size: cfg.blocks[1].byte_size },
                MachinePlacedBlock {
                    block_index: 2,
                    byte_start: cfg.blocks[0].byte_size + cfg.blocks[1].byte_size,
                    byte_size: cfg.blocks[2].byte_size
                },
            ]
        );
        assert_eq!(plan.order.text_size, plan.metrics.text_size);
        assert_eq!(plan.metrics.executable_text_op_count, 5);
        assert_eq!(plan.metrics.covered_text_op_count, 5);
        assert_eq!(plan.metrics.layout_order_block_count, 3);
        assert_eq!(
            cfg.edges,
            vec![
                MachineCfgEdge { from: 0, to: 2, kind: MachineCfgEdgeKind::ConditionalTaken },
                MachineCfgEdge { from: 0, to: 1, kind: MachineCfgEdgeKind::ConditionalFallthrough },
                MachineCfgEdge { from: 1, to: 2, kind: MachineCfgEdgeKind::Jump },
            ]
        );
        assert_eq!(unreachable_machine_block_count(&plan.parsed, cfg), 0);
    }

    #[test]
    fn machine_layout_plan_builds_register_conditional_branch_blocks() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 0".to_string(),
            "li a1, 0".to_string(),
            "bgeu a0, a1, done".to_string(),
            "li a0, 1".to_string(),
            "j done".to_string(),
            "done:".to_string(),
            "ret".to_string(),
        ];

        let plan = MachineLayoutPlan::build(&lines).expect("machine layout plan");
        let cfg = &plan.cfg;
        assert_eq!(cfg.blocks.len(), 3, "expected entry, fallthrough, and done blocks: {:?}", cfg.blocks);
        assert_eq!(cfg.blocks[0].label.as_deref(), Some("entry"));
        assert_eq!(cfg.blocks[0].terminator, MachineTerminator::ConditionalBranch { target: "done".to_string() });
        assert_eq!(
            cfg.edges,
            vec![
                MachineCfgEdge { from: 0, to: 2, kind: MachineCfgEdgeKind::ConditionalTaken },
                MachineCfgEdge { from: 0, to: 1, kind: MachineCfgEdgeKind::ConditionalFallthrough },
                MachineCfgEdge { from: 1, to: 2, kind: MachineCfgEdgeKind::Jump },
            ]
        );
    }

    #[test]
    fn machine_cfg_tracks_call_edges_to_local_helpers() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "call local_helper".to_string(),
            "ret".to_string(),
            "local_helper:".to_string(),
            "li a0, 0".to_string(),
            "ret".to_string(),
        ];

        let plan = MachineLayoutPlan::build(&lines).expect("machine layout plan");
        let cfg = &plan.cfg;
        assert_eq!(cfg.blocks.len(), 2, "expected entry and local helper blocks: {:?}", cfg.blocks);
        assert_eq!(cfg.blocks[0].label.as_deref(), Some("entry"));
        assert_eq!(cfg.blocks[1].label.as_deref(), Some("local_helper"));
        assert!(
            cfg.edges.contains(&MachineCfgEdge { from: 0, to: 1, kind: MachineCfgEdgeKind::Call }),
            "call edge to local helper should be explicit: {:?}",
            cfg.edges
        );
        assert_eq!(plan.metrics.machine_call_edge_count, 1);
        assert_eq!(unreachable_machine_block_count(&plan.parsed, cfg), 0);
    }

    #[test]
    fn machine_reachability_uses_entry_label_not_every_global() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 0".to_string(),
            "ret".to_string(),
            ".global unused_export".to_string(),
            "unused_export:".to_string(),
            "li a0, 1".to_string(),
            "ret".to_string(),
        ];

        let plan = MachineLayoutPlan::build(&lines).expect("machine layout plan");
        assert_eq!(plan.parsed.entry_label.as_deref(), Some("entry"));
        assert_eq!(plan.cfg.blocks.len(), 2, "expected entry and unused export blocks: {:?}", plan.cfg.blocks);
        assert_eq!(plan.metrics.unreachable_machine_block_count, 1);
        assert_eq!(unreachable_machine_block_count(&plan.parsed, &plan.cfg), 1);
    }

    #[test]
    fn machine_layout_order_rejects_missing_duplicate_or_unknown_blocks() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 0".to_string(),
            "beqz a0, done".to_string(),
            "li a0, 1".to_string(),
            "j done".to_string(),
            "done:".to_string(),
            "ret".to_string(),
        ];

        let plan = MachineLayoutPlan::build(&lines).expect("machine layout plan");
        assert!(validate_machine_layout_order(&plan.cfg, &[0, 1]).is_err());
        assert!(validate_machine_layout_order(&plan.cfg, &[0, 1, 1]).is_err());
        assert!(validate_machine_layout_order(&plan.cfg, &[0, 1, 3]).is_err());
        let permuted = build_machine_layout_order(&plan.cfg, vec![2, 0, 1]).expect("permuted layout order should be valid");
        assert_eq!(permuted.block_order, vec![2, 0, 1]);
        assert_eq!(permuted.placed_blocks[0].block_index, 2);
        assert_eq!(permuted.placed_blocks[0].byte_start, 0);
        assert_eq!(permuted.placed_blocks[1].byte_start, plan.cfg.blocks[2].byte_size);
        assert_eq!(permuted.text_size, plan.order.text_size);
    }

    #[test]
    fn machine_layout_plan_rejects_branch_target_outside_text() {
        let lines = vec![
            ".section .text".to_string(),
            ".global entry".to_string(),
            "entry:".to_string(),
            "li a0, 0".to_string(),
            "beqz a0, data_label".to_string(),
            "ret".to_string(),
            ".section .rodata".to_string(),
            "data_label:".to_string(),
            ".word 1".to_string(),
        ];

        let err = MachineLayoutPlan::build(&lines).expect_err("branch targets outside text blocks should be rejected");
        assert!(err.message.contains("does not start a machine block"), "unexpected error for invalid CFG target: {}", err.message);
    }

    #[test]
    fn generated_functions_use_shared_epilogue_tail() {
        let ir = IrModule {
            name: "shape_test".to_string(),
            generic_contracts: Default::default(),
            source_type_origins: Default::default(),
            nominal_identities: Default::default(),
            source_callable_targets: Default::default(),
            entry_selection: crate::ir::IrEntrySelection::Implicit,
            items: vec![IrItem::Action(IrAction {
                name: "shape".to_string(),
                entry_cells: None,
                source_dispositions: vec![],
                successor_relations: vec![],
                audit_claims: vec![],
                params: vec![],
                return_type: Some(IrType::U64),
                state_transition_edges: vec![],
                protocol_role_candidates: vec![],
                effects: EffectFacts::empty(),
                scheduler_hints: SchedulerHints::default(),
                body: IrBody {
                    parameter_spans: Vec::new(),
                    runtime_source_spans: Vec::new(),
                    source_bindings: Vec::new(),
                    cell_bindings: Vec::new(),
                    consume_set: vec![],
                    read_refs: vec![],
                    create_set: vec![],
                    mutate_set: vec![],
                    write_intents: vec![],
                    bounded_collection_ops: vec![],
                    borrow_regions: vec![],
                    trusted_external_calls: vec![],
                    enforced_claims: vec![],
                    materialized_branches: Vec::new(),
                    zk_origins: vec![],
                    blocks: vec![IrBlock {
                        id: BlockId(0),
                        instructions: vec![],
                        terminator: IrTerminator::Return(Some(IrOperand::Const(IrConst::U64(7)))),
                        failure: None,
                    }],
                },
            })],
            external_type_defs: vec![],
            external_callable_abis: vec![],
            enum_fixed_sizes: HashMap::new(),
            enum_layouts: HashMap::new(),
        };
        let assembly = CodeGenerator::new(CodegenOptions::default()).generate(&ir, ArtifactFormat::RiscvAssembly).unwrap();
        let assembly = String::from_utf8(assembly).unwrap();
        let shape_start = assembly.find("shape:\n").expect("shape function label");
        let runtime_start =
            assembly[shape_start..].find(".section .text").map(|offset| shape_start + offset).unwrap_or(assembly.len());
        let shape_assembly = &assembly[shape_start..runtime_start];

        assert!(shape_assembly.contains("j .Lshape_epilogue"), "return sites should jump to the shared epilogue:\n{}", shape_assembly);
        assert_eq!(
            shape_assembly.matches(".Lshape_epilogue:").count(),
            1,
            "a function should emit one shared epilogue label:\n{}",
            shape_assembly
        );
        assert_eq!(
            shape_assembly.matches("ret").count(),
            1,
            "a function should emit one physical return in its shared epilogue:\n{}",
            shape_assembly
        );
    }
}

#[cfg(all(test, feature = "vm-runner"))]
mod cost_experiments;
