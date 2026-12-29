use crate::schema::MachineRange;

const ELF64_HEADER_SIZE: usize = 64;
const ELF64_PROGRAM_HEADER_SIZE: usize = 56;
const ELF64_SECTION_HEADER_SIZE: usize = 64;
const EM_RISCV: u16 = 243;
const ET_EXEC: u16 = 2;
const PT_LOAD: u32 = 1;
/// The page every PT_LOAD image is mapped in whole.
const PAGE_SIZE: u64 = 4096;
const PF_X: u32 = 1;
const PF_R: u32 = 4;
const SHF_ALLOC: u64 = 0x2;
const SHF_EXECINSTR: u64 = 0x4;
const SHT_PROGBITS: u32 = 1;
const SHT_STRTAB: u32 = 3;
const SHT_RELA: u32 = 4;
const SHT_DYNAMIC: u32 = 6;
const SHT_REL: u32 = 9;
const SHT_DYNSYM: u32 = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfErrorKind {
    Truncated,
    InvalidHeader,
    UnsupportedClass,
    UnsupportedEndian,
    UnsupportedType,
    UnsupportedMachine,
    InvalidTable,
    InvalidSection,
    ProhibitedLinkState,
    MissingText,
    InvalidInstruction,
    InvalidBranchTarget,
    BudgetExceeded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfParseError {
    pub kind: ElfErrorKind,
    pub message: String,
}

impl ElfParseError {
    fn new(kind: ElfErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

impl std::fmt::Display for ElfParseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ElfParseError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfSection {
    pub name: String,
    pub section_type: u32,
    pub flags: u64,
    pub address: u64,
    pub offset: u64,
    pub size: u64,
}

impl ElfSection {
    pub fn range(&self) -> MachineRange {
        MachineRange { start: self.address, end: self.address.saturating_add(self.size) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElfSegment {
    pub flags: u32,
    pub offset: u64,
    pub virtual_address: u64,
    pub file_size: u64,
    pub memory_size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedControlFlow {
    pub address: u64,
    pub target: u64,
    pub kind: DecodedControlFlowKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodedInstruction {
    pub address: u64,
    pub word: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackAdjustment {
    pub address: u64,
    pub delta: i64,
}

struct DecodedText {
    instructions: Vec<DecodedInstruction>,
    stack_adjustments: Vec<StackAdjustment>,
    syscall_addresses: Vec<u64>,
    control_flow: Vec<DecodedControlFlow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodedControlFlowKind {
    ConditionalBranch,
    DirectJump,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedElf {
    pub entry: u64,
    pub sections: Vec<ElfSection>,
    pub segments: Vec<ElfSegment>,
    pub text: ElfSection,
    pub rodata: ElfSection,
    pub instruction_count: u64,
    pub instructions: Vec<DecodedInstruction>,
    pub stack_adjustments: Vec<StackAdjustment>,
    pub syscall_addresses: Vec<u64>,
    pub control_flow: Vec<DecodedControlFlow>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ElfSummary {
    pub class: String,
    pub endian: String,
    pub machine: String,
    pub entry: u64,
    pub text_range: MachineRange,
    pub text_size_bytes: u64,
    pub rodata_range: MachineRange,
    pub rodata_size_bytes: u64,
    pub instruction_count: u64,
    pub syscall_count: usize,
    pub section_count: usize,
    pub load_segment_count: usize,
}

impl ParsedElf {
    pub fn summary(&self) -> ElfSummary {
        ElfSummary {
            class: "ELF64".to_string(),
            endian: "little".to_string(),
            machine: "RISC-V".to_string(),
            entry: self.entry,
            text_range: self.text.range(),
            text_size_bytes: self.text.size,
            rodata_range: self.rodata.range(),
            rodata_size_bytes: self.rodata.size,
            instruction_count: self.instruction_count,
            syscall_count: self.syscall_addresses.len(),
            section_count: self.sections.len(),
            load_segment_count: self.segments.len(),
        }
    }

    pub fn bytes_for_range<'a>(&self, artifact: &'a [u8], range: MachineRange) -> Result<&'a [u8], ElfParseError> {
        let section =
            self.sections.iter().find(|section| section.flags & SHF_ALLOC != 0 && section.range().contains_range(range)).ok_or_else(
                || {
                    ElfParseError::new(
                        ElfErrorKind::InvalidSection,
                        format!("machine range {:#x}..{:#x} is outside all ELF sections", range.start, range.end),
                    )
                },
            )?;
        let relative = range
            .start
            .checked_sub(section.address)
            .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidSection, "machine range begins before its ELF section"))?;
        let start = section
            .offset
            .checked_add(relative)
            .and_then(|value| usize::try_from(value).ok())
            .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidSection, "machine range file offset overflows usize"))?;
        let len = usize::try_from(range.len())
            .map_err(|_| ElfParseError::new(ElfErrorKind::InvalidSection, "machine range length overflows usize"))?;
        let end = start
            .checked_add(len)
            .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidSection, "machine range end overflows usize"))?;
        artifact.get(start..end).ok_or_else(|| ElfParseError::new(ElfErrorKind::Truncated, "machine range exceeds artifact bytes"))
    }
}

pub fn parse_elf(bytes: &[u8], max_instructions: u64) -> Result<ParsedElf, ElfParseError> {
    if bytes.len() < ELF64_HEADER_SIZE {
        return Err(ElfParseError::new(ElfErrorKind::Truncated, "ELF header is truncated"));
    }
    if bytes.get(0..4) != Some(b"\x7fELF") {
        return Err(ElfParseError::new(ElfErrorKind::InvalidHeader, "artifact is not ELF"));
    }
    if bytes[4] != 2 {
        return Err(ElfParseError::new(ElfErrorKind::UnsupportedClass, "checker requires ELF64"));
    }
    if bytes[5] != 1 {
        return Err(ElfParseError::new(ElfErrorKind::UnsupportedEndian, "checker requires little-endian ELF"));
    }
    if bytes[6] != 1 || bytes[7..16].iter().any(|byte| *byte != 0) || read_u32(bytes, 20)? != 1 || read_u32(bytes, 48)? != 0 {
        return Err(ElfParseError::new(ElfErrorKind::InvalidHeader, "ELF version is not 1"));
    }
    if read_u16(bytes, 16)? != ET_EXEC {
        return Err(ElfParseError::new(ElfErrorKind::UnsupportedType, "checker requires ET_EXEC"));
    }
    if read_u16(bytes, 18)? != EM_RISCV {
        return Err(ElfParseError::new(ElfErrorKind::UnsupportedMachine, "checker requires EM_RISCV"));
    }
    if usize::from(read_u16(bytes, 52)?) != ELF64_HEADER_SIZE {
        return Err(ElfParseError::new(ElfErrorKind::InvalidHeader, "unexpected ELF64 header size"));
    }

    let entry = read_u64(bytes, 24)?;
    let program_offset = read_u64(bytes, 32)?;
    let section_offset = read_u64(bytes, 40)?;
    let program_entry_size = usize::from(read_u16(bytes, 54)?);
    let program_count = usize::from(read_u16(bytes, 56)?);
    let section_entry_size = usize::from(read_u16(bytes, 58)?);
    let section_count = usize::from(read_u16(bytes, 60)?);
    let shstr_index = usize::from(read_u16(bytes, 62)?);

    if program_count == 0 || program_entry_size != ELF64_PROGRAM_HEADER_SIZE {
        return Err(ElfParseError::new(ElfErrorKind::InvalidTable, "ELF must have standard ELF64 program headers"));
    }
    if section_count < 4 || section_entry_size != ELF64_SECTION_HEADER_SIZE || shstr_index >= section_count {
        return Err(ElfParseError::new(
            ElfErrorKind::InvalidTable,
            "ELF must contain null, .text, .rodata, and .shstrtab section headers",
        ));
    }

    let program_table = checked_table(bytes, program_offset, program_entry_size, program_count, "program header")?;
    let mut segments = Vec::new();
    for header in program_table.chunks_exact(program_entry_size) {
        if read_u32(header, 0)? != PT_LOAD {
            return Err(ElfParseError::new(ElfErrorKind::ProhibitedLinkState, "checker permits only PT_LOAD program headers"));
        }
        let segment = ElfSegment {
            flags: read_u32(header, 4)?,
            offset: read_u64(header, 8)?,
            virtual_address: read_u64(header, 16)?,
            file_size: read_u64(header, 32)?,
            memory_size: read_u64(header, 40)?,
        };
        checked_file_range(bytes, segment.offset, segment.file_size, "PT_LOAD")?;
        if segment.memory_size < segment.file_size {
            return Err(ElfParseError::new(ElfErrorKind::InvalidTable, "PT_LOAD memory size is smaller than file size"));
        }
        if segment.virtual_address.checked_add(segment.memory_size).is_none() {
            return Err(ElfParseError::new(ElfErrorKind::InvalidTable, "PT_LOAD virtual range overflows"));
        }
        if segment.flags != PF_R | PF_X && segment.flags != PF_R {
            return Err(ElfParseError::new(
                ElfErrorKind::ProhibitedLinkState,
                "CellScript ELF PT_LOAD segments must be read/execute or read-only, and never writable",
            ));
        }
        segments.push(segment);
    }
    // The emitted profile has at most two immutable images: the executable
    // text and the read-only data. Another could overwrite the bytes selected
    // below, including through page rounding.
    if segments.len() > 2 || segments.iter().filter(|segment| segment.flags & PF_X != 0).count() != 1 {
        return Err(ElfParseError::new(
            ElfErrorKind::InvalidTable,
            "checker requires one executable PT_LOAD image and at most one read-only data image",
        ));
    }
    if !segments.iter().any(|segment| segment.flags & PF_X != 0 && segment_contains(segment, entry)) {
        return Err(ElfParseError::new(ElfErrorKind::InvalidTable, "ELF entry is not contained in an executable PT_LOAD segment"));
    }

    let section_table = checked_table(bytes, section_offset, section_entry_size, section_count, "section header")?;
    let string_header = section_table
        .get(shstr_index * section_entry_size..(shstr_index + 1) * section_entry_size)
        .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidTable, "section string table header is missing"))?;
    if read_u32(string_header, 4)? != SHT_STRTAB || read_u64(string_header, 8)? != 0 || read_u64(string_header, 16)? != 0 {
        return Err(ElfParseError::new(ElfErrorKind::InvalidSection, "section-name table has an invalid type, flags, or address"));
    }
    let string_offset = read_u64(string_header, 24)?;
    let string_size = read_u64(string_header, 32)?;
    let strings = checked_file_range(bytes, string_offset, string_size, ".shstrtab")?;

    let mut sections = Vec::with_capacity(section_count.saturating_sub(1));
    for (index, header) in section_table.chunks_exact(section_entry_size).enumerate() {
        if index == 0 {
            if header.iter().any(|byte| *byte != 0) {
                return Err(ElfParseError::new(ElfErrorKind::InvalidSection, "ELF null section header is not zero"));
            }
            continue;
        }
        let name_offset = usize::try_from(read_u32(header, 0)?)
            .map_err(|_| ElfParseError::new(ElfErrorKind::InvalidSection, "section name offset overflows usize"))?;
        // Peek the raw table bytes before allocating a name: only the three
        // canonical names can ever be admitted, so a header pointing at
        // anything else (including a repeated megabyte-scale entry) is
        // rejected without the copy.
        if ![".text\0", ".rodata\0", ".shstrtab\0"]
            .iter()
            .any(|prefix| strings.get(name_offset..).is_some_and(|rest| rest.starts_with(prefix.as_bytes())))
        {
            return Err(ElfParseError::new(
                ElfErrorKind::InvalidSection,
                "section name is outside the admitted .text/.rodata/.shstrtab set",
            ));
        }
        let name = read_c_string(strings, name_offset)?;
        let section = ElfSection {
            name,
            section_type: read_u32(header, 4)?,
            flags: read_u64(header, 8)?,
            address: read_u64(header, 16)?,
            offset: read_u64(header, 24)?,
            size: read_u64(header, 32)?,
        };
        if section.address.checked_add(section.size).is_none() {
            return Err(ElfParseError::new(ElfErrorKind::InvalidSection, "section virtual range overflows"));
        }
        checked_file_range(bytes, section.offset, section.size, &section.name)?;
        if matches!(section.section_type, SHT_RELA | SHT_DYNAMIC | SHT_REL | SHT_DYNSYM)
            || matches!(section.name.as_str(), ".dynamic" | ".dynsym" | ".dynstr" | ".interp" | ".plt" | ".got" | ".got.plt")
        {
            return Err(ElfParseError::new(
                ElfErrorKind::ProhibitedLinkState,
                format!("prohibited dynamic or relocation section '{}'", section.name),
            ));
        }
        sections.push(section);
    }
    sections.sort_by(|a, b| a.name.cmp(&b.name));
    if sections.windows(2).any(|pair| pair[0].name == pair[1].name) {
        return Err(ElfParseError::new(ElfErrorKind::InvalidSection, "ELF contains duplicate section names"));
    }
    if sections.len() != 3
        || sections.iter().map(|section| section.name.as_str()).collect::<Vec<_>>() != [".rodata", ".shstrtab", ".text"]
    {
        return Err(ElfParseError::new(
            ElfErrorKind::InvalidSection,
            "checker permits exactly .text, .rodata, and .shstrtab sections",
        ));
    }

    let text = sections
        .iter()
        .find(|section| section.name == ".text")
        .cloned()
        .ok_or_else(|| ElfParseError::new(ElfErrorKind::MissingText, "ELF has no .text section"))?;
    let rodata = sections
        .iter()
        .find(|section| section.name == ".rodata")
        .cloned()
        .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidSection, "ELF has no .rodata section"))?;
    if text.section_type != SHT_PROGBITS
        || text.flags != SHF_ALLOC | SHF_EXECINSTR
        || text.size == 0
        || text.size % 4 != 0
        || text.address % 4 != 0
        || entry % 4 != 0
    {
        return Err(ElfParseError::new(ElfErrorKind::InvalidSection, ".text must be non-empty, executable, and four-byte aligned"));
    }
    if rodata.section_type != SHT_PROGBITS || rodata.flags != SHF_ALLOC {
        return Err(ElfParseError::new(ElfErrorKind::InvalidSection, ".rodata must not be executable"));
    }
    if !text.range().contains(entry) {
        return Err(ElfParseError::new(ElfErrorKind::InvalidSection, "ELF entry is outside .text"));
    }
    // Each image is exactly one allocated section. The VM maps whole pages
    // with a segment's permissions and runs every byte a segment maps, so a
    // byte mapped beside `.text` would execute without ever being decoded,
    // and a `.rodata` byte mapped executable could be entered by a jump.
    let text_image = segments.iter().find(|segment| segment.flags & PF_X != 0).ok_or_else(|| {
        ElfParseError::new(ElfErrorKind::InvalidTable, "ELF entry is not contained in an executable PT_LOAD segment")
    })?;
    let data_image = segments.iter().find(|segment| segment.flags & PF_X == 0);
    for (section, image) in [(&text, Some(text_image)), (&rodata, data_image)] {
        if section.size == 0 {
            continue;
        }
        let Some(segment) = image else {
            return Err(ElfParseError::new(
                ElfErrorKind::ProhibitedLinkState,
                "checker requires a separate read-only PT_LOAD image for .rodata: it must never be mapped executable",
            ));
        };
        if segment.offset != section.offset
            || segment.virtual_address != section.address
            || segment.file_size != section.size
            || segment.memory_size != section.size
        {
            return Err(ElfParseError::new(
                ElfErrorKind::InvalidSection,
                format!("ELF section '{}' differs from its file-backed PT_LOAD mapping", section.name),
            ));
        }
    }
    if rodata.size != 0 && text.range().start < rodata.range().end && rodata.range().start < text.range().end {
        return Err(ElfParseError::new(ElfErrorKind::InvalidSection, "allocated sections overlap"));
    }
    if let Some(data) = data_image {
        let text_pages_end =
            text_image.virtual_address.checked_add(text_image.memory_size).map(|end| end.div_ceil(PAGE_SIZE) * PAGE_SIZE);
        if data.virtual_address < text_image.virtual_address || text_pages_end.is_none_or(|end| end > data.virtual_address) {
            return Err(ElfParseError::new(
                ElfErrorKind::ProhibitedLinkState,
                ".rodata must begin on a page of its own after the executable PT_LOAD segment",
            ));
        }
    }

    let instruction_count = text.size / 4;
    if instruction_count > max_instructions {
        return Err(ElfParseError::new(
            ElfErrorKind::BudgetExceeded,
            format!("ELF instruction count {} exceeds budget {}", instruction_count, max_instructions),
        ));
    }
    let text_bytes = checked_file_range(bytes, text.offset, text.size, ".text")?;
    let decoded = validate_instructions(text_bytes, text.address, text.range())?;
    for flow in &decoded.control_flow {
        let target = &decoded.instructions[((flow.target - text.address) / 4) as usize];
        if target.word & 0x7f == 0x67 && target.word != 0x00008067 {
            return Err(ElfParseError::new(
                ElfErrorKind::InvalidBranchTarget,
                "control flow enters the second instruction of a PC-relative call",
            ));
        }
    }

    Ok(ParsedElf {
        entry,
        sections,
        segments,
        text,
        rodata,
        instruction_count,
        instructions: decoded.instructions,
        stack_adjustments: decoded.stack_adjustments,
        syscall_addresses: decoded.syscall_addresses,
        control_flow: decoded.control_flow,
    })
}

