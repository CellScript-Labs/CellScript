//! ELF bindings, control flow, stack discipline and syscall sites.
use super::*;

pub(super) fn validate_elf_binding(artifact: &[u8], record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    if !elf.text.range().contains_range(record.text_range) {
        return Err(CheckerError::new(CheckerRejectionCode::V2412ElfSectionInvalid, "record text range is outside ELF .text"));
    }
    if record.artifact_size_bytes != artifact.len() as u64 || record.text_range.start < elf.entry {
        return Err(CheckerError::new(
            CheckerRejectionCode::V2409ArtifactIdentityMismatch,
            "record artifact size/text identity disagrees with ELF",
        ));
    }
    validate_startup(record, elf)?;
    Ok(())
}

/// The producer excludes its five-word bootstrap from lowering blocks. Bind
/// that entire prefix independently, including the VM's real entry and exit.
pub(super) fn validate_startup(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    let invalid = || {
        CheckerError::new(
            CheckerRejectionCode::V2414ControlFlowInvalid,
            "ELF startup does not enter the checked entry and exit profile",
        )
    };
    if elf.entry != elf.text.address
        || record.text_range.start != elf.entry.checked_add(20).ok_or_else(invalid)?
        || record.text_range.end != elf.text.range().end
    {
        return Err(invalid());
    }
    let words = elf.instructions.get(..5).ok_or_else(invalid)?;
    if words[2].word != 0x000008b7 || words[3].word != 0x05d88893 || words[4].word != 0x00000073 {
        return Err(invalid());
    }
    // An entry that needs the explicit parameter ABI gets a fixed stub instead
    // of the call: load exit code 25 (`entry-witness-abi-invalid`) and exit.
    // The stub enters no user code, so its exact encoding is all the checker
    // binds. It is a terminal rejection at run time and never reports success.
    if words[0].word == 0x00000537 && words[1].word == 0x01950513 {
        return Ok(());
    }
    let contract = &record.typed_semantics.foundation.entry_contract;
    let selected = record
        .entries
        .iter()
        .find(|entry| entry.name == "_cellscript_entry")
        .or_else(|| record.entries.iter().find(|entry| entry.id == contract.exact_entry));
    if !is_auipc(words[0].word, 1) || !is_jalr_call(words[1].word) {
        return Err(invalid());
    }
    match selected {
        Some(selected) => {
            let target = entry_start(record, &selected.id)?;
            if !flow_targets(elf, elf.entry + 4, target) {
                return Err(invalid());
            }
        }
        None => {
            // Helper-only modules have no action or lock entry, so the record
            // declares exact_entry "none" and the trampoline calls the first
            // emitted global function. That call must still land on a checked
            // block boundary instead of unchecked bytes.
            if contract.exact_entry != "none" {
                return Err(invalid());
            }
            let Some(flow) = elf.control_flow.iter().find(|flow| flow.address == elf.entry + 4) else {
                return Err(invalid());
            };
            if !record.blocks.iter().any(|block| block.range.start == flow.target) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

pub(super) fn validate_block_digests(artifact: &[u8], record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    for block in &record.blocks {
        let bytes = elf.bytes_for_range(artifact, block.range).map_err(map_elf_error)?;
        let digest = domain_hash_bytes("cellscript-machine-block-v1", bytes);
        if digest != block.byte_digest {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2415BlockDigestMismatch,
                format!("machine bytes for block '{}' do not match its digest", block.id),
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_control_flow(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    let blocks = record.blocks.iter().map(|block| (block.id.as_str(), block)).collect::<BTreeMap<_, _>>();
    // Record graph validation establishes a contiguous, address-ordered text
    // partition and lexicographically ordered edges before this pass runs.
    let find_block = |address| {
        let index = record.blocks.partition_point(|block| block.range.end <= address);
        record.blocks.get(index).filter(|block| block.range.contains(address))
    };
    // Each function is entered at its first block: everything later in it
    // assumes what that block establishes.
    let entries = record.entries.iter().map(|entry| (entry.id.as_str(), entry.entry_block.as_str())).collect::<BTreeMap<_, _>>();
    for edge in record.edges.iter().filter(|edge| matches!(edge.kind, EdgeKind::Fallthrough | EdgeKind::ConditionalFallthrough)) {
        if blocks[edge.from.as_str()].range.end != blocks[edge.to.as_str()].range.start {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("declared fallthrough '{} -> {}' differs from physical instruction order", edge.from, edge.to),
            ));
        }
    }
    for flow in elf.control_flow.iter().filter(|flow| record.text_range.contains(flow.address)) {
        let Some(from) = find_block(flow.address) else {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("instruction at {:#x} is not covered by a lowering block", flow.address),
            ));
        };
        let Some(to) = find_block(flow.target) else {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("target {:#x} is outside lowering blocks", flow.target),
            ));
        };
        // A function is entered at its first block by a jump or a call alike:
        // a shared helper's zero-divisor guard and a syscall helper's argument
        // setup live in theirs, and a transfer past them is unchecked.
        if from.owner_entry != to.owner_entry && entries.get(to.owner_entry.as_str()) != Some(&to.id.as_str()) {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!(
                    "control flow at {:#x} enters entry '{}' at block '{}', past its first block",
                    flow.address, to.owner_entry, to.id
                ),
            ));
        }
        // A lowering block has one entry, its first instruction. Control that
        // enters past it skips every fact the earlier instructions establish:
        // the stack-pointer delta, the saved return address, a syscall's
        // argument setup.
        if to.range.start != flow.target {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!(
                    "control flow at {:#x} enters block '{}' at {:#x}, past its first instruction",
                    flow.address, to.id, flow.target
                ),
            ));
        }
        let allowed_kinds: &[EdgeKind] = match flow.kind {
            DecodedControlFlowKind::ConditionalBranch => {
                &[EdgeKind::ConditionalTaken, EdgeKind::ConditionalFallthrough, EdgeKind::Fallthrough]
            }
            DecodedControlFlowKind::DirectJump => &[EdgeKind::Jump, EdgeKind::Call, EdgeKind::ConditionalTaken],
        };
        // A block that transfers to itself declares that edge like any other.
        let edge_exists = allowed_kinds.iter().any(|&kind| {
            record.edges.binary_search_by(|edge| (&edge.from, edge.kind, &edge.to).cmp(&(&from.id, kind, &to.id))).is_ok()
        });
        if !edge_exists || !blocks.contains_key(to.id.as_str()) {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("decoded flow '{} -> {}' is absent from the lowering CFG", from.id, to.id),
            ));
        }
    }
    Ok(())
}

