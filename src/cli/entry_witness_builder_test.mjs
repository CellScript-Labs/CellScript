test("ordinary action and Lock entry witnesses match native metadata encoding", { skip: entryCases.length === 0 }, () => {
  for (const entry of entryCases) {
    if (entry.native_hex === null) {
      assert.throws(() => builder.encodeEntryWitness(entry.kind, entry.name, entry.args));
      continue;
    }
    const encoded = builder.encodeEntryWitness(entry.kind, entry.name, entry.args);
    assert.equal(Buffer.from(encoded).toString("hex"), entry.native_hex);
    if (entry.kind === "lock") {
      assert.deepEqual(builder.encodeLockEntryWitness(entry.name, entry.args), encoded);
    }
    assert.throws(() => builder.encodeEntryWitness(entry.kind, entry.name, [...entry.args, true]), /extra|requires|missing/);
  }
  assert.throws(() => builder.encodeEntryWitness("lock", "__not_a_declared_entry__", []), /no declared entry/);
});

test("ordinary witness size includes the signature placeholder and present empty fields", () => {
  assert.equal(builder.entryWitnessContracts.max_serialized_witness_bytes, 4096);
  builder.validateEntryWitnessSize(new Uint8Array(4076));
  assert.throws(() => builder.validateEntryWitnessSize(new Uint8Array(4077)),
    /entry payload is 4077 bytes \(maximum 4076 with these fields\); serialized WitnessArgs is 4097 bytes \(maximum 4096\)/);

  const siblings = { lock: new Uint8Array(65), outputType: new Uint8Array(0) };
  builder.validateEntryWitnessSize(new Uint8Array(4003), siblings);
  assert.throws(() => builder.validateEntryWitnessSize(new Uint8Array(4004), siblings),
    /entry payload is 4004 bytes \(maximum 4003 with these fields\); serialized WitnessArgs is 4097 bytes \(maximum 4096\)/);
});