fn validate_instructions(bytes: &[u8], base: u64, text_range: MachineRange) -> Result<DecodedText, ElfParseError> {
    let mut instructions = Vec::new();
    let mut stack_adjustments = Vec::new();
    let mut syscalls = Vec::new();
    let mut control_flow = Vec::new();
    // `ra` is written only by the two call forms, which store the address of
    // the instruction after the call, and by `ld ra`, which the lowering
    // record analysis (`checker::frame_flow`) pairs with a slot the function
    // saved on every path. Arithmetic or a narrow load into `ra` could aim a
    // later `ret` at any byte the checker never decoded as an instruction.
    for (index, chunk) in bytes.chunks_exact(4).enumerate() {
        let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let address = base + (index as u64) * 4;
        let opcode = word & 0x7f;
        let Some(decoded) = crate::machine::decode(word) else {
            return Err(ElfParseError::new(
                ElfErrorKind::InvalidInstruction,
                format!("instruction {:#010x} at {:#x} is outside the CellScript RV64 allowlist", word, address),
            ));
        };
        validate_stack_pointer_write(bytes, index, word, address, &mut stack_adjustments)?;
        let rd = (word >> 7) & 0x1f;
        if decoded.effects().writes_register(1)
            && !matches!(
                decoded.operation(),
                crate::machine::Operation::Jal { rd: 1, .. }
                    | crate::machine::Operation::Jalr { rd: 1, .. }
                    | crate::machine::Operation::Auipc { rd: 1, .. }
                    | crate::machine::Operation::Load { rd: 1, bytes: 8, .. }
            )
        {
            return Err(ElfParseError::new(
                ElfErrorKind::InvalidInstruction,
                format!("instruction {word:#010x} at {address:#x} writes the return address outside the call and restore forms"),
            ));
        }
        // `auipc ra` is the address half of a call and of nothing else:
        // immediately followed by its `jalr ra`, it can only reach the call
        // target `decode_call_target` resolves and bounds.
        if opcode == 0x17 && rd == 1 {
            let next = instruction_word(bytes, index + 1)?;
            if next & 0x7f != 0x67 || (next >> 7) & 0x1f != 1 || (next >> 12) & 0x7 != 0 || (next >> 15) & 0x1f != 1 {
                return Err(ElfParseError::new(
                    ElfErrorKind::InvalidInstruction,
                    format!("auipc ra at {address:#x} is not immediately followed by the jalr call it addresses"),
                ));
            }
        }
        instructions.push(DecodedInstruction { address, word });
        if word == 0x0000_0073 {
            syscalls.push(address);
        }
        let target = match decoded.effects().control {
            crate::machine::ControlFlow::Conditional { offset } => {
                Some((add_signed(address, offset), DecodedControlFlowKind::ConditionalBranch))
            }
            crate::machine::ControlFlow::Direct { offset } => Some((add_signed(address, offset), DecodedControlFlowKind::DirectJump)),
            crate::machine::ControlFlow::Indirect { .. } if word != 0x0000_8067 => {
                Some((decode_call_target(bytes, index, word, address)?, DecodedControlFlowKind::DirectJump))
            }
            _ => None,
        };
        if let Some((target, kind)) = target {
            if target % 4 != 0 || !text_range.contains(target) {
                return Err(ElfParseError::new(
                    ElfErrorKind::InvalidBranchTarget,
                    format!("control-flow target {:#x} from {:#x} is outside aligned .text", target, address),
                ));
            }
            control_flow.push(DecodedControlFlow { address, target, kind });
        }
    }
    Ok(DecodedText { instructions, stack_adjustments, syscall_addresses: syscalls, control_flow })
}

