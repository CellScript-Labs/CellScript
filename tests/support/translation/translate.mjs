// Offline replay of the 20 signed-receipt translation inventories. Only
// compiler evidence and generated SDK checks are produced by this driver.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync, readdirSync, existsSync } from 'node:fs'
import { join, resolve } from 'node:path'

const [compiler, checkout, target, filter] = process.argv.slice(2)
const sha = bytes => createHash('sha256').update(bytes).digest('hex')
const read = path => JSON.parse(readFileSync(path))
const digest = value => sha(JSON.stringify(value, (_, v) =>
  v && typeof v === 'object' && !Array.isArray(v)
    ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0))
    : v))
const projects = read(new URL('./translations.json', import.meta.url))
assert.equal(projects.length, 20)
assert.equal(new Set(projects.map(x => x.project)).size, 20)
if (filter) assert(projects.some(x => x.project === filter))
assert.equal(projects.reduce((n, x) => n + x.entries, 0), 69)
const program = resolve(compiler)
const version = execFileSync(program, ['--version'], {encoding:'utf8'}).trim().split(' ')[1]
const compilerSha256 = sha(readFileSync(program))
for (const {project, driver, source, entries} of projects) {
  if (filter && project !== filter) continue
  const git = (...args) => execFileSync('git', ['-C', join(checkout, 'cellscript-' + project), ...args],
    {maxBuffer: 128 * 1024 * 1024})
  const lab = driver + ':research/checked-v17/'
  assert.equal(git('show', lab + 'translation.rev').toString().trim(), source)
  const cases = JSON.parse(git('show', lab + 'entries.json'))
  assert.equal(new Set(cases.map(c => c.entry)).size, entries)
  assert.equal(cases.length, entries)
  const output = resolve(target, project)
  const cwd = join(output, 'source')
  mkdirSync(output, {recursive: true})
  mkdirSync(cwd)
  execFileSync('tar', ['-x', '-C', cwd], {input: git('archive', source)})
  const run = (...args) => execFileSync(program, args, {cwd, stdio: ['ignore', 'pipe', 'pipe']})
  const locks = []
  if (version !== '0.33.0-alpha.2') {
    // Adjust the toolchain pin only in the extracted tree. Compute all
    // updated locks from the same original package paths before comparing.
    for (const file of readdirSync(cwd,{recursive:true}).filter(p => p.endsWith('Cell.toml'))) {
      const path = join(cwd,file)
      const manifest = readFileSync(path,'utf8')
      const revised = manifest.replace('cellscript_version = "=0.33.0-alpha.2"', 'cellscript_version = "='+version+'"')
      if (manifest !== revised) writeFileSync(path, revised)
    }
    for (const dir of new Set(cases.map(c => c.path).filter(p => existsSync(join(cwd,p,'Cell.toml'))))) {
      execFileSync(program, ['lock','--json'], {cwd:join(cwd,dir)})
      locks.push([dir,sha(readFileSync(join(cwd,dir,'Cell.lock')))])
    }
  }
  const rows = []
  for (const expected of cases) {
    const { path, name, kind, entry } = expected
    assert(['action','lock'].includes(kind))
    const dir = join(output, entry)
    mkdirSync(dir)
    for (const mode of ['compiled', 'independent']) {
      const elf = join(dir, mode + '.elf')
      const sdk = join(dir, mode)
      run('./' + path, '--entry-' + kind, name, '--target', 'riscv64-elf', '--target-profile', 'ckb',
        '--artifact-assurance', mode, '-o', elf)
      run('verify-artifact', elf, '--expect-target-profile', 'ckb', '--deny-fail-closed',
        '--verify-sources', '--artifact-assurance', mode)
      const code = readFileSync(elf)
      const meta = read(elf + '.meta.json')
      const record = mode === 'independent' ? read(elf + '.lowering.json') : null
      assert.equal(meta.runtime.proof_plan_soundness.issue_count, 0)
      const endpoints = meta[kind + 's'].filter(row => row.name === name)
      assert.equal(endpoints.length, 1)
      const [endpoint] = endpoints
      run('gen-builder', '--target', 'typescript', '--metadata', elf + '.meta.json', '-o', sdk)
      const manifest = read(join(sdk, 'cellscript-builder-manifest.json'))
      assert.equal(manifest.artifact_hash, meta.artifact_hash)
      assert.equal(manifest.verified_bundle_id, meta.verified_artifact.verified_bundle_id ?? null)
      const built = manifest[kind + 's'].find(item => item.name === name)
      if (kind === 'lock') assert.deepEqual(built.effects, endpoint.effects)
      else assert.deepEqual(built.runtime_accesses, endpoint.ckb_runtime_accesses)
      const result = execFileSync('npm', ['test'], {cwd: sdk, encoding:'utf8'})
      const count = key => Number(result.match(new RegExp('^# ' + key + ' ([0-9]+)$', 'm'))?.[1])
      const tests = ['pass','fail','skipped'].map(count)
      assert.equal(tests[1], 0)
      assert(tests.every(Number.isSafeInteger))
      assert.deepEqual(tests,expected.tests)
      writeFileSync(join(dir, mode + '.sdk.log'),result)
      const row = {project, driver, source, entry, kind, name, mode,
        elf:sha(code), bytes:code.length, frames:record?.entries.map(e => [e.name,e.frame_size_bytes,e.outgoing_argument_bytes]),
        interface:meta.interface_hash, contract:meta.verified_artifact.entry_contract_id,
        builder:digest(manifest), abi:digest(meta.public_interface),
        effects:digest(endpoint.effects), selectors:digest(endpoint.ckb_runtime_accesses ?? null),
        plans:(meta.runtime.proof_plan ?? []).length, proof:digest(meta.runtime.proof_plan ?? null), tests}
      row.changedSinceV17 = ['elf','bytes','effects','selectors','plans','proof','tests']
        .filter(key => JSON.stringify(row[key]) !== JSON.stringify(expected[key]))
      rows.push(row)
      console.log(project,entry,mode,row.elf,tests,row.changedSinceV17)
    }
    assert.deepEqual(readFileSync(join(dir,'compiled.elf')),readFileSync(join(dir,'independent.elf')))
  }
  writeFileSync(join(output, 'result.json'), JSON.stringify({compilerSha256, locks, rows},null,2)+'\n')
}