pub(super) fn validate_machine_terminators(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    let instructions = elf.instructions.iter().map(|instruction| (instruction.address, instruction.word)).collect::<BTreeMap<_, _>>();
    for block in &record.blocks {
        let address = block.range.end.checked_sub(4).ok_or_else(|| {
            CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("block '{}' is too short for a terminator", block.id),
            )
        })?;
        let word = instructions.get(&address).copied().ok_or_else(|| {
            CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("block '{}' end does not address a decoded instruction", block.id),
            )
        })?;
        let opcode = word & 0x7f;
        let rd = (word >> 7) & 0x1f;
        let valid = match block.terminator {
            MachineTerminator::Return => word == 0x0000_8067,
            MachineTerminator::Jump => opcode == 0x6f && rd == 0,
            MachineTerminator::ConditionalBranch => opcode == 0x63 || (opcode == 0x6f && rd == 0),
            MachineTerminator::Fallthrough => word != 0x0000_8067 && !matches!(opcode, 0x63 | 0x6f),
        };
        if !valid {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("decoded final instruction of block '{}' disagrees with its terminator", block.id),
            ));
        }
        // Only the terminator may leave the block. A conditional terminator is
        // the pair `branch; j`: the branch takes its target or falls into the
        // jump. A transfer anywhere earlier would re-enter the block or leave
        // it with facts the block's entry does not establish; a call links and
        // comes back.
        let pair = block.terminator == MachineTerminator::ConditionalBranch
            && opcode == 0x6f
            && instructions.get(&address.saturating_sub(4)).is_some_and(|previous| previous & 0x7f == 0x63);
        let body_end = if pair { address - 4 } else { address };
        if let Some(instruction) = elf.instructions.iter().find(|instruction| {
            block.range.start <= instruction.address && instruction.address < body_end && transfers_control(instruction.word)
        }) {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2414ControlFlowInvalid,
                format!("instruction at {:#x} transfers control before block '{}' ends", instruction.address, block.id),
            ));
        }
    }
    Ok(())
}

