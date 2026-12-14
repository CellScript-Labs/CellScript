#![cfg(feature = "cli")]
use cellscript::fixed_cell_builder::{
    decode_fixed_struct_data, encode_fixed_cell_data, encode_fixed_struct_data, fixed_cell_contracts, fixed_struct_projection,
};
use std::{collections::BTreeMap, process::Command};

const SOURCE: &str = r#"
module fixed_builder;
pub resource Packet has store {
    flag: bool, small: u8, half: u16, word: u32, signed: i32,
    large: u64, wide: u128, asset: Hash, owner: Address, bytes: [u8; 3],
}
pub struct Plain { id: u64, }
pub struct Envelope { flag: bool, tag: u16, inner: Plain, trailer: u8, }
pub resource Aggregate has store { value: Plain, }
pub resource Dynamic has store { value: Vec<u8>, }
pub resource __proto__ has store { value: u8, }
pub action inspect() -> u64 {  return 0; }
"#;

#[test]
fn ordinary_fixed_witness_records_use_named_fields_and_their_declared_layout() {
    let source = r#"
module fixed_witness;
pub struct Terms has fixed, serializable { amount: u64, recipient: Hash, }
pub resource Packet has store { amount: u64, recipient: Hash, }
pub action inspect(witness terms: Terms) -> u64 { return terms.amount; }
"#;
    let mut metadata = cellscript::compile_metadata(source, cellscript::CellScriptEdition::Edition2027, None).unwrap();
    let amount = 17u64.to_le_bytes();
    let recipient = [0x73; 32];
    let fields = BTreeMap::from([("recipient".to_owned(), recipient.as_slice()), ("amount".to_owned(), amount.as_slice())]);
    let wire = [amount.as_slice(), &recipient].concat();
    assert_eq!(encode_fixed_struct_data(&metadata, "Terms", &fields).unwrap(), wire);
    let decoded = decode_fixed_struct_data(&metadata, "Terms", &wire).unwrap();
    assert_eq!(decoded, fields);
    assert_eq!(decoded["amount"].as_ptr(), wire.as_ptr());
    assert!(decode_fixed_struct_data(&metadata, "Packet", &wire).is_err());
    assert!(decode_fixed_struct_data(&metadata, "Terms", &wire[..39]).is_err());
    assert!(decode_fixed_struct_data(&metadata, "Terms", &[wire.as_slice(), &[0]].concat()).is_err());
    assert!(encode_fixed_cell_data(&metadata, "Terms", &fields).is_err());
    assert!(encode_fixed_struct_data(&metadata, "Packet", &fields).is_err());
    let mut short = fields.clone();
    short.insert("recipient".into(), &recipient[..31]);
    assert!(encode_fixed_struct_data(&metadata, "Terms", &short).is_err());
    short.remove("recipient");
    assert!(encode_fixed_struct_data(&metadata, "Terms", &short).is_err());
    let terms = metadata.types.iter_mut().find(|definition| definition.name == "Terms").unwrap();
    terms.fields[1].offset += 1;
    assert!(encode_fixed_struct_data(&metadata, "Terms", &fields).is_err());
    assert!(decode_fixed_struct_data(&metadata, "Terms", &wire).is_err());
    assert!(fixed_struct_projection(&metadata, "Terms", &["amount"]).is_err());
}

