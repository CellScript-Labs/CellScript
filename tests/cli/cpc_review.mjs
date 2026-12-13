// SPDX-License-Identifier: MIT
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {reviewCpcTransition, reviewSigningMessage} from './src/index.ts'

const meta = JSON.parse(readFileSync('../review.elf.meta.json'))
const u32 = n => { const v = Buffer.alloc(4); v.writeUInt32LE(n); return v }
const empty = Buffer.alloc(0)
const vec = b => Buffer.concat([u32(b.length), b])
function table(...fields) {
  let size = 4 + 4 * fields.length
  const offsets = fields.map(f => { const start = size; size += f.length; return u32(start) })
  return Buffer.concat([u32(size), ...offsets, ...fields])
}
const hex = bytes => '0x' + Buffer.from(bytes).toString('hex')
const key = n => hex(Buffer.alloc(32,n))
const type = table(Buffer.from(meta.artifact_hash, 'hex'), Buffer.of(4), vec(empty))
const lock = table(Buffer.alloc(32,1), Buffer.of(0), vec(empty))
const output = table(Buffer.alloc(8,2), lock, type)
const out_point = Buffer.alloc(36,3)
const raw = table(u32(0), u32(0), u32(0), Buffer.concat([u32(1), Buffer.alloc(8), out_point]),
                  table(output), table(vec(Buffer.of(1))))
const proposal = (proof, extra=empty) =>
  table(raw, table(vec(empty), vec(table(vec(proof), extra, empty))))
const trust = {
  chainId:'chain', genesisHash:key(4), rotation:null,
  typeHash:hex(reviewSigningMessage(type, {
    mode:{kind:'blake2b256', personalization:[...Buffer.from('ckb-default-hash')]},
    parts:[{frame:'raw', span:{offset:0, length:type.length}}], prefix:[], suffix:[]
  }).message.digest)
}
const spent = {out_point, output, data:Buffer.of(0)}
const fixed = {algorithm:0, key:key(5), verifier:key(7), encoding:{kind:'fixed', bytes:2}}
const framed = {algorithm:2, key:key(6), verifier:key(8), encoding:{kind:'u32-le', minimum:1, maximum:3}}
const limit = 1n << 64n
const decode = ([n]) => ({revision:limit-2n+BigInt(n), members:n ? [fixed,framed] : [fixed]})
const proofs = Buffer.of(1,2, 1,0,0,0,3)
const assembled = {kind:'assembled'}
const review = (reader=decode, packed=proposal(proofs), layout=assembled) =>
  reviewCpcTransition(packed, spent, trust, reader, layout)
if (process.argv[2] === 'misplaced') {
  assert.throws(() => review(), /complete raw transaction/)
  process.exit(0)
}
const result = review()
assert.equal(result.mode, process.argv[2])
assert.equal(result.next.revision, limit-1n)
assert.deepEqual(result.members, [fixed,framed])
assert.deepEqual(result.ranges, [
  {writer:0, offset:0, length:2, minimum:2, maximum:2},
  {writer:1, offset:2, length:5, minimum:5, maximum:7}
])
const reserve = (widths, b=Buffer.alloc(2)) =>
  review(decode, proposal(b), {kind:'reservations', widths})
assert.deepEqual({...reserve([1,1]), ranges:result.ranges}, result)
assert.throws(() => reserve([2,0]))
assert.throws(() => reserve([1,1], Buffer.of(0,1)))
assert.throws(() => review(decode, proposal(proofs, vec(empty))))
assert.throws(() => review(decode, proposal(proofs.subarray(1))))
assert.throws(() => review(decode, proposal(Buffer.concat([proofs,Buffer.of(0)]))))
const shift = amount => bytes => ({...decode(bytes), revision:decode(bytes).revision+amount})
const lower = review(shift(-1n))
assert.equal(lower.digest, result.digest)
assert.notEqual(lower.context, result.context)
assert.throws(() => review(shift(1n)))
assert.throws(() => review(b => ({...decode(b), revision:Number(decode(b).revision)})))
assert.throws(() => review(b => ({...decode(b), revision:limit-1n-BigInt(b[0])})))
assert.throws(() => review(b => ({...decode(b), threshold:1})))
for (const members of [
  [], [framed,fixed], [fixed,fixed], [fixed,{...framed,key:fixed.key}],
  [{...fixed,verifier:key(0)},framed], [{...fixed,algorithm:-1},framed],
  [{...fixed,key:key(0)},framed], [{...fixed,encoding:{kind:'fixed',bytes:0}},framed],
  [fixed,{...framed,encoding:{kind:'u32-le',minimum:1,maximum:65533}}]
]) {
  assert.throws(() => review(b => b[0] ? {...decode(b),members} : decode(b)))
}
assert.throws(() => review(b => b[0] ? decode(b) : {...decode(b),members:[fixed,framed,{...fixed,algorithm:3,key:key(9)}]}),
              /retirement/)