fn decode_call_target(bytes: &[u8], index: usize, word: u32, address: u64) -> Result<u64, ElfParseError> {
    let rd = (word >> 7) & 0x1f;
    let funct3 = (word >> 12) & 0x7;
    let rs1 = (word >> 15) & 0x1f;
    if rd != 1 || rs1 != 1 || funct3 != 0 || index == 0 {
        return Err(ElfParseError::new(
            ElfErrorKind::InvalidInstruction,
            format!("jalr at {address:#x} is neither ret nor a canonical auipc/jalr call"),
        ));
    }
    let previous = instruction_word(bytes, index - 1)?;
    if previous & 0x7f != 0x17 || (previous >> 7) & 0x1f != 1 {
        return Err(ElfParseError::new(
            ElfErrorKind::InvalidInstruction,
            format!("jalr call at {address:#x} is not immediately preceded by 'auipc ra'"),
        ));
    }
    let high = sign_extend(previous & 0xffff_f000, 32);
    let low = sign_extend(word >> 20, 12);
    Ok(add_signed(address - 4, high.saturating_add(low)) & !1)
}

fn validate_stack_pointer_write(
    bytes: &[u8],
    index: usize,
    word: u32,
    address: u64,
    adjustments: &mut Vec<StackAdjustment>,
) -> Result<(), ElfParseError> {
    let opcode = word & 0x7f;
    let rd = (word >> 7) & 0x1f;
    if rd != 2 || !crate::machine::decode(word).is_some_and(|instruction| instruction.effects().writes_register(2)) {
        return Ok(());
    }
    let rs1 = (word >> 15) & 0x1f;
    let funct3 = (word >> 12) & 0x7;
    if opcode == 0x13 && funct3 == 0 && rs1 == 2 {
        adjustments.push(StackAdjustment { address, delta: sign_extend(word >> 20, 12) });
        return Ok(());
    }
    let rs2 = (word >> 20) & 0x1f;
    if opcode == 0x33 && funct3 == 0 && (word >> 25) & 0x7f == 0 && rs1 == 2 {
        let delta = preceding_frame_constant(bytes, index, rs2).ok_or_else(|| {
            ElfParseError::new(
                ElfErrorKind::InvalidInstruction,
                format!("stack adjustment at {address:#x} does not use an immediately materialised bounded constant"),
            )
        })?;
        adjustments.push(StackAdjustment { address, delta });
        return Ok(());
    }
    Err(ElfParseError::new(
        ElfErrorKind::InvalidInstruction,
        format!("instruction at {address:#x} writes sp outside the canonical frame-adjustment forms"),
    ))
}