#[test]
fn fixed_projection_validates_the_declared_path_and_only_reads_the_selected_bytes() {
    let metadata = cellscript::compile_metadata(SOURCE, cellscript::CellScriptEdition::Edition2027, None).unwrap();
    let project = |path: &[&str]| fixed_struct_projection(&metadata, "Envelope", path);
    let id = project(&["inner", "id"]).unwrap();
    let flag = project(&["flag"]).unwrap();
    assert_eq!((id.offset(), id.width()), (3, 8));
    // The nested id is complete despite the invalid flag and missing trailer.
    let bytes = [0xaa, 2, 0, 0, 19, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(id.read(&bytes, 1).unwrap(), Some(&bytes[4..]));
    assert_eq!(id.read(&bytes[..11], 1).unwrap(), None);
    assert_eq!(id.read(&bytes, usize::MAX).unwrap(), None);
    assert!(flag.read(&bytes, 1).is_err());
    let raw = cellscript::witness_payload::WitnessBytesViewType {
        owner: cellscript::witness_payload::WitnessBytesOwner::Raw,
        maximum: bytes.len() as u64,
    };
    assert_eq!(id.read_witness(&[bytes], 0, raw, 1).unwrap().bytes, &bytes[4..]);
    assert!(matches!(flag.read_witness(&[bytes], 0, raw, 1), Err(cellscript::fixed_cell_builder::WitnessProjectionError::Codec(_))));
    assert_eq!(flag.read(&bytes[..1], 1).unwrap(), None);
    assert_eq!(flag.read(&[1], 0).unwrap(), Some([1].as_slice()));
    for path in [&[][..], &["id"], &["inner", "missing"], &["flag", "id"], &["inner", "id", "id"]] {
        assert!(project(path).is_err());
    }
    assert!(fixed_struct_projection(&metadata, "Aggregate", &["value", "id"]).is_err());
}

#[test]
fn generated_catalogs_reject_retagged_resources_before_emitting_typescript() {
    let program = cellscript::compile(SOURCE, cellscript::CompileOptions::default()).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let metadata = temp.path().join("records.json");
    for tag in ["Shared", "Receipt", "Struct"] {
        let mut changed = serde_json::to_value(&program.metadata).unwrap();
        for (path, key) in [("/types", "name"), ("/molecule_schema_manifest/entries", "type_name")] {
            let rows = changed.pointer_mut(path).unwrap().as_array_mut().unwrap();
            let packet = rows.iter_mut().find(|row| row[key] == "Packet").unwrap();
            packet["kind"] = tag.into();
        }
        std::fs::write(&metadata, serde_json::to_vec(&changed).unwrap()).unwrap();
        let sdk = temp.path().join(tag);
        let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
            .args(["gen-builder", "--target", "typescript", "--metadata"])
            .arg(&metadata)
            .arg("--output")
            .arg(&sdk)
            .output()
            .unwrap();
        assert!(!generated.status.success(), "generated SDK for {tag}");
        let message = String::from_utf8_lossy(&generated.stderr);
        let expected = if tag == "Struct" { "inconsistent with typed semantics" } else { "metadata type kind" };
        assert!(message.contains(expected), "{tag}: {message}");
        assert!(!sdk.join("src/index.ts").exists());
    }
}

#[test]
fn fixed_cell_codecs_match_source_order_and_reject_noncanonical_or_unsupported_inputs() {
    let metadata = cellscript::compile_metadata(SOURCE, cellscript::CellScriptEdition::Edition2027, None).unwrap();
    let fields = BTreeMap::from([
        ("flag".into(), vec![1]),
        ("small".into(), vec![255]),
        ("half".into(), u16::MAX.to_le_bytes().to_vec()),
        ("word".into(), u32::MAX.to_le_bytes().to_vec()),
        ("signed".into(), i32::MIN.to_le_bytes().to_vec()),
        ("large".into(), u64::MAX.to_le_bytes().to_vec()),
        ("wide".into(), u128::MAX.to_le_bytes().to_vec()),
        ("asset".into(), vec![0x5a; 32]),
        ("owner".into(), vec![0xa5; 32]),
        ("bytes".into(), vec![1, 2, 3]),
    ]);
    let encode = |fields: &BTreeMap<String, Vec<u8>>| {
        encode_fixed_cell_data(&metadata, "Packet", &fields.iter().map(|(name, bytes)| (name.clone(), bytes.as_slice())).collect())
    };
    let expected = [
        vec![1, 255],
        u16::MAX.to_le_bytes().to_vec(),
        u32::MAX.to_le_bytes().to_vec(),
        i32::MIN.to_le_bytes().to_vec(),
        u64::MAX.to_le_bytes().to_vec(),
        u128::MAX.to_le_bytes().to_vec(),
        vec![0x5a; 32],
        vec![0xa5; 32],
        vec![1, 2, 3],
    ]
    .concat();
    assert_eq!(encode(&fields).unwrap(), expected);
    let contracts = fixed_cell_contracts(&metadata).unwrap();
    assert_eq!(contracts.keys().collect::<Vec<_>>(), vec!["Aggregate", "Packet", "__proto__"]);
    let embedded = 19u64.to_le_bytes();
    assert_eq!(
        encode_fixed_cell_data(&metadata, "Aggregate", &BTreeMap::from([("value".into(), embedded.as_slice())])).unwrap(),
        embedded
    );
    let packet = &contracts["Packet"];
    let decoded = packet.decode_fields(&expected).unwrap();
    for (name, value) in &fields {
        assert_eq!(decoded[name.as_str()], value.as_slice());
    }
    assert_eq!(contracts["__proto__"].decode_fields(&[7]).unwrap()["value"], &[7]);
    assert!(packet.decode_fields(&expected[..expected.len() - 1]).is_err());
    assert!(packet.decode_fields(&[expected.as_slice(), &[0]].concat()).is_err());
    let mut invalid_wire = expected.clone();
    invalid_wire[0] = 2;
    assert!(packet.decode_fields(&invalid_wire).is_err());
    for name in fields.keys() {
        let mut short = fields.clone();
        short.get_mut(name).unwrap().pop();
        assert!(encode(&short).is_err(), "short {name}");
        short.remove(name);
        assert!(encode(&short).is_err(), "missing {name}");
    }
    let mut extra = fields.clone();
    extra.insert("unexpected".into(), vec![]);
    assert!(encode(&extra).is_err());
    let mut boolean = fields.clone();
    boolean.insert("flag".into(), vec![2]);
    assert!(encode(&boolean).is_err());
    for ty in ["Plain", "Dynamic", "toString", "Unknown"] {
        assert!(encode_fixed_cell_data(&metadata, ty, &BTreeMap::new()).is_err());
    }
    for mutation in 0..6 {
        let mut changed = metadata.clone();
        let packet = changed.types.iter_mut().find(|definition| definition.name == "Packet").unwrap();
        match mutation {
            0 => packet.fields[1].offset += 1,
            1 => packet.fields[1].name = "flag".into(),
            2 => packet.fields[1].encoded_size = Some(2),
            3 => packet.encoded_size = Some(1),
            4 => packet.molecule_schema.as_mut().unwrap().layout = "molecule-table-v1".into(),
            5 => packet.fields[1].fixed_width = false,
            _ => unreachable!(),
        }
        assert!(fixed_cell_contracts(&changed).is_err(), "metadata mutation {mutation}");
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(root.join("source.cell"), SOURCE).unwrap();
    let generated = Command::new(env!("CARGO_BIN_EXE_cellc"))
        .args(["gen-builder", "--target", "typescript", "--target-profile", "ckb"])
        .arg(root.join("source.cell"))
        .arg("--output")
        .arg(root.join("sdk"))
        .output()
        .unwrap();
    assert!(generated.status.success(), "{}", String::from_utf8_lossy(&generated.stderr));
    std::fs::write(
        root.join("vectors.json"),
        serde_json::to_vec(&serde_json::json!({
            "fields":fields,"expected":expected,"contracts":contracts,
        }))
        .unwrap(),
    )
    .unwrap();
    let script = root.join("check.mjs");
    std::fs::write(
        &script,
        r#"
import assert from 'node:assert/strict';
import fs from 'node:fs';
import * as sdk from './sdk/src/index.ts';
const v = JSON.parse(fs.readFileSync(new URL('./vectors.json', import.meta.url)));
assert.deepEqual(sdk.fixedCellContracts, v.contracts);
const id = Uint8Array.of(19,0,0,0,0,0,0,0);
assert.deepEqual(sdk.encodeFixedStructData('Plain', {id}), id);
assert.deepEqual(sdk.decodeFixedStructData('Plain', id), {id});
const project = path => sdk.fixedStructProjection('Envelope', path);
const path = ['inner', 'id'];
const nested = project(path);
path[0] = 'flag';
assert.deepEqual([nested.offset, nested.width], [3, 8]);
assert.throws(() => { nested.offset = 0; });
const envelope = Buffer.from([0xaa, 2, 0, 0, ...id]);
assert.deepEqual(nested.read(envelope, 1), id);
assert.equal(nested.read(envelope.subarray(0, 11), 1), null);
assert.equal(nested.read(envelope, Number.MAX_SAFE_INTEGER), null);
for (const offset of [-1, 0.5, NaN, Number.MAX_SAFE_INTEGER + 1]) assert.throws(() => nested.read(envelope, offset));
const flag = project(['flag']);
assert.throws(() => flag.read(envelope, 1));
const rawView = { owner: 'raw', maximum: envelope.length };
assert.deepEqual(nested.readWitness([envelope], 0, rawView, 1).bytes, id);
assert.throws(() => flag.readWitness([envelope], 0, rawView, 1), /canonical/);
assert.throws(() => flag.readWitness([envelope], 0, rawView, -1), /offset/);
assert.equal(flag.read(envelope.subarray(0, 1), 1), null);
assert.deepEqual(flag.read(Uint8Array.of(1), 0), Uint8Array.of(1));
for (const bad of [[], 'flag', ['id'], ['inner','missing'], ['flag','id'], ['inner','id','id'], ['toString']]) {
  assert.throws(() => project(bad));
}
assert.throws(() => sdk.fixedStructProjection('Aggregate', ['value','id']));
assert.throws(() => sdk.decodeFixedStructData('Aggregate', id));
assert.throws(() => sdk.encodeFixedStructData('Aggregate', {value:id}));
assert.throws(() => sdk.decodeFixedStructData('toString', id));
assert.throws(() => sdk.encodeFixedStructData('Plain', Object.create({id})));
assert.throws(() => { sdk.fixedStructContracts.Plain.fields[0].width = 9; });
assert.throws(() => { sdk.fixedStructContracts.Plain = sdk.fixedCellContracts.Packet; });
assert.deepEqual([...sdk.encodeFixedCellData('__proto__', {value:Uint8Array.of(7)})], [7]);
assert.deepEqual([...sdk.encodeFixedCellData('Aggregate', {value:Uint8Array.of(19,0,0,0,0,0,0,0)})], [19,0,0,0,0,0,0,0]);
const fields = Object.fromEntries(Object.entries(v.fields).reverse().map(([name, bytes]) => [name, Uint8Array.from(bytes)]));
const encode = input => sdk.encodeFixedCellData('Packet', input);
assert.deepEqual([...encode(fields)], v.expected);
const cell = Buffer.from(v.expected);
const decoded = sdk.decodeFixedCellData('Packet', cell);
assert.deepEqual(decoded, fields);
assert.deepEqual([...encode(decoded)], v.expected);
cell[0] = 2;
assert.equal(decoded.flag[0], 1);
assert.throws(() => sdk.decodeFixedCellData('Packet', cell));
assert.throws(() => sdk.decodeFixedCellData('Packet', cell.subarray(1)));
assert.throws(() => sdk.decodeFixedCellData('Packet', Buffer.concat([Buffer.from(v.expected), Buffer.of(0)])));
assert.throws(() => sdk.decodeFixedCellData('Packet', v.expected));
assert.deepEqual(sdk.decodeFixedCellData('__proto__', Uint8Array.of(7)), {value: Uint8Array.of(7)});
for (const name of Object.keys(fields)) {
  assert.throws(() => encode({...fields, [name]: fields[name].subarray(1)}));
  const missing = {...fields}; delete missing[name]; assert.throws(() => encode(missing));
}
assert.throws(() => encode({...fields, flag: Uint8Array.of(2)}));
assert.throws(() => encode({...fields, bytes: [1, 2, 3]}));
assert.throws(() => encode({...fields, extra: new Uint8Array()}));
assert.throws(() => encode({...fields, [Symbol('extra')]: 1}));
assert.throws(() => encode(Object.create(fields)));
for (const type of ['Plain','Dynamic','toString','Unknown']) {
  assert.throws(() => sdk.encodeFixedCellData(type, fields));
  assert.throws(() => sdk.decodeFixedCellData(type, Uint8Array.from(v.expected)));
}
// A later field getter cannot change a field already validated and copied.
for (const original of [Uint8Array.of(1), Buffer.of(1)]) {
  const snapshot = {...fields, flag: original};
  Object.defineProperty(snapshot, 'asset', {enumerable:true, get() { snapshot.flag[0] = 2; return fields.asset; }});
  assert.deepEqual([...encode(snapshot)], v.expected);
}
"#,
    )
    .unwrap();
    let result = Command::new("node").arg("--experimental-strip-types").arg(script).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}
