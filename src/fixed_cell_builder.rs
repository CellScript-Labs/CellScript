//! Named-field codecs for fixed-width Cell schemas and ordinary witness
//! records. Callers select the layout from the artifact's metadata.
use crate::{
    error::{CompileError, Result},
    runtime_errors::CellScriptRuntimeError,
    witness_payload::{bounded_witness, WitnessBytesViewType},
    CompileMetadata, TypeMetadata,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub struct FixedCellFieldContract {
    pub name: String,
    pub ty: String,
    pub width: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct FixedCellContract {
    pub schema_hash: String,
    pub encoded_bytes: u32,
    pub fields: Vec<FixedCellFieldContract>,
}

impl FixedCellContract {
    /// Read the exact fields of this fixed record. Use a contract obtained from
    /// the metadata for the selected artifact. Values borrow the input bytes.
    pub fn decode_fields<'schema, 'data>(&'schema self, mut data: &'data [u8]) -> Result<BTreeMap<&'schema str, &'data [u8]>> {
        if data.is_empty() || data.len() != self.encoded_bytes as usize {
            return Err(invalid("fixed record does not match the declared size"));
        }
        let mut fields = BTreeMap::new();
        for field in &self.fields {
            let (value, remaining) =
                data.split_at_checked(field.width as usize).ok_or_else(|| invalid("fixed record field exceeds the declared size"))?;
            if !is_canonical_field(field, value) || fields.insert(field.name.as_str(), value).is_some() {
                return Err(invalid("fixed record field width, name or boolean value is not canonical"));
            }
            data = remaining;
        }
        if !data.is_empty() {
            return Err(invalid("fixed record contains bytes outside the declared fields"));
        }
        Ok(fields)
    }
}

fn width(ty: &str) -> Option<u32> {
    match ty {
        "bool" | "u8" => Some(1),
        "u16" => Some(2),
        "u32" | "i32" => Some(4),
        "u64" => Some(8),
        "u128" => Some(16),
        "Hash" | "Address" => Some(32),
        _ => {
            let (item, count) = ty.strip_prefix('[')?.strip_suffix(']')?.split_once(';')?;
            let count = count.trim().parse::<u32>().ok()?;
            (item.trim() == "u8" && (1..=256).contains(&count)).then_some(count)
        }
    }
}

fn record_array_width(ty: &str, definitions: &BTreeMap<&str, &TypeMetadata>) -> Option<u32> {
    let (item, count) = ty.strip_prefix('[')?.strip_suffix(']')?.rsplit_once(';')?;
    let count = count.trim().parse::<u32>().ok()?;
    count.checked_mul(record_width(item.trim(), definitions)?).filter(|bytes| (1..=512).contains(bytes))
}

fn record_width(ty: &str, definitions: &BTreeMap<&str, &TypeMetadata>) -> Option<u32> {
    let item = definitions.get(ty)?;
    let record = item
        .molecule_schema
        .as_ref()
        .filter(|schema| schema.layout == "fixed-struct-v1" && schema.abi == "molecule" && schema.dynamic_fields.is_empty())?;
    let mut names = BTreeSet::new();
    let stride = item.fields.iter().try_fold(0u32, |offset, field| {
        let field_width = width(&field.ty).filter(|_| !matches!(field.ty.as_str(), "bool" | "i32"))?;
        if !names.insert(&field.name)
            || field.offset != offset as usize
            || !field.fixed_width
            || field.encoded_size != Some(field_width as usize)
        {
            return None;
        }
        offset.checked_add(field_width)
    })?;
    if item.encoded_size != Some(stride as usize) || record.fixed_size != stride as usize {
        return None;
    }
    (1..=512).contains(&stride).then_some(stride)
}

fn struct_definitions(metadata: &CompileMetadata) -> Result<BTreeMap<&str, &TypeMetadata>> {
    let mut records = BTreeMap::new();
    for record in metadata.types.iter().filter(|ty| ty.kind == crate::ir::IrTypeKind::Struct) {
        if records.insert(record.name.as_str(), record).is_some() {
            return Err(invalid("fixed struct definition is ambiguous"));
        }
    }
    Ok(records)
}

/// Unsupported aggregate/enum/dynamic fields have no contract. They cannot
/// silently fall back to caller-supplied offsets or an unchecked raw encoder.
pub fn fixed_cell_contracts(metadata: &CompileMetadata) -> Result<BTreeMap<String, FixedCellContract>> {
    let mut contracts = BTreeMap::new();
    let mut names = BTreeSet::new();
    let records = struct_definitions(metadata)?;
    for definition in &metadata.types {
        if definition.kind != crate::ir::IrTypeKind::Resource {
            continue;
        }
        if !names.insert(&definition.name) {
            return Err(invalid("fixed Cell definition is ambiguous"));
        }
        if let Some(contract) = fixed_contract(definition, &records)? {
            contracts.insert(definition.name.clone(), contract);
        }
    }
    Ok(contracts)
}

// Ordinary structs and Cell data use the same physical layout checks. Keep
// separate catalogs so a witness record never becomes a Cell data schema.
#[cfg(all(feature = "cli", not(feature = "wasm")))]
pub(crate) fn fixed_struct_contracts(metadata: &CompileMetadata) -> Result<BTreeMap<String, FixedCellContract>> {
    let records = struct_definitions(metadata)?;
    let mut contracts = BTreeMap::new();
    for (name, definition) in &records {
        if let Some(contract) = fixed_contract(definition, &records)? {
            contracts.insert((*name).to_owned(), contract);
        }
    }
    Ok(contracts)
}

fn fixed_struct_contract(metadata: &CompileMetadata, ty: &str) -> Result<FixedCellContract> {
    resolve_fixed_struct(&struct_definitions(metadata)?, ty)
}

fn resolve_fixed_struct(records: &BTreeMap<&str, &TypeMetadata>, ty: &str) -> Result<FixedCellContract> {
    let definition = records.get(ty).ok_or_else(|| invalid("fixed struct is not present in this artifact"))?;
    fixed_contract(definition, records)?.ok_or_else(|| invalid("fixed struct type is not supported by this artifact"))
}

fn fixed_contract(definition: &TypeMetadata, records: &BTreeMap<&str, &TypeMetadata>) -> Result<Option<FixedCellContract>> {
    let Some(widths) = definition
        .fields
        .iter()
        .map(|field| width(&field.ty).or_else(|| record_width(&field.ty, records)).or_else(|| record_array_width(&field.ty, records)))
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    if widths.is_empty() {
        return Ok(None);
    }
    let schema = definition
        .molecule_schema
        .as_ref()
        .filter(|schema| schema.layout == "fixed-struct-v1" && schema.abi == "molecule" && schema.dynamic_fields.is_empty())
        .ok_or_else(|| invalid("fixed record has no fixed Molecule struct schema"))?;
    let mut offset = 0u32;
    let mut fields = Vec::new();
    let mut field_names = BTreeSet::new();
    for (field, width) in definition.fields.iter().zip(widths) {
        if !field_names.insert(&field.name)
            || field.offset != offset as usize
            || !field.fixed_width
            || field.encoded_size != Some(width as usize)
        {
            return Err(invalid("fixed record field layout differs from its source type"));
        }
        offset = offset.checked_add(width).ok_or_else(|| invalid("fixed record size exceeds u32"))?;
        fields.push(FixedCellFieldContract { name: field.name.clone(), ty: field.ty.clone(), width });
    }
    if definition.encoded_size != Some(offset as usize) || schema.fixed_size != offset as usize {
        return Err(invalid("fixed record size differs from its declared fields"));
    }
    Ok(Some(FixedCellContract { schema_hash: schema.schema_hash.clone(), encoded_bytes: offset, fields }))
}

/// Scalars are little-endian, hashes/byte arrays are exact bytes. Field map
/// insertion order is irrelevant; the source declaration determines wire order.
pub fn encode_fixed_cell_data(metadata: &CompileMetadata, ty: &str, fields: &BTreeMap<String, &[u8]>) -> Result<Vec<u8>> {
    let contract =
        fixed_cell_contracts(metadata)?.remove(ty).ok_or_else(|| invalid("fixed Cell type is not supported by this artifact"))?;
    encode_fixed_fields(&contract, fields)
}

/// Encode an ordinary fixed struct, for example the payload of
/// `EntryWitnessArg::Bytes` for a schema-backed witness parameter.
pub fn encode_fixed_struct_data(metadata: &CompileMetadata, ty: &str, fields: &BTreeMap<String, &[u8]>) -> Result<Vec<u8>> {
    encode_fixed_fields(&fixed_struct_contract(metadata, ty)?, fields)
}

/// Decode exactly one ordinary struct. Nested records borrow their full
/// field bytes and can be decoded separately with their own type name.
pub fn decode_fixed_struct_data<'data>(
    metadata: &CompileMetadata,
    ty: &str,
    data: &'data [u8],
) -> Result<BTreeMap<String, &'data [u8]>> {
    let contract = fixed_struct_contract(metadata, ty)?;
    let fields = contract.decode_fields(data)?;
    Ok(fields.into_iter().map(|(name, value)| (name.to_owned(), value)).collect())
}

