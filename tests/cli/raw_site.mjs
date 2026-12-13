// SPDX-License-Identifier: MIT
import {strict as assert} from 'node:assert'
import {readFileSync} from 'node:fs'
import {reviewRawTransactionSite, packedTranscriptDigest, signingTranscripts} from './src/index.ts'

const {owner, inputs, packed, expected} = JSON.parse(readFileSync('raw.json'))
const lock = Uint8Array.from(owner)
const tx = Uint8Array.from(packed)
const cells = inputs.map(cell => Object.fromEntries(
  Object.entries(cell).map(([key, value]) => [key, Uint8Array.from(value)])))
assert.deepEqual(reviewRawTransactionSite(0,tx,cells,lock), expected)
assert.equal(signingTranscripts[0].kind, 'raw-without-cell-deps')
assert.throws(() => reviewRawTransactionSite(1,tx,cells,lock))
assert.throws(() => reviewRawTransactionSite(-1,tx,cells,lock))
assert.throws(() => reviewRawTransactionSite(0,tx,cells,new Uint8Array(32)))
const empty = new Uint8Array()
const call = {personalization:new TextEncoder().encode('ckb-default-hash'),
              spans:[{offset:0,length:12}],prefix:empty,suffix:empty}
assert.throws(() => packedTranscriptDigest(0,tx,call))
if (signingTranscripts.length > 1) {
  assert.equal(signingTranscripts[1].kind,'packed')
  assert.equal(packedTranscriptDigest(1,tx,call).length,32)
}
