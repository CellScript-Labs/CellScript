// SPDX-License-Identifier: MIT
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {prepareCpcSigning, previewCpcApproval, previewCpcResize, resizeCpcSigning, reviewCpcTransition, reviewSigningMessage} from './src/index.ts'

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

// The verifier below is a deterministic test double. Signed node trials
// separately verify the DER, Schnorr and recoverable wallet signatures.
const walletLockHash = hex(reviewSigningMessage(lock, {
  mode:{kind:'blake2b256', personalization:[...Buffer.from('ckb-default-hash')]},
  parts:[{frame:'raw', span:{offset:0,length:lock.length}}], prefix:[], suffix:[]
}).message.digest)
const walletSeal = Buffer.alloc(65, 7)
const walletHead = seal => table(vec(seal), vec(Buffer.of(4,5)), empty)
const candidate = (b, seal = Buffer.alloc(65)) =>
  table(raw, table(vec(walletHead(seal)), vec(table(vec(b), empty, empty))))
const proposalTx = candidate(Buffer.alloc(2))
const original = Buffer.from(proposalTx)
const layout = {walletLockHash, widths:[1,1]}
const rawProofs = [Buffer.of(1,2), Buffer.of(3), walletSeal]
const verify = (req, bytes) => {
  if (req.stage === 'policy') {
    assert.deepEqual(req.member, result.members[req.writer])
    assert.equal(req.digest, result.digest)
  } else {
    assert.equal(req.walletLockHash, walletLockHash)
    assert.equal(req.writer, 2)
  }
  const ok = hex(bytes) === hex(rawProofs[req.writer])
  bytes.fill(0)
  if (req.member) req.member.encoding.kind = 'invalid'
  return ok
}
const stage = (responses=[], check=verify, tx=proposalTx, settings=layout, deployment=trust) =>
  prepareCpcSigning(tx, spent, deployment, decode, settings, responses, check)
