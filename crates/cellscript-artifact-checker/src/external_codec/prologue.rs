//! Actual initial reception of every scalar source parameter.
use super::*;
use crate::checker::{entry_start, is_add, is_addi, is_sd};
use crate::machine::{constant_step, ConstantInstructions};
use crate::{ParsedElf, TypedSemanticEntry, TypedSemanticRecord, VerifiedLoweringRecord};

fn word(elf: &ParsedElf, address: u64) -> Result<u32, CheckerError> {
    elf.instructions
        .binary_search_by_key(&address, |instruction| instruction.address)
        .map(|index| elf.instructions[index].word)
        .map_err(|_| invalid("missing actual ABI reception instruction"))
}

const SP: u32 = 2;
const FP: u32 = 8;
const SCRATCH: u32 = 31;

struct Prefix<'a> {
    elf: &'a ParsedElf,
    address: u64,
}

impl Prefix<'_> {
    fn take(&mut self) -> Result<u32, CheckerError> {
        let instruction = word(self.elf, self.address)?;
        self.address += 4;
        Ok(instruction)
    }

    fn sp_address(&mut self, dest: u32, displacement: i32) -> Result<bool, CheckerError> {
        if (-2048..=2047).contains(&displacement) {
            return Ok(is_addi(self.take()?, dest, SP, displacement));
        }
        let temporary = if dest == SP { SCRATCH } else { dest };
        let mut constant = None;
        // The frame budget fits in a signed 32-bit displacement. Two words
        // suffice for its materialization and cannot read an incoming value.
        for _ in 0..2 {
            constant = constant_step(self.take()?, temporary, constant, ConstantInstructions::LeftShift);
            let Some(value) = constant else { return Ok(false) };
            if value == i64::from(displacement) as u64 {
                return Ok(is_add(self.take()?, dest, SP, temporary));
            }
        }
        Ok(false)
    }

    fn spill(&mut self, register: u32, offset: i32) -> Result<bool, CheckerError> {
        if offset <= 2047 {
            return Ok(is_sd(self.take()?, register, SP, offset));
        }
        Ok(self.sp_address(SCRATCH, offset)? && is_sd(self.take()?, register, SCRATCH, 0))
    }

    fn extra_argument_spill(&self) -> Result<bool, CheckerError> {
        let is_argument_store = |instruction: u32, base: u32| {
            instruction & 0x707f == 0x3023 && (instruction >> 15) & 31 == base && (10u32..=17).contains(&((instruction >> 20) & 31))
        };
        let following = word(self.elf, self.address)?;
        if is_argument_store(following, SP) {
            return Ok(true);
        }
        let mut constant = constant_step(following, SCRATCH, None, ConstantInstructions::LeftShift);
        for i in 1..=2 {
            let Some(offset) = constant else { break };
            let address = self.address + i * 4;
            let Ok(instruction) = word(self.elf, address) else { break };
            if is_add(instruction, SCRATCH, SP, SCRATCH) {
                return Ok(offset > 2047 && word(self.elf, address + 4).is_ok_and(|word| is_argument_store(word, SCRATCH)));
            }
            constant = constant_step(instruction, SCRATCH, constant, ConstantInstructions::LeftShift);
        }
        Ok(false)
    }
}