fn preceding_frame_constant(bytes: &[u8], index: usize, register: u32) -> Option<i64> {
    if index == 0 || matches!(register, 0 | 2) {
        return None;
    }
    let addi = instruction_word(bytes, index - 1).ok()?;
    // The assembler omits the trailing ADDI when a frame displacement has
    // zero low bits. LUI alone still defines the complete signed RV64 value.
    if addi & 0x7f == 0x37 && (addi >> 7) & 0x1f == register {
        return Some(sign_extend(addi & 0xffff_f000, 32));
    }
    if index < 2 {
        return None;
    }
    let lui = instruction_word(bytes, index - 2).ok()?;
    if addi & 0x7f != 0x13
        || (addi >> 12) & 0x7 != 0
        || (addi >> 7) & 0x1f != register
        || (addi >> 15) & 0x1f != register
        || lui & 0x7f != 0x37
        || (lui >> 7) & 0x1f != register
    {
        return None;
    }
    Some(sign_extend(lui & 0xffff_f000, 32).saturating_add(sign_extend(addi >> 20, 12)))
}

fn instruction_word(bytes: &[u8], index: usize) -> Result<u32, ElfParseError> {
    let offset =
        index.checked_mul(4).ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidInstruction, "instruction offset overflows"))?;
    read_u32(bytes, offset)
}