const response = ({writer, id}) => ({writer, request:id, proof:hex(rawProofs[writer])})
const packedHash = bytes => hex(reviewSigningMessage(bytes, {
  mode:{kind:'blake2b256',personalization:[...Buffer.from('ckb-default-hash')]},
  parts:[{frame:'raw',span:{offset:0,length:bytes.length}}],prefix:[],suffix:[]
}).message.digest)
const policyLength = 32 + raw.length
const walletBase = 32 + 8 + walletHead(walletSeal).length + 8 + table(vec(empty),empty,empty).length
const expectedSteps = [
  ...[0,1].map(() => ({predecessors:[], wave:0, input_bytes:{minimum:policyLength, maximum:policyLength}})),
  {predecessors:[0,1], wave:1, input_bytes:{minimum:walletBase+7, maximum:walletBase+9}}
]
function progress(state, bytes, stage, writers, [firstWidth, secondWidth] = [1,1]) {
  assert.deepEqual(state.steps, expectedSteps)
  assert.deepEqual(state.progress, {candidate:packedHash(bytes), stage, writers})
  const head = 12 + raw.length + 12 + 4 + 20
  const extra = head + walletHead(walletSeal).length + 4
  const expected = [[1,0,firstWidth,2,2],[1,firstWidth,secondWidth,5,7],[0,0,65,65,65]]
  assert.equal(state.placements.length, 3)
  for (const [writer, [slot, offset, placeholder, minimum, maximum]] of expected.entries()) {
    const origin = slot ? extra : head
    const start = writer === 1 && writers[0] === 'accepted' ? 2 : offset
    const sealed = writer === 1 ? vec(rawProofs[1]) : rawProofs[writer]
    const accepted = writers[writer] === 'accepted'
    const value = accepted ? sealed : Buffer.alloc(placeholder)
    assert.deepEqual(bytes.subarray(origin + start, origin + start + value.length), value)
    assert.deepEqual(state.placements[writer], {
      writer, reservation:{field:{kind:'lock'},slot,offset,placeholder,minimum,maximum},
      unsigned_packed_offset:origin + offset, payload_offset:start, packed_offset:origin + start,
      length:value.length, seal_hash:accepted ? packedHash(value) : null
    })
  }
}
const initial = stage()
progress(initial,proposalTx,'unsigned',['ready','ready','waiting'])
assert.equal(initial.stage, 'policy')
assert.deepEqual(initial.pending.map(p => p.writer), [0,1])
const [first, second] = initial.pending.map(response)
assert.notEqual(first.request, second.request)
assert.equal(initial.packed, undefined)
const partial = stage([second])
progress(partial,candidate(Buffer.of(0,1,0,0,0,3)),'partially-authorized',['ready','accepted','waiting'])
progress(stage([first]),candidate(Buffer.of(1,2,0)),'partially-authorized',['accepted','ready','waiting'])
assert.deepEqual(partial.pending, [initial.pending[0]])
assert.equal(partial.packed, undefined)
const saved = JSON.stringify([second, first])
const wallet = stage(JSON.parse(saved))
progress(wallet,candidate(proofs),'partially-authorized',['accepted','accepted','ready'])
assert.equal(wallet.stage, 'wallet')
assert.deepEqual(wallet.review, result)
assert.equal(wallet.packed, undefined)
assert.deepEqual(wallet, stage([first, second]))
const [last] = wallet.pending.map(response)
const complete = stage([second, first, last])
progress(complete,candidate(proofs,walletSeal),'awaiting-final-verification',['accepted','accepted','accepted'])
assert.equal(complete.stage, 'assembled')
assert.deepEqual(complete.pending, [])
assert.deepEqual(Buffer.from(complete.packed), candidate(proofs, walletSeal))
assert.deepEqual(proposalTx, original)
assert.deepEqual(complete, stage(JSON.parse(JSON.stringify([first, second, last]))))
// An accepted all-zero value still occupies its own range. Only the
// supplied test verifier accepts this synthetic fixed-width response.
{
  const proposal = candidate(Buffer.alloc(3))
  const settings = {walletLockHash, widths:[2,1]}
  const start = stage([],verify,proposal,settings)
  const zero = stage([{writer:0,request:start.pending[0].id,proof:'0x0000'}],()=>true,proposal,settings)
  assert.equal(start.progress.candidate, zero.progress.candidate)
  assert.equal(start.placements[0].seal_hash, null)
  assert.equal(zero.placements[0].seal_hash, packedHash(Buffer.alloc(2)))
}
assert.throws(() => stage([last]), /before all/)
assert.throws(() => stage([first, last, second]), /before all/)
assert.throws(() => stage([first, first]), /repeated/)
assert.throws(() => stage([{...second,writer:0}]), /stale/)
assert.throws(() => stage([{...second,writer:3}]), /unknown/)
assert.throws(() => stage([{...first,extra:0}]), /unexpected fields/)
for (const proof of ['0x01', '0x010203', '0x01FF', '0x010g', '0102', '0x01ff\n']) {
  assert.throws(() => stage([{...first,proof}], () => true), /invalid raw proof/)
}
assert.throws(() => stage([{...second,proof:'0x0100000003'}], () => true), /invalid raw proof/)
assert.throws(() => stage([first, second, {...last,proof:hex(Buffer.alloc(64))}]), /invalid raw proof/)
assert.throws(() => stage([first], () => Promise.resolve(true)), /proof rejected/)
assert.throws(() => stage([first], () => {throw Error('cancelled')}), /cancelled/)
assert.throws(() => stage([first,second,last], () => false), /proof rejected for writer 0/)
assert.throws(() => stage([first,second,last], ({writer}) => writer !== 2), /proof rejected for writer 2/)
assert.throws(() => stage([first], verify, proposalTx, layout, {...trust,chainId:'x'}), /stale/)
assert.throws(() => stage([], verify, proposalTx, {...layout,walletLockHash:key(1)}), /wrong wallet Lock/)
assert.throws(() => stage([], verify, candidate(Buffer.alloc(2), walletSeal)), /empty 65-byte/)
assert.throws(() => stage([], verify, proposalTx, {...layout,widths:Array(32).fill(1)}), /reserve one writer/)
assert.throws(() => stage([first], verify, candidate(Buffer.alloc(3)), {...layout,widths:[1,2]}), /stale/)
const alternate = {...second,proof:'0x030405'}
const shifted = stage([first,alternate], () => true)
assert.equal(shifted.review.digest, result.digest)
assert.notEqual(shifted.pending[0].digest, wallet.pending[0].digest)
assert.throws(() => stage([first,alternate,last], () => true), /stale/)
const changed = stage([first,alternate,response(shifted.pending[0])], () => true)
assert.deepEqual(Buffer.from(changed.packed), candidate(Buffer.of(1,2,3,0,0,0,3,4,5), walletSeal))
assert.deepEqual(proposalTx, original)
assert.deepEqual(wallet, stage(JSON.parse(saved)))
// Writer zero must shrink by six bytes. Writer one can grow by six.
// Final size fits, but accepting writer one first would exceed the budget
// by a single byte. The initial review must reject before any signer runs.
{
  const head = length => table(vec(Buffer.alloc(65)),vec(Buffer.alloc(length)),empty)
  const large = length => table(raw,table(vec(head(length)),vec(table(vec(Buffer.alloc(9)),empty,empty))))
  const budget = 16 * 1024 * 1024 - spent.output.length - spent.data.length
  const packed = large(budget - large(0).length - 5)
  assert.equal(packed.length + 5,budget)
  assert.throws(() => stage([],verify,packed,{walletLockHash,widths:[8,1]}),/oversized partial proof layout/)
}
const badHead = table(vec(Buffer.alloc(65)), Buffer.of(1), empty)
assert.throws(() => stage([], verify, table(raw,table(vec(badHead),vec(table(vec(Buffer.alloc(2)),empty,empty))))), /vector|truncated/)
const alteredHead = table(vec(Buffer.alloc(65)), vec(empty), empty)
const alteredTx = table(raw,table(vec(alteredHead),vec(table(vec(Buffer.alloc(2)),empty,empty))))
assert.equal(stage([],verify,alteredTx).review.digest, result.digest)
assert.throws(() => stage([first], verify, alteredTx), /stale/)

