// SPDX-License-Identifier: MIT
import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { reviewResolvedLockMessage as review } from './src/index.ts'

const { cases, owner, inputs } = JSON.parse(readFileSync('vectors.json'))
const lock = Uint8Array.from(owner)
const cells = inputs.map(({ out_point, output, data }) => ({
  out_point: Uint8Array.from(out_point), output: Uint8Array.from(output), data: Uint8Array.from(data)
}))
for (const { packed, profile, expected } of cases) {
  const tx = Buffer.from(packed)
  const reversed = Object.fromEntries(Object.entries(profile).reverse())
  const result = review(tx, cells, lock, reversed)
  assert.deepEqual(result, expected)
  assert.deepEqual([...tx], packed)
}
const tx = Uint8Array.from(cases[0].packed)
const one = cases.at(-1).profile
const bad = changes => assert.throws(() => review(tx, cells, lock, {...one,...changes}))
bad({kind:'unknown'})
bad({personalization:one.personalization.slice(1)})
bad({personalization:[...one.personalization.slice(1),256]})
bad({message:{slot:3,offset:130,length:1}})
bad({message:{slot:3,offset:1.5,length:1}})
bad({message:{slot:5,offset:0,length:0}})
bad({segment:{...one.segment,outputs:{start:1,count:2}}})
bad({segment:{...one.segment,inputs:{start:0,count:2}}})
bad({segment:{...one.segment,inputs:{start:1,count:0xffffffff}}})
bad({segment:{...one.segment,header_deps:{start:0,count:-1}}})
bad({unexpected:true})
assert.throws(() => review(tx, cells, new Uint8Array(32), one))
assert.throws(() => review(tx, cells.slice(1), lock, one))
assert.throws(() => review(tx, cells.toReversed(), lock, one))
assert.throws(() => review(tx.subarray(1), cells, lock, one))
const changed = structuredClone(cells)
changed[0].data[0] ^= 1
assert.notEqual(review(tx, changed, lock, one).descriptor, cases.at(-1).expected.descriptor)
assert.notDeepEqual(review(tx, changed, lock, one).digest, cases.at(-1).expected.digest)
changed[0].output[0] ^= 1
assert.throws(() => review(tx, changed, lock, one))