/// A validated field path relative to the start of an ordinary fixed struct.
/// Resolve once per artifact and reuse across records in the same encoding.
#[derive(Debug, Clone)]
pub struct FixedStructProjection {
    offset: usize,
    field: FixedCellFieldContract,
}

/// A field inside one bounded payload. Both offsets are relative to the
/// physical serialized witness, before any enclosing transaction framing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WitnessProjection<'a> {
    pub slot: usize,
    pub view: WitnessBytesViewType,
    pub payload_offset: usize,
    pub payload_length: usize,
    pub offset: usize,
    pub bytes: &'a [u8],
}

/// Preserve the reader identity separately from SDK field validation.
#[derive(Debug, thiserror::Error)]
pub enum WitnessProjectionError {
    #[error("bounded witness read failed: {0:?}")]
    Reader(CellScriptRuntimeError),
    #[error(transparent)]
    Codec(#[from] CompileError),
}

impl FixedStructProjection {
    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn width(&self) -> usize {
        self.field.width as usize
    }

    /// Borrow only the selected field. A short prefix returns `None`, while
    /// an invalid selected boolean is a decoding error. Supply the bounded
    /// payload so an adjacent witness field cannot satisfy a short read.
    pub fn read<'data>(&self, data: &'data [u8], base: usize) -> Result<Option<&'data [u8]>> {
        let Some(value) = data.get(base..).and_then(|row| row.get(self.offset..)).and_then(|rest| rest.get(..self.width())) else {
            return Ok(None);
        };
        if !is_canonical_field(&self.field, value) {
            return Err(invalid("fixed record field width or boolean value is not canonical"));
        }
        Ok(Some(value))
    }

    /// Resolve the physical owner first and borrow only this field from
    /// the record at `base`. Neither a complete record nor a copy is needed.
    pub fn read_witness<'a, B: AsRef<[u8]>>(
        &self,
        witnesses: &'a [B],
        slot: usize,
        view: WitnessBytesViewType,
        base: usize,
    ) -> std::result::Result<WitnessProjection<'a>, WitnessProjectionError> {
        use WitnessProjectionError::Reader;
        let payload = bounded_witness(witnesses, slot, view).map_err(Reader)?;
        let bytes = self.read(payload.bytes, base)?.ok_or(Reader(CellScriptRuntimeError::BoundsCheckFailed))?;
        // Successful slicing proves the sum fits in the original witness.
        Ok(WitnessProjection {
            slot,
            view,
            payload_offset: payload.offset,
            payload_length: payload.bytes.len(),
            offset: payload.offset + base + self.offset,
            bytes,
        })
    }
}