// Only the unmodified coordinates can retain a proof. Verify all old
// signatures before preview, including the one that will be replaced.
const source = {packed:proposalTx, spent, deployment:trust, decode, layout, responses:[second,first], verify}
{
  const emptyFixed = Buffer.alloc(2)
  const emptyFramed = vec(Buffer.alloc(3))
  for (const [responses, prefix, suffix, missing] of [
    [[], emptyFixed, emptyFramed, 0],
    [[second], emptyFixed, vec(rawProofs[1]), 0],
    [[first], rawProofs[0], emptyFramed, 1]
  ]) {
    const approval = previewCpcApproval({...source, responses})
    const probe = candidate(Buffer.concat([prefix, suffix]))
    assert.deepEqual(approval, {
      request:initial.pending[missing], candidate:stage(responses).progress.candidate,
      probe:packedHash(probe), ranges:review(decode, probe).ranges
    })
    assert.equal(approval.packed, undefined)
    assert.deepEqual(proposalTx, original)
  }
  assert.throws(() => previewCpcApproval(source), /no pending policy approval/)
  assert.throws(() => previewCpcApproval({...source, responses:[second], verify:()=>false}), /proof rejected for writer 1/)
  assert.throws(() => previewCpcApproval({...source, responses:[{...second,request:first.request}]}), /stale request/)
  assert.throws(() => previewCpcApproval({...source, responses:[last]}), /before all/)
  const stateful = (() => {
    let calls = 0
    return data => {
      const value = structuredClone(decode(data))
      if (++calls > 2) value.members[0].key = key(12)
      return value
    }
  })()
  assert.throws(() => previewCpcApproval({...source, responses:[], decode:stateful}), /policy changed/)
}
const wider = [1,7]
const preview = previewCpcResize(source,wider)
const savedPlan = JSON.stringify(preview)
assert.equal(preview.priorStage,'wallet')
assert.equal(preview.wallet.status,'waiting-for-predecessors')
assert.deepEqual(preview.writers.map(w => w.status), ['eligible','seal-changed'])
assert.deepEqual(preview.writers.map(w => w.before), [{offset:0,length:1},{offset:1,length:1}])
assert.deepEqual(preview.writers.map(w => w.after), [{offset:0,length:1},{offset:1,length:7}])
assert.notEqual(preview.original,preview.proposed)
assert.equal(preview.digest,initial.review.digest)
assert.equal(preview.priorCandidate,wallet.progress.candidate)
assert.deepEqual(preview.writers.map(w => w.proof), wallet.placements.slice(0,2).map(p => p.seal_hash))
assert.throws(() => previewCpcResize({...source,verify:req=>req.writer!==1},wider),/proof rejected for writer 1/)
assert.throws(() => previewCpcResize({...source,responses:[first,{...second,request:first.request}]},wider),/stale request/)
for (const widths of [[1,1], [1], [1,2,3], [1,0], [1,65537], [2,NaN], [2,1.5]]) {
  assert.throws(() => previewCpcResize(source,widths))
}
const apply = (select, input=source, review=JSON.parse(savedPlan)) =>
  resizeCpcSigning(input,wider,review,select)
const resumed = apply(plan => {
  assert.deepEqual(plan,preview)
  plan.writers[0].member.key = key(9)
  return [0]
})
assert.deepEqual(Buffer.from(resumed.packed),candidate(Buffer.alloc(8)))
assert.deepEqual(resumed.layout,{walletLockHash,widths:wider})
assert.equal(resumed.state.stage,'policy')
assert.deepEqual(resumed.state.pending.map(r=>r.writer),[1])
assert.equal(resumed.responses.length,1)
assert.notEqual(resumed.responses[0].request,first.request)
assert.equal(resumed.responses[0].proof,first.proof)
const again = responses => stage(responses,verify,resumed.packed,resumed.layout)
assert.deepEqual(again(resumed.responses),resumed.state)
assert.equal(resumed.importedCandidate,resumed.state.progress.candidate)
progress(resumed.state,candidate(Buffer.concat([rawProofs[0],Buffer.alloc(7)])),
  'partially-authorized',['accepted','ready','waiting'],wider)