#[cfg(test)]
fn instruction_is_allowed(word: u32) -> bool {
    crate::machine::decode(word).is_some()
}

fn sign_extend(value: u32, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((i64::from(value)) << shift) >> shift
}

fn add_signed(base: u64, offset: i64) -> u64 {
    // RV64 PC arithmetic wraps. The caller then rejects targets outside .text;
    // saturating an underflow to zero could fabricate an in-text CFG edge.
    base.wrapping_add_signed(offset)
}

fn segment_contains(segment: &ElfSegment, address: u64) -> bool {
    segment.virtual_address <= address && address < segment.virtual_address.saturating_add(segment.memory_size)
}

fn checked_table<'a>(bytes: &'a [u8], offset: u64, entry_size: usize, count: usize, label: &str) -> Result<&'a [u8], ElfParseError> {
    let size = entry_size
        .checked_mul(count)
        .and_then(|size| u64::try_from(size).ok())
        .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidTable, format!("{} table size overflows", label)))?;
    checked_file_range(bytes, offset, size, label)
}

fn checked_file_range<'a>(bytes: &'a [u8], offset: u64, size: u64, label: &str) -> Result<&'a [u8], ElfParseError> {
    let start = usize::try_from(offset)
        .map_err(|_| ElfParseError::new(ElfErrorKind::InvalidTable, format!("{} offset overflows usize", label)))?;
    let len = usize::try_from(size)
        .map_err(|_| ElfParseError::new(ElfErrorKind::InvalidTable, format!("{} size overflows usize", label)))?;
    let end = start
        .checked_add(len)
        .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidTable, format!("{} range overflows usize", label)))?;
    bytes.get(start..end).ok_or_else(|| ElfParseError::new(ElfErrorKind::Truncated, format!("{} exceeds artifact bytes", label)))
}

