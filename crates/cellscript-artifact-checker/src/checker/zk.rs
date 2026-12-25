//! Independent bounded machine checks for the exact ZK parent profile.
use super::*;
use crate::zk as wire;

fn error(message: &str) -> CheckerError {
    CheckerError::new(CheckerRejectionCode::V2420TypedMachineBindingInvalid, format!("ZK parent: {message}"))
}

fn checked(record: &VerifiedLoweringRecord, elf: &ParsedElf, address: u64, code: i32) -> Result<(), CheckerError> {
    if !is_beq(bounded_word(elf, address + 4)?, 10, 0)
        || !flow_targets(elf, address + 4, address + 12)
        || !jump_targets_runtime_error(record, elf, address + 8, code)
    {
        return Err(error("missing mandatory rejecting result branch"));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn exact_length(
    record: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    flow: &FrameFlow<'_>,
    start: u64,
    address: u64,
    size: i64,
    width: u64,
    code: i32,
) -> Result<(), CheckerError> {
    let branch = elf
        .instructions
        .iter()
        .find(|instruction| instruction.address >= address + 12 && instruction.word & 0x7f == 0x63)
        .ok_or_else(|| error("missing exact transferred length check"))?;
    let values = commitment_registers_before(elf, start, branch.address);
    if !is_beq(branch.word, 5, 6)
        || values[5] != (CommitmentMachineValue::StackLoadedAddress { stack_slot: size, displacement: 0 })
        || values[6] != CommitmentMachineValue::Constant(width)
        || !flow_targets(elf, branch.address, branch.address + 8)
        || !jump_targets_runtime_error(record, elf, branch.address + 4, code)
    {
        return Err(error("transferred length is not checked exactly"));
    }
    let mut cursor = address.saturating_sub(128).max(start);
    let mut last = None;
    while let Some(store) = has_stack_store(elf, cursor, address, 5, size as i32) {
        last = Some(store);
        cursor = store + 4;
    }
    let store = last.ok_or_else(|| error("missing bounded length initialization"))?;
    let block = block_for_address(record, store).ok_or_else(|| error("length store outside block"))?;
    if register_constant_before(flow, block, store, 5) != Some(width) {
        return Err(error("wrong bounded length initialization"));
    }
    Ok(())
}

fn validate_owner_calls(typed: &TypedSemanticRecord) -> Result<(), CheckerError> {
    // Runtime provenance identifies the owner. An ordinary callable with a
    // runtime-looking label does not acquire this profile by spelling alone.
    let owners = typed
        .entries
        .iter()
        .filter(|entry| {
            entry.blocks.iter().flat_map(|block| &block.operations).any(|operation| {
                operation
                    .call
                    .as_ref()
                    .is_some_and(|call| call.contract == "versioned-runtime-helper" && call.target == "__zk_require_transition")
            })
        })
        .map(|entry| entry.name.as_str())
        .chain(
            typed
                .trusted_external_verifiers
                .iter()
                .filter(|v| v.proof_policy.is_some())
                .filter_map(|v| v.scope.strip_prefix("action:")),
        )
        .collect::<BTreeSet<_>>();
    if typed.entries.iter().flat_map(|entry| &entry.blocks).flat_map(|block| &block.operations).any(|operation| {
        operation.call.as_ref().is_some_and(|call| call.contract == "typed-local" && owners.contains(call.target.as_str()))
    }) {
        return Err(error("exact ZK owner actions cannot be ordinary callees; nested-call profile is undefined"));
    }
    Ok(())
}

pub(super) fn validate(record: &VerifiedLoweringRecord, elf: &ParsedElf, flow: &FrameFlow<'_>) -> Result<(), CheckerError> {
    validate_owner_calls(&record.typed_semantics)?;
    for entry in &record.typed_semantics.entries {
        let calls: Vec<_> = entry
            .blocks
            .iter()
            .flat_map(|block| {
                block.operations.iter().enumerate().filter_map(move |(index, op)| {
                    op.call
                        .as_ref()
                        .filter(|call| call.contract == "versioned-runtime-helper" && call.target == "__zk_require_transition")
                        .map(|_| (block, index, op))
                })
            })
            .collect();
        if calls.is_empty() {
            continue;
        }
        let [(block, index, call)] = calls.as_slice() else {
            return Err(error("more than one verifier call"));
        };
        if !entry.id.starts_with("action:")
            || block.id != entry.blocks[0].id
            || *index == 0
            || entry.blocks.iter().any(|other| other.successors.contains(&block.id))
            || call.operands.len() != 7
            || !call.destinations.is_empty()
            || call.operands[1].ty != "ZkTransitionProof"
            || call.operands[2].ty != "CellDepView"
        {
            return Err(error("typed profile, proof, call bound or unconditional placement differs"));
        }
        let preflight = &block.operations[index - 1];
        if !entry.params.iter().any(|parameter| {
            Some(parameter.binding_id) == call.operands[1].local
                && parameter.source == "witness"
                && parameter.ty == "ZkTransitionProof"
        }) {
            return Err(error("proof is not a direct witness parameter"));
        }
        if preflight.call.as_ref().is_none_or(|call| {
            call.contract != "versioned-runtime-helper" || call.target != "__ckb_require_cell_dep_exact_verifier_handle"
        }) || preflight.operands.len() != 3
            || preflight.operands[0] != call.operands[2]
            || preflight.operands[2] != call.operands[3]
        {
            return Err(error("exact handle preflight does not bind this verifier call"));
        }
        let hash = |index: usize| -> Result<[u8; 32], CheckerError> {
            let Some(TypedSemanticConstant::Hash(hash)) = &call.operands[index].constant else {
                return Err(error("identity is not a literal hash"));
            };
            if hash.len() != 64 || !hash.is_ascii() {
                return Err(error("identity hash width"));
            }
            let mut bytes = [0; 32];
            for (index, byte) in bytes.iter_mut().enumerate() {
                *byte = u8::from_str_radix(&hash[index * 2..index * 2 + 2], 16).map_err(|_| error("invalid identity hash"))?;
            }
            Ok(bytes)
        };
        let _ = hash(3)?;
        let expected = wire::Request {
            verification_key: hash(4)?,
            proof: [0; 128],
            statement: wire::Statement {
                domain: hash(5)?,
                action: hash(6)?,
                script_hash: [0; 32],
                old_data_hash: [0; 32],
                new_data_hash: [0; 32],
                input_transaction_hash: [0; 32],
                input_output_index: 0,
                transaction_hash: [0; 32],
            },
        }
        .encode();
        let begins = generated_blocks(record, &entry.id, ".Lzk_begin_");
        let initialized = generated_blocks(record, &entry.id, ".Lzk_request_initialized_");
        let verified = generated_blocks(record, &entry.id, ".Lzk_verified_");
        let ([begin], [initialized], [verified]) = (begins.as_slice(), initialized.as_slice(), verified.as_slice()) else {
            return Err(error("missing exact request or checked-result machine boundary"));
        };
        let start = begin.range.start;
        let end = verified.range.start;
        let scratch = commitment_scratch_offset(record, &entry.id)? as i64;
        if !(start < initialized.range.start && initialized.range.start < end) {
            return Err(error("request order changed"));
        }
        // Every initial request word is independently tied to typed identities
        // and canonical offsets; dynamic fields must begin as zero.
        let mut request_stores = std::collections::BTreeSet::new();
        let (words, _) = expected.as_chunks::<8>();
        for (index, &word) in words.iter().enumerate() {
            let offset = i32::try_from(scratch + (index * 8) as i64).map_err(|_| error("scratch overflow"))?;
            let store = has_stack_store(elf, start, initialized.range.start, 5, offset)
                .ok_or_else(|| error("request word not initialized"))?;
            request_stores.insert(store);
            let mut range = (*begin).clone();
            range.range.end = initialized.range.start;
            if register_constant_before(flow, &range, store, 5) != Some(u64::from_le_bytes(word)) {
                return Err(error("profile, VK, domain, action or request bytes differ from typed semantics"));
            }
        }
        // The transmitted request bytes must remain the checked initial bytes
        // until every PIPE WRITE. No store inside the region may touch a
        // request word after the bound initialization: any later store through
        // a frame-resolved base, and any store whose base cannot be resolved,
        // fails closed. Runtime helpers are emitted outside this address range
        // and carry their own exact-call-site bindings.
        let request_start = scratch;
        let request_end = scratch + wire::REQUEST_BYTES as i64;
        for instruction in elf.instructions.iter().filter(|instruction| start <= instruction.address && instruction.address < end) {
            let word = instruction.word;
            if word & 0x7f == 0x2f {
                return Err(error("atomic operations are outside the admitted ZK region contract"));
            }
            if word & 0x7f != 0x23 || request_stores.contains(&instruction.address) {
                continue;
            }
            let base = ((word >> 15) & 0x1f) as usize;
            let width = match (word >> 12) & 0x7 {
                0 => 1i64,
                1 => 2,
                2 => 4,
                3 => 8,
                _ => return Err(error("unknown store width may modify the request buffer")),
            };
            let immediate = ((((word >> 25) & 0x7f) << 5) | ((word >> 7) & 0x1f)) as i32;
            let immediate = (immediate << 20) >> 20;
            match commitment_registers_before(elf, start, instruction.address)[base] {
                CommitmentMachineValue::StackAddress(slot) => {
                    let target = slot + immediate as i64;
                    if target < request_end && request_start < target + width {
                        return Err(error("request bytes modified after checked initialization"));
                    }
                }
                _ => return Err(error("store through an unresolved base may modify the request buffer")),
            }
        }
        let syscall_sites: Vec<_> = record.syscall_sites.iter().filter(|site| start <= site.address && site.address < end).collect();
        let constant = |site: &SyscallSite, register| {
            block_for_address(record, site.address).and_then(|block| register_constant_before(flow, block, site.address, register))
        };
        let copies = exact_runtime_calls(record, elf, "__cellscript_memcpy_fixed", start, end)?;
        let [copy] = copies.as_slice() else {
            return Err(error("missing exact proof copy"));
        };
        let registers = commitment_registers_before(elf, start, *copy);
        let proof_local = call.operands[1].local.ok_or_else(|| error("missing proof local"))?;
        let source_id =
            entry.locals.iter().find(|local| local.id == proof_local).ok_or_else(|| error("missing proof binding"))?.source_id;
        let source_slot = local_stack_offset(u32::try_from(source_id).map_err(|_| error("proof local overflow"))?)?;
        if registers[10] != (CommitmentMachineValue::StackLoadedAddress { stack_slot: i64::from(source_slot), displacement: 0 })
            || registers[11] != CommitmentMachineValue::StackAddress(scratch + 108)
            || registers[12] != CommitmentMachineValue::Constant(128)
        {
            return Err(error("proof copy source, destination or width changed"));
        }
        let clocks: Vec<_> = syscall_sites.iter().filter(|site| constant(site, 17) == Some(2042)).collect();
        let [clock_end] = clocks.as_slice() else {
            return Err(error("cycle measurement count changed"));
        };
        if !is_addi(bounded_word(elf, start - 12)?, 17, 0, 2042)
            || bounded_word(elf, start - 8)? != 0x73
            || !is_sd(bounded_word(elf, start - 4)?, 10, 2, (scratch - 104) as i32)
            || !is_ld(bounded_word(elf, clock_end.address + 4)?, 5, 2, (scratch - 104) as i32)
            || !is_sub(bounded_word(elf, clock_end.address + 8)?, 5, 10, 5)
            || !is_bgeu(bounded_word(elf, end - 8)?, 6, 5)
            || !flow_targets(elf, end - 8, end)
            || !jump_targets_runtime_error(record, elf, end - 4, 84)
            || block_for_address(record, end - 8).and_then(|block| register_constant_before(flow, block, end - 8, 6))
                != Some(250_000_000)
        {
            return Err(error("cycle accounting or budget rejection changed"));
        }
        if syscall_sites.len() != wire::REQUEST_WORDS + 10 {
            return Err(error("unexpected syscall in ZK region"));
        }
        let writes: Vec<_> = syscall_sites.iter().filter(|site| constant(site, 17) == Some(2605)).collect();
        if writes.len() != wire::REQUEST_WORDS {
            return Err(error("request write count changed"));
        }
        for (index, site) in writes.iter().enumerate() {
            let registers = commitment_registers_before(elf, start, site.address);
            if registers[11] != CommitmentMachineValue::StackAddress(scratch + (index * 8) as i64)
                || registers[10] != (CommitmentMachineValue::StackLoadedAddress { stack_slot: scratch - 128, displacement: 0 })
                || registers[12] != CommitmentMachineValue::StackAddress(scratch - 112)
            {
                return Err(error("request write points at wrong bytes"));
            }
            checked(record, elf, site.address, 77)?;
            exact_length(record, elf, flow, start, site.address, scratch - 112, 8, 77)?;
        }
        let mut transport = Vec::new();
        for (helper, code) in [("__ckb_pipe", 75), ("__ckb_spawn_with_fd1", 76), ("__ckb_close", 78), ("__ckb_wait", 79)] {
            let calls = exact_runtime_calls(record, elf, helper, start, end)?;
            let [address] = calls.as_slice() else {
                return Err(error("missing or duplicated Spawn/IPC operation"));
            };
            checked(record, elf, *address, code)?;
            transport.push(*address);
            let registers = commitment_registers_before(elf, start, *address);
            if helper == "__ckb_spawn_with_fd1" {
                let dependency = call.operands[2].local.ok_or_else(|| error("missing dependency local"))?;
                let local =
                    entry.locals.iter().find(|local| local.id == dependency).ok_or_else(|| error("missing dependency binding"))?;
                let slot = local_stack_offset(u32::try_from(local.source_id).map_err(|_| error("dependency local overflow"))?)?;
                let before_index = commitment_registers_before(elf, start, address - 16);
                if before_index[10] != (CommitmentMachineValue::StackLoadedAddress { stack_slot: i64::from(slot), displacement: 0 })
                    || !is_slli(bounded_word(elf, address - 16)?, 10, 10, 32)
                    || !is_srli(bounded_word(elf, address - 12)?, 10, 10, 32)
                    || !is_ld(bounded_word(elf, address - 8)?, 11, 2, (scratch - 136) as i32)
                {
                    return Err(error("spawn dependency differs from exact handle preflight"));
                }
            }
            let expected_slot = match helper {
                "__ckb_close" => Some((10, scratch - 128)),
                "__ckb_wait" => Some((10, scratch - 120)),
                "__ckb_spawn_with_fd1" => Some((11, scratch - 136)),
                _ => None,
            };
            if expected_slot.is_some_and(|(register, slot)| {
                registers[register] != (CommitmentMachineValue::StackLoadedAddress { stack_slot: slot, displacement: 0 })
            }) {
                return Err(error("descriptor or PID ownership changed"));
            }
        }
        let (first_write, last_write) = writes.first().zip(writes.last()).ok_or_else(|| error("missing request writes"))?;
        if !(transport[0] < transport[1]
            && transport[1] < first_write.address
            && last_write.address < transport[2]
            && transport[2] < transport[3])
        {
            return Err(error("Spawn/write/close/wait order changed"));
        }
        if !is_sd(bounded_word(elf, transport[0] + 12)?, 11, 2, (scratch - 136) as i32)
            || !is_sd(bounded_word(elf, transport[0] + 16)?, 12, 2, (scratch - 128) as i32)
            || !is_sd(bounded_word(elf, transport[1] + 12)?, 11, 2, (scratch - 120) as i32)
        {
            return Err(error("pipe descriptors or spawned PID are not preserved"));
        }
        let loads: Vec<_> =
            syscall_sites.iter().filter(|site| matches!(constant(site, 17), Some(2061 | 2062 | 2081 | 2083))).collect();
        let comparisons = exact_runtime_calls(record, elf, "__cellscript_memcmp_fixed", start, end)?;
        if comparisons.len() != 2 {
            return Err(error("missing Type-group identity comparisons"));
        }
        for address in comparisons {
            let registers = commitment_registers_before(elf, start, address);
            if registers[10] != CommitmentMachineValue::StackAddress(scratch + 300)
                || registers[11] != CommitmentMachineValue::StackAddress(scratch + 464)
                || registers[12] != CommitmentMachineValue::Constant(32)
            {
                return Err(error("wrong Type-group identity comparison"));
            }
            checked(record, elf, address, 74)?;
        }
        let expected_loads = [
            (2062, 300, 32, 0, 0, 0),
            (2081, 332, 32, 0, 0x0100000000000001, 1),
            (2081, 464, 32, 0, 0x0100000000000001, 5),
            (2081, 464, 32, 1, 0x0100000000000001, 1),
            (2081, 364, 32, 0, 0x0100000000000002, 1),
            (2081, 464, 32, 0, 0x0100000000000002, 5),
            (2081, 464, 32, 1, 0x0100000000000002, 1),
            (2083, 396, 36, 0, 0x0100000000000001, 0),
            (2061, 432, 32, 0, 0, 0),
        ];
        if loads.len() != expected_loads.len() {
            return Err(error("transaction context load count changed"));
        }
        for (site, (number, offset, width, index, source, field)) in loads.iter().zip(expected_loads) {
            let registers = commitment_registers_before(elf, start, site.address);
            if constant(site, 17) != Some(number)
                || registers[10] != CommitmentMachineValue::StackAddress(scratch + offset)
                || registers[11] != CommitmentMachineValue::StackAddress(scratch - 112)
                || constant(site, 12) != Some(0)
                || constant(site, 13) != Some(index)
                || constant(site, 14) != Some(source)
                || constant(site, 15) != Some(field)
            {
                return Err(error("transaction field, source, index or statement offset changed"));
            }
            if index == 1 {
                let store = has_stack_store(elf, site.address.saturating_sub(80), site.address, 5, (scratch - 112) as i32)
                    .ok_or_else(|| error("missing group probe bound"))?;
                let owner = block_for_address(record, store).ok_or_else(|| error("group probe store outside block"))?;
                if register_constant_before(flow, owner, store, 5) != Some(32) {
                    return Err(error("group probe bound changed"));
                }
                if !is_addi(bounded_word(elf, site.address + 4)?, 10, 10, -1) {
                    return Err(error("group bound does not require end-of-source"));
                }
                checked(record, elf, site.address + 4, 74)?;
            } else {
                checked(record, elf, site.address, 74)?;
                exact_length(record, elf, flow, start, site.address, scratch - 112, width, 74)?;
            }
        }
        // Every conditional edge is one of the mandatory checks above. Each
        // has exactly one fatal fallthrough jump, and the only other transfers
        // are the seven independently bound runtime calls. Extra jumps cannot
        // bypass the checked result or skip any request word.
        let instructions: Vec<_> =
            elf.instructions.iter().filter(|instruction| start <= instruction.address && instruction.address < end).collect();
        let branches = instructions.iter().filter(|instruction| instruction.word & 0x7f == 0x63).count();
        let transfers = instructions.iter().filter(|instruction| matches!(instruction.word & 0x7f, 0x6f | 0x67)).count();
        if branches != 139
            || transfers != 146
            || elf
                .control_flow
                .iter()
                .any(|edge| start < edge.target && edge.target < end && !(start <= edge.address && edge.address < end))
        {
            return Err(error("unaccounted control flow can bypass verifier checks"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod owner_call_tests {
    use super::*;

    fn entry(name: &str, kind: &str, target: &str, contract: &str) -> TypedSemanticEntry {
        TypedSemanticEntry {
            id: format!("{kind}:{name}"),
            kind: kind.into(),
            name: name.into(),
            blocks: vec![TypedSemanticBlock {
                operations: vec![TypedSemanticOperation {
                    call: Some(TypedSemanticCall { target: target.into(), contract: contract.into(), ..Default::default() }),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn exact_zk_owner_call_policy_rejects_action_and_helper_edges() {
        for kind in ["action", "helper"] {
            let mut typed = TypedSemanticRecord {
                entries: vec![
                    entry("update", "action", "__zk_require_transition", "versioned-runtime-helper"),
                    entry("wrapper", kind, "ordinary", "typed-local"),
                ],
                ..Default::default()
            };
            validate_owner_calls(&typed).unwrap();
            // A target mutation cannot turn an ordinary local call into a
            // second way to enter the context-bound verifier owner.
            typed.entries[1].blocks[0].operations[0].call.as_mut().unwrap().target = "update".into();
            let error = validate_owner_calls(&typed).unwrap_err();
            assert_eq!(error.code, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
            assert!(error.message.contains("ordinary callees"), "{error:?}");
        }
    }

    #[test]
    fn ordinary_runtime_looking_labels_do_not_establish_zk_ownership() {
        let typed = TypedSemanticRecord {
            entries: vec![
                entry("update", "action", "__zk_require_transition", "typed-local"),
                entry("wrapper", "action", "update", "typed-local"),
            ],
            ..Default::default()
        };
        validate_owner_calls(&typed).unwrap();
    }
}