assert.throws(()=>again([first]),/stale request/)
assert.throws(()=>again([...resumed.responses,second]),/stale request/)
const refreshed = [...resumed.responses,response(resumed.state.pending[0])]
assert.equal(again(refreshed).pending[0].digest,wallet.pending[0].digest)
assert.throws(()=>again([...refreshed,last]),/stale request/)
const done = again([...refreshed,response(again(refreshed).pending[0])])
// Final bytes converge. The receipt still describes the resized proposal.
const resizedComplete = structuredClone(complete)
resizedComplete.placements[1].reservation.placeholder = wider[1]
assert.deepEqual(done,resizedComplete)
assert.deepEqual(apply(()=>[]).responses,[])
for (const invalid of [[1],[2],[0,0],[0,1],[-1],['0'],true,Promise.resolve([0])]) {
  assert.throws(()=>apply(()=>invalid))
}
assert.throws(()=>apply(plan=>{plan.writers[1].status='eligible';return [1]}),/ineligible/)
assert.throws(()=>apply(()=>[0],{...source,verify:req=>req.writer!==0||req.id===first.request}),/proof rejected for writer 0/)
const changes = [
  r=>{r.writers[1].status='eligible'}, r=>{r.writers[0].before.offset++},
  r=>{r.writers[0].member.key=key(9)}, r=>{r.writers.reverse()}, r=>{r.wallet.proof=key(3)},
  r=>{r.proposed=r.original}, r=>{r.extra=true}, r=>{delete r.context}
]
const forbid = ()=>assert.fail('stale review reached permission check')
for (const change of changes) {
  const changed = JSON.parse(savedPlan)
  change(changed)
  assert.throws(()=>apply(forbid,source,changed),/stale reservation review/)
}
assert.throws(()=>apply(forbid,{...source,responses:[first,alternate],verify:()=>true}),/stale reservation review/)
assert.throws(()=>resizeCpcSigning(source,[1,6],preview,forbid),/stale reservation review/)
const sealed = {...source,responses:[first,second,last]}
const closed = previewCpcResize(sealed,wider)
assert.equal(closed.priorStage,'assembled')
assert.match(closed.wallet.proof,/^0x[0-9a-f]{64}$/)
assert.throws(()=>apply(forbid,sealed),/stale reservation review/)
assert.throws(()=>apply(()=>[2],sealed,closed),/ineligible/)
assert.deepEqual(apply(()=>[0],sealed,closed),resumed)
const none = previewCpcResize({...source,responses:[second]},wider)
assert.deepEqual(none.writers.map(w=>w.status),['unsigned','seal-changed'])
const moved = previewCpcResize(source,[2,1])
assert.deepEqual(moved.writers.map(w=>w.status),['seal-changed','seal-changed'])
assert.equal(moved.writers[1].before.length,moved.writers[1].after.length)
const sameBytes = { ...source, packed:candidate(Buffer.alloc(3)), layout:{walletLockHash,widths:[1,2]} }
const repartition = stage([],verify,sameBytes.packed,sameBytes.layout).pending.map(response)
const same = previewCpcResize({...sameBytes,responses:repartition},[2,1])
assert.equal(same.original,same.proposed)
assert.deepEqual(same.writers.map(w=>w.status),['seal-changed','seal-changed'])
assert.deepEqual(proposalTx,original)
assert.deepEqual(stage([first,second,last]),complete)
const commit = bytes => hex(reviewSigningMessage(bytes,{
  mode:{kind:'blake2b256', personalization:[...Buffer.from('ckb-default-hash')]},
  parts:[{frame:'raw',span:{offset:0,length:bytes.length}}], prefix:[],suffix:[]
}).message.digest)
assert.equal(preview.priorCandidate,commit(candidate(proofs)))
assert.equal(closed.priorCandidate,commit(complete.packed))
assert.equal(preview.maximalCandidate,commit(candidate(Buffer.concat([rawProofs[0],Buffer.alloc(7)]))))
assert.equal(preview.writers[1].proof,commit(vec(rawProofs[1])))
assert.equal(resumed.importedCandidate,preview.maximalCandidate)
assert.equal(apply(()=>[]).importedCandidate,preview.proposed)
const reordered = Object.fromEntries(Object.entries(preview).reverse())
assert.deepEqual(apply(()=>[0],source,reordered),resumed)
assert.throws(()=>apply(forbid,source,{...preview,maximalCandidate:preview.proposed}),/stale reservation review/)
