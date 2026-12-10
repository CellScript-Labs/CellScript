//! Independent nominal schema and escape rules for bounded data views.
use crate::TypedSemanticType;
use std::collections::BTreeMap;

const TRANSACTION_PREFIX: &str = "CellDataView<";
const DEPENDENCY_PREFIX: &str = "CellDepDataView<";

pub(crate) fn schema(ty: &str) -> Option<&str> {
    ty.strip_prefix(TRANSACTION_PREFIX).or_else(|| ty.strip_prefix(DEPENDENCY_PREFIX))?.strip_suffix('>')
}

pub(crate) fn dependency_schema(ty: &str) -> Option<&str> {
    ty.strip_prefix(DEPENDENCY_PREFIX)?.strip_suffix('>')
}

pub(crate) fn validate_types(typed: &crate::TypedSemanticRecord) -> Result<(), crate::CheckerError> {
    let contains = |ty: &str| ty.contains(TRANSACTION_PREFIX) || ty.contains(DEPENDENCY_PREFIX);
    let invalid = |message: &str| crate::CheckerError::new(crate::CheckerRejectionCode::V2419TypedSemanticsInvalid, message);
    let types = typed.types.iter().map(|ty| (ty.name.as_str(), ty)).collect();
    if typed.types.iter().flat_map(|ty| &ty.fields).any(|field| contains(&field.ty)) {
        return Err(invalid("CellDataView cannot be stored or serialized"));
    }
    for entry in &typed.entries {
        if contains(&entry.return_type) || entry.params.iter().any(|param| contains(&param.ty)) {
            return Err(invalid("CellDataView cannot cross a callable boundary"));
        }
        for local in &entry.locals {
            if contains(&local.ty) && schema(&local.ty).is_none() {
                return Err(invalid("CellDataView cannot be wrapped in a reference or container"));
            }
            if local.ty.starts_with(DEPENDENCY_PREFIX)
                && dependency_schema(&local.ty).and_then(|schema| fixed_cell_width(schema, &types)).is_none()
            {
                return Err(invalid("CellDep data view requires a fixed 1–512 byte Cell schema"));
            }
        }
        for operation in entry.blocks.iter().flat_map(|block| &block.operations) {
            if operation.operands.iter().any(|operand| contains(&operand.ty))
                && !matches!(operation.opcode.as_str(), "field-access" | "move" | "load-var" | "store-var")
            {
                return Err(invalid("CellDataView supports only immutable aliases and schema-field reads"));
            }
        }
    }
    Ok(())
}

pub(crate) fn fixed_cell_width(schema: &str, types: &BTreeMap<&str, &TypedSemanticType>) -> Option<u32> {
    let ty = types.get(schema).filter(|ty| matches!(ty.kind.as_str(), "resource" | "shared" | "receipt"))?;
    let width = packed_width(ty, |ty| {
        primitive_width(ty).or_else(|| record_width(ty, types)).or_else(|| record_array_layout(ty, types).map(|(_, _, bytes)| bytes))
    })?;
    (1..=512).contains(&width).then_some(width)
}

pub(crate) fn field_type(owner: &str, field: &str, types: &BTreeMap<&str, &TypedSemanticType>) -> Option<String> {
    let projection = field == "data" && (owner.starts_with("InputView<") || owner.starts_with("OutputView<"));
    let schema = if projection {
        owner.strip_prefix("InputView<").or_else(|| owner.strip_prefix("OutputView<"))?.strip_suffix('>')?
    } else {
        schema(owner)?
    };
    let ty = types.get(schema)?;
    if !matches!(ty.kind.as_str(), "resource" | "shared" | "receipt") {
        return None;
    }
    if ty.fields.iter().any(|field| crate::checker::is_nested_source_type(&field.ty)) {
        if dependency_schema(owner).is_some() {
            return None;
        }
        let (_, capacity) = crate::nested_machine::cells::layout(ty, types).ok()?;
        if capacity > 32768 || ty.encoded_size.is_some() {
            return None;
        }
        return if projection {
            Some(format!("CellDataView<{schema}>"))
        } else {
            ty.fields.iter().find(|candidate| candidate.name == field).map(|field| field.ty.clone())
        };
    }
    fixed_cell_width(schema, types)?;
    if projection {
        Some(format!("CellDataView<{schema}>"))
    } else {
        ty.fields.iter().find(|candidate| candidate.name == field).map(|field| field.ty.clone())
    }
}

fn primitive_width(ty: &str) -> Option<u32> {
    match crate::checker::canonical_abi_type(ty).as_str() {
        "u8" => Some(1),
        "u16" => Some(2),
        "u32" => Some(4),
        "u64" => Some(8),
        "u128" => Some(16),
        "hash" | "address" => Some(32),
        ty => ty.strip_prefix("[u8;")?.strip_suffix(']')?.parse::<u32>().ok().filter(|width| (1..=256).contains(width)),
    }
}

pub(crate) fn record_array_layout(ty: &str, types: &BTreeMap<&str, &TypedSemanticType>) -> Option<(u32, u32, u32)> {
    let (name, count) = ty.trim().strip_prefix('[')?.strip_suffix(']')?.rsplit_once(';')?;
    let count = count.trim().parse::<u32>().ok()?;
    let width = record_width(name.trim(), types)?;
    let bytes = count.checked_mul(width)?;
    (1..=512).contains(&bytes).then_some((count, width, bytes))
}

pub(crate) fn record_width(ty: &str, types: &BTreeMap<&str, &TypedSemanticType>) -> Option<u32> {
    let record = types.get(ty).filter(|record| record.kind == "struct")?;
    packed_width(record, primitive_width).filter(|width| (1..=512).contains(width))
}

fn packed_width(ty: &TypedSemanticType, field_width: impl Fn(&str) -> Option<u32>) -> Option<u32> {
    let total = ty.fields.iter().try_fold(0u32, |offset, field| {
        let width = field_width(&field.ty)?;
        if field.offset != offset || field.width_bytes != Some(width) {
            return None;
        }
        offset.checked_add(width)
    })?;
    (ty.encoded_size == Some(total)).then_some(total)
}