/// Resolve a nonempty path through the artifact's fixed struct catalog.
/// Sibling fields contribute their encoded widths but are never read.
pub fn fixed_struct_projection(metadata: &CompileMetadata, ty: &str, path: &[&str]) -> Result<FixedStructProjection> {
    let records = struct_definitions(metadata)?;
    let mut record = resolve_fixed_struct(&records, ty)?;
    let mut offset = 0usize;
    for (index, &name) in path.iter().enumerate() {
        let position =
            record.fields.iter().position(|field| field.name == name).ok_or_else(|| invalid("unknown fixed struct field"))?;
        // The declaring contract checked the entire encoded sum as u32.
        let relative = record.fields[..position].iter().map(|field| field.width as usize).sum::<usize>();
        offset = offset.checked_add(relative).ok_or_else(|| invalid("fixed struct field offset overflow"))?;
        let selected = &record.fields[position];
        if index + 1 == path.len() {
            return Ok(FixedStructProjection { offset, field: selected.clone() });
        }
        let nested = resolve_fixed_struct(&records, &selected.ty)?;
        if nested.encoded_bytes != selected.width {
            return Err(invalid("nested struct size differs from its field width"));
        }
        record = nested;
    }
    Err(invalid("fixed struct projection requires a field path"))
}

fn encode_fixed_fields(contract: &FixedCellContract, fields: &BTreeMap<String, &[u8]>) -> Result<Vec<u8>> {
    if fields.len() != contract.fields.len() {
        return Err(invalid("fixed fields must exactly match the source declaration"));
    }
    let mut bytes = Vec::with_capacity(contract.encoded_bytes as usize);
    for field in &contract.fields {
        let value = fields.get(&field.name).ok_or_else(|| invalid("fixed record is missing a declared field"))?;
        if !is_canonical_field(field, value) {
            return Err(invalid("fixed field width or boolean value is not canonical"));
        }
        bytes.extend_from_slice(value);
    }
    Ok(bytes)
}

fn is_canonical_field(field: &FixedCellFieldContract, value: &[u8]) -> bool {
    !value.is_empty() && value.len() == field.width as usize && (field.ty != "bool" || matches!(value, [0] | [1]))
}

fn invalid(message: &str) -> CompileError {
    CompileError::without_span(message)
}
