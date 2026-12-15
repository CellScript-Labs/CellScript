// SPDX-License-Identifier: MIT
// The native fixture has independently verified each signature with secp256k1.
// Authorize only those exact signer, digest and unframed proof triples here.
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { reviewProofSigning as replay, reviewSigningMessage } from './src/index.ts'

const fixture = JSON.parse(readFileSync(0, 'utf8'))
const { binding, routes, selected, stages } = fixture
const bytes = value => Buffer.from(value.slice(2), 'hex')
const spent = Object.fromEntries(Object.entries(fixture.cell).map(([name, raw]) => [name, bytes(raw)]))
const source = { binding, routes, packed: bytes(fixture.unsigned), spent }
const approvals = stages.map(row => ({ request: row.id, seal: Uint8Array.from(row.seal) }))
const calls = routes[selected]
const same = (a, b) => Buffer.from(a).equals(Buffer.from(b))
function select (candidate, seal) {
  const keyIndex = fixture.keys.findIndex(key => same(seal.subarray(0, 32), key))
  const route = fixture.sameKey ? (keyIndex === 0 && seal.length === 96 ? seal[32] & 1 : -1) : keyIndex
  candidate.fill(0)
  seal.fill(0)
  return route
}
const reviewProofSigning = (proposal, responses, check) => replay(proposal, responses, check, select)
const hash = bytes => '0x' + Buffer.from(reviewSigningMessage(bytes, {
  mode: { kind: 'blake2b256', personalization: [...Buffer.from('ckb-default-hash')] },
  prefix: [], suffix: [], parts: [{ frame: 'raw', span: { offset: 0, length: bytes.length } }]
}).message.digest).toString('hex')
function verify (signer, digest, proof) {
  const index = signer.kind === 'wallet' ? calls.length : calls.findIndex(row => row.member.key === signer.member.key)
  if (index < 0) return false
  if (index === calls.length) assert.deepEqual(signer, { kind: 'wallet', lockHash: binding.wallet })
  else assert.deepEqual(signer, { kind: 'policy', member: calls[index].member })
  const row = stages[index]
  const valid = same(digest, row.request.message.digest) && same(proof, row.proof)
  // The wallet must never retain any object handed to this callback.
  digest.fill(0)
  proof.fill(0)
  if (signer.member) signer.member.key = ''
  return valid
}

for (const [index, row] of stages.entries()) {
  const state = reviewProofSigning(source, approvals.slice(0, index), verify)
  assert.equal(state.candidate, row.before.candidate)
  assert.equal(state.stage, index === 0 ? 'proof' : index === calls.length ? 'wallet' : 'policy')
  assert.equal(state.route, index ? selected : null)
  assert.deepEqual(state.pending, { id: row.id, request: row.request })
  assert.equal(state.pending.request.session, row.before.session)
  assert.equal(state.packed, undefined)
  if (index === 0) assert.equal(state.member, undefined)
  else if (index < calls.length) assert.deepEqual(state.member, calls[index].member)
  else assert.equal(state.walletLockHash, binding.wallet)
}
const candidates = []
const signed = replay(source, approvals, verify, (candidate, proof) => {
  candidates.push(hash(candidate))
  return select(candidate, proof)
})
assert.deepEqual(candidates, [...stages.slice(1).map(row => row.before.candidate), fixture.final.candidate])
assert.equal(signed.stage, 'assembled')
assert.equal(signed.route, selected)
assert.equal(signed.candidate, fixture.final.candidate)
assert.equal(signed.pending, null)
assert.deepEqual(Buffer.from(signed.packed), bytes(fixture.signed))
assert.deepEqual(source.packed, bytes(fixture.unsigned))
for (const [i, row] of approvals.entries()) assert.deepEqual([...row.seal], stages[i].seal)

for (const edit of [
  s => { s.packed[s.packed.length - 1] ^= 1 },
  s => { s.spent.out_point[0] ^= 1 },
  s => { s.spent.data = Uint8Array.of(0) },
  s => { s.routes.reverse() },
  s => { s.binding.routes.reverse(); s.routes.reverse() },
  s => { s.binding.common_request = '0'.repeat(64) },
  s => { s.binding.routes[1].session = s.binding.routes[0].session },
  s => { s.routes[1][2].site = s.routes[0][0].site },
  s => { s.routes[1][2].member.key = s.routes[0][0].member.key },
  s => { s.routes[1][2].personalization[0] ^= 1 },
  s => { s.routes[1][1].placeholder-- },
  s => { s.routes[1][1].member.algorithm ^= 1 }
]) {
  const changed = structuredClone(source)
  edit(changed)
  let invoked = false
  assert.throws(() => reviewProofSigning(changed, approvals, () => { invoked = true; return true }))
  assert.equal(invoked, false)
}
const first = approvals.slice(0, 1)
const invalidChecks = [() => false, () => Promise.resolve(true)]
if (!fixture.sameKey) invalidChecks.push(() => true)
for (const invalid of invalidChecks) {
  let called = false
  assert.throws(() => replay(source, first, invalid, () => { called = true; return selected }))
  assert.equal(called, false)
}
assert.throws(() => replay(source, first, verify, () => -1), /unknown proof route/)
if (fixture.sameKey) {
  assert.deepEqual(routes[0][0], routes[1][0])
  assert.notEqual(routes[0][1].member.key, routes[1][1].member.key)
  assert.equal(routes[0][1].site, routes[1][1].site)
  // The application owns selection when both routes share a key. An
  // inconsistent selector must never replay the other route's approval.
  let verified = 0
  const check = (...args) => { verified++; return verify(...args) }
  assert.throws(() => replay(source, approvals, check, () => 1 - selected), /stale proof request at writer 1/)
  assert.equal(verified, 1)
} else {
  assert.throws(() => replay(source, first, verify, () => 1 - selected), /different proof member/)
}
for (let change = 1; change < approvals.length; change++) {
  let position = 0
  const changedRoute = change === calls.length ? /wallet changes the proof route/ : /changed proof route/
  assert.throws(() => replay(source, approvals, verify,
    () => position++ === change ? 1 - selected : selected), fixture.sameKey ? changedRoute : /different proof member/)
  assert.equal(position, change + 1)
}
for (const [index] of approvals.entries()) {
  const stale = structuredClone(approvals)
  stale[index].request = approvals[(index + 1) % approvals.length].request
  assert.throws(() => reviewProofSigning(source, stale, verify), /stale/)
  const altered = structuredClone(approvals)
  altered[index].seal[altered[index].seal.length - 1] ^= 1
  assert.throws(() => reviewProofSigning(source, altered, verify))
}
if (calls[1].member.encoding.kind === 'u32-le') {
  const broken = structuredClone(approvals)
  broken[1].seal[0] ^= 1
  assert.throws(() => reviewProofSigning(source, broken, verify), /extent/)
}
assert.throws(() => reviewProofSigning(source, [...approvals, approvals.at(-1)], verify), /outside/)
