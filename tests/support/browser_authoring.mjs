// Exercise the published bytes with the same inputs as the native VM and syntax suites.
// An unchanged source edition alone cannot detect an older v17 compiler.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import {
  compile_metadata_json,
  compile_metadata_json_diagnostics,
  compile_metadata_json_sources,
  initSync,
} from "../../website/public/wasm/cellscript_wasm.js";

const read = path => readFileSync(new URL(path, import.meta.url), "utf8");
initSync({ module: readFileSync(new URL("../../website/public/wasm/cellscript_wasm_bg.wasm", import.meta.url)) });

function check(source, { error, records = {} } = {}) {
  const files = JSON.stringify([{ path: "main.cell", source }]);
  const single = JSON.parse(compile_metadata_json(source, "2027", undefined));
  const reports = [
    JSON.parse(compile_metadata_json_diagnostics(source, "2027", undefined)),
    JSON.parse(compile_metadata_json_sources(files, "main.cell", "2027", undefined)),
  ];
  if (error) {
    assert.match(single.error, error);
    for (const report of reports) {
      assert.equal(report.metadata, null);
      assert.ok(report.error_count > 0);
      assert.match(report.diagnostics.find(d => d.severity === "error").message, error);
    }
    return;
  }
  assert.equal(single.error, undefined);
  for (const report of reports) assert.equal(report.error_count, 0, JSON.stringify(report.diagnostics));
  for (const summary of [single, ...reports.map(report => report.metadata)]) {
    assert.equal(summary.metadata_scope, "cellscript-browser-summary-v1");
    assert.equal(summary.typed_semantics, undefined);
    assert.equal(summary.actions.length, 1);
    for (const [name, [kind, width]] of Object.entries(records)) {
      const record = summary.types.find(type => type.name === name);
      assert.equal(record?.kind, kind, name);
      assert.equal(record.encoded_size, width, name);
      assert.equal(record.shared_contention, undefined);
    }
  }
}

test("wide quote result and mapped require let", () => check(read("quantity_quote.cell")));

test("the distributed compiler rejects isize and excessive record nesting", () => {
  const parameter = type => `module reserved;
    pub fn negative(value: ${type}) -> bool { return value < 0; }
    pub action main() { require true; }`;
  check(parameter("i32"));
  check(parameter("isize"), { error: /type 'isize' is reserved/ });

  const records = Array.from({ length: 65 }, (_, i) =>
    `pub struct R${i} { value: ${i === 0 ? "u64" : `R${i - 1}`}, }`
  ).join("\n");
  check(`module nested;\n${records}\npub action main() { require true; }`, {
    error: /type nesting exceeds the compiler limit of 64/,
  });
});

test("ordered and multi-batch field projections retain their encoded widths", () => {
  check(`module browser_batch;
    ${read("finance_batch_wire_schema.inc")}
    pub action verify() {
        let tape = source::input(0);
        require BASE == 96 && EXTENDED == 104;
        require wire::fits_at::<MultiBatchOperationWire>(witness::size(tape), 3).operation.amount;
        require witness::view_at::<MultiBatchOperationWire>(tape, 3).operation.amount == 17;
        require witness::decode_at::<MultiBatchOperationWire>(tape, 3).pool == 1;
    }`, { records: { BatchOperationWire: ["Struct", 96], MultiBatchOperationWire: ["Struct", 104] } });
});

const seed = name => read(`../syntax_combo/seeds/${name}.cell`);
test("checked witness fields and derived bounds", () => {
  check(seed("wire-witness"), { records: { Framed: ["Struct", 18], Extended: ["Struct", 24] } });
});
test("role selection retains the resource kind", () => {
  check(seed("named-role-selection"), { records: { Order: ["Resource", 16] } });
});
for (const [name, error] of [
  ["wire-dynamic-reject", /wire access requires a fixed encoding/],
  ["payload-enum-dynamic-reject", /variable-width or recursive/],
  ["payload-enum-nonexhaustive-reject", /non-exhaustive match/],
]) {
  test(name, () => check(seed(name), { error }));
}