/// A branch, a jump or a return: control does not reach the next instruction.
/// A call stores its return address and does.
fn transfers_control(word: u32) -> bool {
    let opcode = word & 0x7f;
    matches!(opcode, 0x63) || matches!(opcode, 0x6f | 0x67) && (word >> 7) & 0x1f != 1
}

pub(super) fn validate_stack_discipline(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    terminal_sink: Option<&str>,
) -> Result<(), CheckerError> {
    let blocks = record.blocks.iter().map(|block| (block.id.as_str(), block)).collect::<BTreeMap<_, _>>();
    let mut outgoing = BTreeMap::<&str, Vec<&LoweringEdge>>::new();
    for edge in &record.edges {
        outgoing.entry(edge.from.as_str()).or_default().push(edge);
    }
    let mut entry_delta = BTreeMap::<&str, i64>::new();
    let mut pending = record.entries.iter().map(|entry| (entry.entry_block.as_str(), 0_i64)).collect::<Vec<_>>();
    while let Some((block_id, incoming_delta)) = pending.pop() {
        // This exception is granted only after decoding the complete, memory-free,
        // non-returning EXIT sink. Arbitrary named runtime helpers get no exemption.
        if terminal_sink == Some(block_id) {
            continue;
        }
        if let Some(previous) = entry_delta.insert(block_id, incoming_delta) {
            if previous != incoming_delta {
                return Err(CheckerError::new(
                    CheckerRejectionCode::V2407AbiOrStackInvalid,
                    format!("block '{block_id}' has inconsistent incoming stack-pointer deltas {previous} and {incoming_delta}"),
                ));
            }
            continue;
        }
        let block = blocks[block_id];
        let mut delta = incoming_delta;
        for adjustment in elf.stack_adjustments.iter().filter(|adjustment| block.range.contains(adjustment.address)) {
            if adjustment.delta % 16 != 0 {
                return Err(CheckerError::new(
                    CheckerRejectionCode::V2407AbiOrStackInvalid,
                    format!("stack adjustment {} at {:#x} violates 16-byte alignment", adjustment.delta, adjustment.address),
                ));
            }
            delta = delta.checked_add(adjustment.delta).ok_or_else(|| {
                CheckerError::new(
                    CheckerRejectionCode::V2407AbiOrStackInvalid,
                    format!("stack-pointer delta overflows in block '{block_id}'"),
                )
            })?;
            if delta > 0 || delta.unsigned_abs() > u64::from(block.frame_size_bytes) {
                return Err(CheckerError::new(
                    CheckerRejectionCode::V2407AbiOrStackInvalid,
                    format!("stack-pointer delta {delta} in block '{block_id}' exceeds declared frame {}", block.frame_size_bytes),
                ));
            }
        }
        if block.terminator == MachineTerminator::Return && delta != 0 {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2407AbiOrStackInvalid,
                format!("return block '{block_id}' leaves stack-pointer delta {delta}"),
            ));
        }
        for edge in outgoing.get(block_id).into_iter().flatten() {
            pending.push((edge.to.as_str(), if edge.kind == EdgeKind::Call { 0 } else { delta }));
        }
    }
    Ok(())
}