pub(super) fn check(
    entry: &TypedSemanticEntry,
    typed: &TypedSemanticRecord,
    lowering: &VerifiedLoweringRecord,
    elf: &ParsedElf,
    fields: Option<&CheckedFixedCellScalarFields>,
) -> Result<(), CheckerError> {
    let parameters = crate::entry_codec::parameters(entry, typed)?;
    let owner = lowering.entries.iter().find(|owner| owner.id == entry.id).ok_or_else(|| invalid("missing external machine owner"))?;
    let frame = crate::nested_machine::owned_frame(lowering, elf, owner)?;
    let start = entry_start(lowering, &entry.id)?;
    let displacement = i32::try_from(frame).map_err(|_| invalid("external frame displacement overflows"))?;
    let mut prefix = Prefix { elf, address: start };
    if frame < 16
        || !frame.is_multiple_of(16)
        || !prefix.sp_address(SP, -displacement)?
        || !prefix.spill(1, displacement - 8)?
        || !prefix.spill(FP, displacement - 16)?
        || !prefix.sp_address(FP, displacement)?
    {
        return Err(invalid("external entry lacks its actual owned frame"));
    }
    let cells = fields.map(|fields| fields.storage().cells()).unwrap_or_default();
    let scalar_end = cells.iter().filter(|cell| cell.entry == entry.id).map(|cell| cell.size_offset).min().unwrap_or(frame - 16);
    if entry.locals.len() > 256 || entry.params.len() > 8 {
        return Err(invalid("external entry exceeds the local or parameter budget"));
    }
    // Source IDs identify values. Only ABI parameters are simultaneously live
    // on entry. A compact scalar body can reuse their slots after the last use.
    // Direct Cell storage keeps its separate uncompressed layout proof.
    let compact_scalars = entry.cell_bindings.is_empty()
        && entry.locals.iter().enumerate().all(|(index, local)| {
            local.source_id == index as u64
                && u64::from(local.id) == local.source_id
                && matches!(local.ty.as_str(), "bool" | "u8" | "u16" | "u32" | "u64" | "i32")
        });
    let mut source_ids = BTreeSet::new();
    for local in &entry.locals {
        let parameter = entry.params.iter().any(|parameter| parameter.binding_id == local.id);
        let in_frame = local.source_id < u64::from(scalar_end / 8);
        if !source_ids.insert(local.source_id) || (!in_frame && (!compact_scalars || parameter)) {
            return Err(invalid("external local source IDs duplicate or escape their scalar frame"));
        }
    }
    let mut expected = Vec::new();
    let mut slots = BTreeSet::new();
    for (parameter, transport) in entry.params.iter().zip(&parameters) {
        let local = entry
            .locals
            .iter()
            .find(|local| local.id == parameter.binding_id)
            .ok_or_else(|| invalid("parameter lacks a checked source local"))?;
        let slot = local.source_id.checked_mul(8).ok_or_else(|| invalid("source slot overflow"))?;
        if !slots.insert(slot) {
            return Err(invalid("parameter source slots overlap"));
        }
        expected.push((10 + transport.abi_index, slot));
        if transport.payload_offset.is_none() {
            if transport.abi_arguments != 2 {
                return Err(invalid("additional runtime pointer ABI lacks this profile"));
            }
            let cell = cells
                .iter()
                .find(|cell| cell.entry == entry.id && cell.local_id == parameter.binding_id)
                .ok_or_else(|| invalid("runtime parameter lacks direct fixed Cell reception"))?;
            if !slots.insert(u64::from(cell.size_offset)) {
                return Err(invalid("Cell size slot overlaps another ABI parameter"));
            }
            expected.push((11 + transport.abi_index, u64::from(cell.size_offset)));
        } else if parameter.reference
            || !matches!(parameter.ty.as_str(), "u8" | "u16" | "u32" | "u64" | "i32")
            || transport.abi_arguments != 1
        {
            return Err(invalid("this initial external reception profile requires scalar witness values"));
        }
    }
    if expected.len() > 8 {
        return Err(invalid("external reception exceeds eight registers"));
    }
    for (register, slot) in expected {
        if !prefix.spill(register, slot as i32)? {
            return Err(invalid("actual ABI register spill differs from its source parameter slot"));
        }
    }
    // No hidden result or extra register spill may overlap the exact unit ABI.
    if prefix.extra_argument_spill()? {
        return Err(invalid("unexpected extra external argument spill"));
    }
    let owned = lowering.blocks.iter().filter(|block| block.owner_entry == entry.id).collect::<Vec<_>>();
    let prologue_end = prefix.address;
    if !(start..prologue_end).step_by(4).all(|address| owned.iter().any(|block| block.range.contains(address))) {
        return Err(invalid("external parameter reception leaves its owner"));
    }
    if elf.control_flow.iter().any(|flow| {
        owned.iter().any(|block| block.range.contains(flow.target))
            && ((start < flow.target && flow.target < prologue_end)
                || (flow.target == start && owned.iter().any(|block| block.range.contains(flow.address))))
    }) {
        return Err(invalid("incoming flow bypasses or repeats external parameter reception"));
    }
    Ok(())
}
