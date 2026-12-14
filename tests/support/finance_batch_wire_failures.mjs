// A returned status alone cannot identify which of two failure sites ran.
import assert from 'node:assert/strict'
import * as sdk from './amount/src/index.ts'

const candidates = sdk.failureCandidatesForExit
const byVariant = (variant, exit) => ({ module: 'batch_amount', declaration: 'Amount', variant, exit })
assert.deepEqual(sdk.builderManifest.failure_abi, sdk.metadata.typed_semantics.failure_abi)
assert.deepEqual(sdk.protocolFailureCatalog, sdk.builderManifest.failure_abi.assignments)
assert.equal(sdk.protocolFailureCatalog.length, 3)
assert.deepEqual(candidates(1).protocol, byVariant('Zero', 1))
assert.equal(candidates(1).runtime.name, 'syscall-failed')
assert.equal(sdk.explainCellScriptRuntimeError(1), null)
assert.equal(sdk.explainCellScriptRuntimeError({ exitCode: 1, message: 'syscall-failed' }), null)
assert.equal(sdk.explainCellScriptRuntimeError({ exitCode: -128, message: 'entry witness' }), null)
assert.equal(sdk.explainCellScriptRuntimeError({ exitCode: 2 }).name, 'bounds-check-failed')
assert.equal(candidates(2).protocol, null)
assert.equal(candidates(2).runtime.name, 'bounds-check-failed')
assert.deepEqual(candidates(-128), { exit: -128, protocol: byVariant('TooSmall', -128), runtime: null })
assert.deepEqual(candidates(127), { exit: 127, protocol: byVariant('TooLarge', 127), runtime: null })
assert.deepEqual(candidates(-1), { exit: -1, protocol: null, runtime: null })
assert.equal(candidates(0), null)
for (const invalid of [-129, 128, 255, NaN, 1.5, '1', null, { code: 1 }]) assert.throws(() => candidates(invalid))
assert.throws(() => { candidates(1).protocol.exit = 2 })
assert.throws(() => { sdk.runtimeErrorCatalog[0].code = 127 })
assert.throws(() => { sdk.protocolFailureCatalog.pop() })

const field = sdk.fixedStructProjection('MultiBatchOperationWire', ['operation', 'amount'])
const tape = Buffer.alloc(43)
assert.equal(field.read(tape.subarray(0, 42), 3), null)
assert.equal(Buffer.from(field.read(tape, 3)).readBigUInt64LE(), 0n)