pub(super) fn validate_syscalls(record: &VerifiedLoweringRecord, elf: &ParsedElf) -> Result<(), CheckerError> {
    let actual = elf.syscall_addresses.iter().copied().filter(|address| record.text_range.contains(*address)).collect::<Vec<_>>();
    let declared = record.syscall_sites.iter().map(|site| site.address).collect::<Vec<_>>();
    if actual != declared {
        return Err(CheckerError::new(
            CheckerRejectionCode::V2417SyscallContractInvalid,
            "declared syscall sites do not exactly match decoded ecall instructions",
        ));
    }
    let blocks = record.blocks.iter().map(|block| (block.id.as_str(), block)).collect::<BTreeMap<_, _>>();
    for site in &record.syscall_sites {
        let block = blocks.get(site.block_id.as_str()).copied();
        if site.contract.is_empty()
            || site.source_domain.is_empty()
            || site.index_domain.is_empty()
            || site.buffer_limit_bytes == 0
            || !site.return_code_checked
            || block.is_none_or(|block| !block.range.contains(site.address))
        {
            return Err(CheckerError::new(
                CheckerRejectionCode::V2417SyscallContractInvalid,
                format!("syscall site at {:#x} has an invalid bounded contract", site.address),
            ));
        }
        validate_header_dep_syscall_site(record, elf, site, block.expect("validated syscall block"))?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct HeaderDepSyscallContract {
    pub(super) name: &'static str,
    pub(super) syscall_number: u64,
    pub(super) field_id: Option<i32>,
    pub(super) buffer_bytes: u32,
    pub(super) result_stack_offset: Option<i32>,
}

pub(super) fn header_dep_syscall_contract(owner_entry: &str) -> Option<HeaderDepSyscallContract> {
    match owner_entry {
        "runtime:__ckb_header_dep_epoch_number" => Some(HeaderDepSyscallContract {
            name: "ckb-header-dep-epoch-number-v1",
            syscall_number: 2082,
            field_id: Some(0),
            buffer_bytes: 8,
            result_stack_offset: None,
        }),
        "runtime:__ckb_header_dep_epoch_start_block_number" => Some(HeaderDepSyscallContract {
            name: "ckb-header-dep-epoch-start-block-number-v1",
            syscall_number: 2082,
            field_id: Some(1),
            buffer_bytes: 8,
            result_stack_offset: None,
        }),
        "runtime:__ckb_header_dep_epoch_length" => Some(HeaderDepSyscallContract {
            name: "ckb-header-dep-epoch-length-v1",
            syscall_number: 2082,
            field_id: Some(2),
            buffer_bytes: 8,
            result_stack_offset: None,
        }),
        "runtime:__ckb_header_dep_block_number" => Some(HeaderDepSyscallContract {
            name: "ckb-header-dep-block-number-v1",
            syscall_number: 2072,
            field_id: None,
            buffer_bytes: 208,
            result_stack_offset: Some(32),
        }),
        "runtime:__ckb_header_dep_hash" => Some(HeaderDepSyscallContract {
            name: "ckb-header-dep-hash-v1",
            syscall_number: 2072,
            field_id: None,
            buffer_bytes: 208,
            result_stack_offset: None,
        }),
        "runtime:__ckb_cell_creation_header_hash" => Some(HeaderDepSyscallContract {
            name: "ckb-cell-creation-header-hash-v1",
            syscall_number: 2072,
            field_id: None,
            buffer_bytes: 208,
            result_stack_offset: None,
        }),
        crate::nested_machine::INPUT_RATE_OWNER => Some(HeaderDepSyscallContract {
            name: "dao-try-input-accumulated-rate-v1",
            syscall_number: 2072,
            field_id: None,
            buffer_bytes: 8,
            result_stack_offset: None,
        }),
        crate::nested_machine::INPUT_HEADER_OWNER => Some(HeaderDepSyscallContract {
            name: "ckb-input-has-header-v1",
            syscall_number: 2072,
            field_id: None,
            buffer_bytes: 8,
            result_stack_offset: None,
        }),
        "runtime:__ckb_header_dep_timestamp_millis" => Some(HeaderDepSyscallContract {
            name: "ckb-header-dep-timestamp-millis-v1",
            syscall_number: 2072,
            field_id: None,
            buffer_bytes: 208,
            result_stack_offset: Some(24),
        }),
        _ => None,
    }
}

pub(super) fn validate_header_dep_syscall_site(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    site: &SyscallSite,
    block: &LoweringBlock,
) -> Result<(), CheckerError> {
    let Some(expected) = header_dep_syscall_contract(&block.owner_entry) else {
        if site.contract.starts_with("ckb-header-dep-")
            || matches!(
                site.contract.as_str(),
                "ckb-cell-creation-header-hash-v1" | "ckb-input-has-header-v1" | "dao-try-input-accumulated-rate-v1"
            )
        {
            return Err(header_dep_machine_error(site, "a HeaderDep syscall contract is attached to the wrong runtime helper"));
        }
        return Ok(());
    };
    let creation = block.owner_entry == crate::nested_machine::CREATION_HEADER_HASH_OWNER;
    let input_header =
        matches!(block.owner_entry.as_str(), crate::nested_machine::INPUT_HEADER_OWNER | crate::nested_machine::INPUT_RATE_OWNER);
    let source = match block.owner_entry.as_str() {
        crate::nested_machine::CREATION_HEADER_HASH_OWNER => "SourceView/source=Input|GroupInput|CellDep",
        crate::nested_machine::INPUT_HEADER_OWNER | crate::nested_machine::INPUT_RATE_OWNER => "SourceView/source=Input|GroupInput",
        _ => "HeaderDepView/source=HeaderDep",
    };
    if site.syscall_number != Some(expected.syscall_number)
        || site.contract != expected.name
        || site.source_domain != source
        || site.index_domain != "u32-source-view"
        || !site.return_code_checked
        || site.buffer_limit_bytes != expected.buffer_bytes
    {
        return Err(header_dep_machine_error(site, "the declared HeaderDep syscall contract differs from its helper"));
    }

    if input_header || creation || block.owner_entry == crate::nested_machine::HEADER_HASH_OWNER {
        return Ok(());
    }

    let word = |delta: i64| -> Result<u32, CheckerError> {
        let address =
            site.address.checked_add_signed(delta).ok_or_else(|| header_dep_machine_error(site, "instruction address overflow"))?;
        elf.instructions
            .iter()
            .find(|instruction| instruction.address == address)
            .map(|instruction| instruction.word)
            .ok_or_else(|| header_dep_machine_error(site, format!("missing instruction at {address:#x}")))
    };
    let syscall_lower = i32::try_from(expected.syscall_number).expect("CKB syscall fits i32") - 4096;
    if word(0)? != 0x0000_0073 || !is_lui(word(-8)?, 17, 0x1000) || !is_addi(word(-4)?, 17, 17, syscall_lower) {
        return Err(header_dep_machine_error(site, "the machine code does not materialize the declared HeaderDep syscall number"));
    }
    // The status check skips its handler and lands on the returned length.
    if !is_beq(word(4)?, 10, 0)
        || !flow_targets(elf, site.address + 4, site.address + 16)
        || !is_addi(word(8)?, 10, 0, 45)
        || !machine_error_jumps_to_abort(record, elf, site.address + 8, 45)
    {
        return Err(header_dep_machine_error(site, "the HeaderDep syscall status does not terminate with error 45"));
    }
    // The only way into the syscall sequence, from its buffer setup through
    // the result read, is the fallthrough of the source check. Every branch
    // inside the sequence is bound to its exact target below, so a transfer
    // into it from anywhere else skips a check. The sequence ends before the
    // epilogue and the error-44 stub, which earlier checks legitimately leave for.
    let sequence_start = if expected.field_id.is_some() { site.address - 40 } else { site.address - 36 };
    let sequence = sequence_start..site.address + 44;
    if elf.control_flow.iter().any(|flow| sequence.contains(&flow.target) && !sequence.contains(&flow.address)) {
        return Err(header_dep_machine_error(site, "control flow enters the HeaderDep syscall sequence past its source check"));
    }
    // The source check leaves for error 44 whenever the view is not HeaderDep.
    let source_check = |word: u32, at: u64| -> bool {
        is_bne(word, 7, 5)
            && elf
                .control_flow
                .iter()
                .find(|flow| flow.address == at)
                .is_some_and(|flow| machine_error_jumps_to_abort(record, elf, flow.target, 44))
    };

    if let Some(field_id) = expected.field_id {
        if !is_addi(word(-48)?, 5, 0, 4)
            || !source_check(word(-44)?, site.address - 44)
            || !is_addi(word(-40)?, 5, 0, 8)
            || !is_sd(word(-36)?, 5, 2, 8)
            // The buffer sits above the returned length, the length pointer is that slot, and the offset is zero.
            || !is_addi(word(-32)?, 10, 2, 16)
            || !is_addi(word(-28)?, 11, 2, 8)
            || !is_addi(word(-24)?, 12, 0, 0)
            || !is_addi(word(-20)?, 13, 6, 0)
            || !is_addi(word(-16)?, 14, 7, 0)
            || !is_addi(word(-12)?, 15, 0, field_id)
        {
            return Err(header_dep_machine_error(
                site,
                "the HeaderDep field selector, source, index, buffer, or 8-byte buffer contract changed",
            ));
        }
        // The exact-width check lands on the result read from the buffer.
        if !is_ld(word(16)?, 10, 2, 8)
            || !is_addi(word(20)?, 11, 0, 8)
            || !is_sub(word(24)?, 10, 10, 11)
            || !is_beq(word(28)?, 10, 0)
            || !flow_targets(elf, site.address + 28, site.address + 40)
            || !is_ld(word(40)?, 10, 2, 16)
            || !machine_error_jumps_to_abort(record, elf, site.address + 32, 4)
        {
            return Err(header_dep_machine_error(site, "the HeaderDep scalar exact-width check does not terminate with error 4"));
        }
    } else {
        if !is_addi(word(-44)?, 5, 0, 4)
            || !source_check(word(-40)?, site.address - 40)
            || !is_addi(word(-36)?, 5, 0, 208)
            || !is_sd(word(-32)?, 5, 2, 0)
            // The buffer sits above the returned length, the length pointer is that slot, and the offset is zero.
            || !is_addi(word(-28)?, 10, 2, 16)
            || !is_addi(word(-24)?, 11, 2, 0)
            || !is_addi(word(-20)?, 12, 0, 0)
            || !is_addi(word(-16)?, 13, 6, 0)
            || !is_addi(word(-12)?, 14, 7, 0)
        {
            return Err(header_dep_machine_error(
                site,
                "the full HeaderDep source, index, buffer, or 208-byte buffer contract changed",
            ));
        }
        let result_stack_offset = expected.result_stack_offset.expect("full HeaderDep field offset");
        // A length other than 208 leaves for error 4; the result is read from the buffer.
        if !is_ld(word(16)?, 5, 2, 0)
            || !is_addi(word(20)?, 6, 0, 208)
            || !is_bne(word(24)?, 5, 6)
            || !flow_targets(elf, site.address + 24, site.address + 40)
            || !is_ld(word(28)?, 10, 2, result_stack_offset)
            || !machine_error_jumps_to_abort(record, elf, site.address + 40, 4)
        {
            return Err(header_dep_machine_error(site, "the full HeaderDep exact-width or RawHeader field-offset contract changed"));
        }
    }

    if !owner_has_abort_error(record, elf, &block.owner_entry, 44) {
        return Err(header_dep_machine_error(site, "an invalid HeaderDep source does not terminate with error 44"));
    }
    Ok(())
}

pub(super) fn header_dep_machine_error(site: &SyscallSite, message: impl Into<String>) -> CheckerError {
    CheckerError::new(
        CheckerRejectionCode::V2417SyscallContractInvalid,
        format!("HeaderDep syscall site at {:#x}: {}", site.address, message.into()),
    )
}

pub(super) fn machine_error_jumps_to_abort(record: &VerifiedLoweringRecord, elf: &ParsedElf, address: u64, code: i32) -> bool {
    let Some(first) = elf.instructions.iter().find(|instruction| instruction.address == address) else {
        return false;
    };
    let Some(second) = elf.instructions.iter().find(|instruction| instruction.address == address + 4) else {
        return false;
    };
    let Some(abort_entry) = record.entries.iter().find(|entry| entry.id == "runtime:__cellscript_abort") else {
        return false;
    };
    let Some(abort_block) = record.blocks.iter().find(|block| block.id == abort_entry.entry_block) else {
        return false;
    };
    is_addi(first.word, 10, 0, code)
        && is_jal_zero(second.word)
        && elf.control_flow.iter().any(|edge| edge.address == second.address && edge.target == abort_block.range.start)
}

pub(super) fn owner_has_abort_error(record: &VerifiedLoweringRecord, elf: &ParsedElf, owner_entry: &str, code: i32) -> bool {
    record.blocks.iter().filter(|block| block.owner_entry == owner_entry).any(|block| {
        elf.instructions
            .iter()
            .filter(|instruction| block.range.contains(instruction.address))
            .any(|instruction| machine_error_jumps_to_abort(record, elf, instruction.address, code))
    })
}