fn read_c_string(bytes: &[u8], offset: usize) -> Result<String, ElfParseError> {
    let rest = bytes
        .get(offset..)
        .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidSection, "section name offset exceeds .shstrtab"))?;
    let end = rest
        .iter()
        .position(|byte| *byte == 0)
        .ok_or_else(|| ElfParseError::new(ElfErrorKind::InvalidSection, "section name is not NUL terminated"))?;
    let value = std::str::from_utf8(&rest[..end])
        .map_err(|_| ElfParseError::new(ElfErrorKind::InvalidSection, "section name is not UTF-8"))?;
    Ok(value.to_string())
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, ElfParseError> {
    let slice =
        bytes.get(offset..offset + 2).ok_or_else(|| ElfParseError::new(ElfErrorKind::Truncated, "ELF u16 field is truncated"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, ElfParseError> {
    let slice =
        bytes.get(offset..offset + 4).ok_or_else(|| ElfParseError::new(ElfErrorKind::Truncated, "ELF u32 field is truncated"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u64(bytes: &[u8], offset: usize) -> Result<u64, ElfParseError> {
    let slice =
        bytes.get(offset..offset + 8).ok_or_else(|| ElfParseError::new(ElfErrorKind::Truncated, "ELF u64 field is truncated"))?;
    Ok(u64::from_le_bytes([slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7]]))
}

#[cfg(test)]
mod tests {
    use super::instruction_is_allowed;

    #[test]
    fn pc_relative_underflow_is_not_saturated_into_a_false_text_target() {
        let bytes = 0xfe000ee3u32.to_le_bytes(); // beq x0,x0,-4 at PC zero.
        let error = super::validate_instructions(&bytes, 0, super::MachineRange { start: 0, end: 4 })
            .err()
            .expect("wrapped target is outside text");
        assert_eq!(error.kind, super::ElfErrorKind::InvalidBranchTarget);
        assert_eq!(super::add_signed(u64::MAX - 1, 4), 2);
    }

    #[test]
    fn an_auipc_into_ra_is_admitted_only_as_the_first_half_of_a_call() {
        // `auipc ra` then a store that no longer reads as a call.
        for function in 0..=3 {
            let words = [0x00000097, (2 << 15) | (function << 12) | (1 << 7) | 0x23, 0x00008067];
            let bytes = words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
            let error = super::validate_instructions(&bytes, 0x10000, super::MachineRange { start: 0x10000, end: 0x1000c })
                .err()
                .expect("an unpaired auipc must reject");
            assert!(error.message.contains("not immediately followed by the jalr call"), "{error}");
        }
        // A branch whose immediate bits look like a `jalr ra` in its low twelve
        // bits is still not the call.
        let mut words = vec![0x00000013u32; 515];
        words[0] = 0x00000097;
        words[1] = 0x000010e3; // bne x0, x0, 2048: immediate bits 11:7 are 1.
        words[2] = 0x00008067;
        let bytes = words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
        let error = super::validate_instructions(&bytes, 0x10000, super::MachineRange { start: 0x10000, end: 0x1080c })
            .err()
            .expect("an unpaired auipc must reject");
        assert!(error.message.contains("not immediately followed by the jalr call"), "{error}");
        // The complete pair is a call, wherever its target lies.
        let words = [0x00000097, 0x008080e7 /* jalr ra, 8(ra) */, 0x00008067];
        let bytes = words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
        let decoded = super::validate_instructions(&bytes, 0x10000, super::MachineRange { start: 0x10000, end: 0x1000c }).unwrap();
        // The auipc at 0x10000 makes ra 0x10000; the jalr adds 8.
        assert_eq!(decoded.control_flow[0].target, 0x10008);
    }

    #[test]
    fn arithmetic_and_narrow_loads_cannot_write_the_return_address() {
        // addi ra, sp, 8: a frame address aimed at a `ret`.
        for word in [
            (2 << 15) | (1 << 7) | 0x13,
            (1 << 12) | (1 << 7) | 0x37,              /* lui ra, 1 */
            (31 << 20) | (5 << 15) | (1 << 7) | 0x33, /* add ra, t0, t6 */
            (2 << 15) | (4 << 12) | (1 << 7) | 0x03,  /* lbu ra, 0(sp) */
        ] {
            let bytes = [word, 0x00000013, 0x00008067].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
            let error = super::validate_instructions(&bytes, 0x10000, super::MachineRange { start: 0x10000, end: 0x1000c })
                .err()
                .unwrap_or_else(|| panic!("{word:#010x} writes ra outside the call forms"));
            assert!(error.message.contains("writes the return address outside the call and restore forms"), "{error}");
        }
        // No other load width is even decodable.
        for width in [0, 1, 2, 5, 6] {
            let words = [(width << 12) | (2 << 15) | (1 << 7) | 0x03, 0x00000013, 0x00008067];
            let bytes = words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
            let error = super::validate_instructions(&bytes, 0x10000, super::MachineRange { start: 0x10000, end: 0x1000c })
                .err()
                .unwrap_or_else(|| panic!("load width {width} is outside the allowlist"));
            assert!(error.message.contains("outside the CellScript RV64 allowlist"), "{error}");
        }
        // `ld ra, 0(sp)` is the restore form; whether the slot holds a saved
        // return address is the lowering record analysis's question.
        let words = [(2 << 15) | (3 << 12) | (1 << 7) | 0x03, 0x00000013, 0x00008067];
        let bytes = words.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
        assert!(super::validate_instructions(&bytes, 0x10000, super::MachineRange { start: 0x10000, end: 0x1000c }).is_ok());
    }

    #[test]
    fn frame_adjustments_accept_complete_lui_values_and_reject_runtime_sources() {
        // Large nested Cell buffers can make an entry frame exactly 19 pages.
        for (upper, expected) in [(0x0001_3000, 77_824), (0xfffe_d000, -77_824)] {
            let lui = upper | (31 << 7) | 0x37;
            let adjust = (31 << 20) | (2 << 15) | (2 << 7) | 0x33;
            let bytes: Vec<_> = [lui, adjust].into_iter().flat_map(u32::to_le_bytes).collect();
            let mut adjustments = Vec::new();
            super::validate_stack_pointer_write(&bytes, 1, adjust, 4, &mut adjustments).unwrap();
            assert_eq!(adjustments[0].delta, expected);
            // Changing the source register must not inherit the preceding LUI.
            let changed = adjust ^ (1 << 20);
            assert!(super::validate_stack_pointer_write(&bytes, 1, changed, 4, &mut Vec::new()).is_err());
            // A load is runtime-dependent even if it writes the same register.
            let load = (2 << 15) | (3 << 12) | (31 << 7) | 0x03;
            let bytes: Vec<_> = [load, adjust].into_iter().flat_map(u32::to_le_bytes).collect();
            assert!(super::validate_stack_pointer_write(&bytes, 1, adjust, 4, &mut Vec::new()).is_err());
        }
        assert_eq!(super::preceding_frame_constant(&0x0000_0137u32.to_le_bytes(), 1, 2), None);
        assert_eq!(super::preceding_frame_constant(&0x0000_0037u32.to_le_bytes(), 1, 0), None);
    }

    #[test]
    fn allowlist_accepts_only_the_emitted_sltiu_seqz_form() {
        assert!(instruction_is_allowed(0x0015_3e13));
        assert!(!instruction_is_allowed(0x0025_3e13));
    }

    #[test]
    fn allowlist_accepts_rori_but_rejects_neighboring_reserved_shift_immediate() {
        // rori s3, s3, 32 (funct6=0b011000, shamt=32).
        assert!(instruction_is_allowed(0x6209_d993));
        // Same registers/shamt under the next, unallocated funct6.
        assert!(!instruction_is_allowed(0x6609_d993));
    }

    #[test]
    fn allowlist_accepts_roriw_but_rejects_neighboring_reserved_shift_immediate() {
        // roriw s3, s3, 17 (funct7=0b0110000, shamt=17).
        assert!(instruction_is_allowed(0x6119_d99b));
        // Same registers/shamt under the next, unallocated funct7.
        assert!(!instruction_is_allowed(0x6319_d99b));
    }
}
