import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { randomBytes } from 'node:crypto'
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'
import { build } from 'esbuild'

const checkSize = fileURLToPath(new URL('../check-size.mjs', import.meta.url))
const pkg = JSON.parse(readFileSync(new URL('../package.json', import.meta.url), 'utf8'))

test('reports passing builds and fails either exceeded gzip budget with a job summary', t => {
  const dist = mkdtempSync(join(tmpdir(), 'mp-miniapp-size-'))
  t.after(() => rmSync(dist, { force: true, recursive: true }))
  const summary = join(dist, 'summary.md')
  const names = new Set(Object.values(pkg.exports).flatMap(entry => [entry.import, entry.require]))
  for (const path of names) writeFileSync(join(dist, path.split('/').at(-1)), 'export const fixture = true')
  writeFileSync(join(dist, 'runtime.mjs'), 'export const fixture = true')
  writeFileSync(join(dist, 'runtime.cjs'), 'exports.fixture = true')
  const run = () => spawnSync(process.execPath, [checkSize, dist], { encoding: 'utf8', env: { ...process.env, GITHUB_STEP_SUMMARY: summary } })

  const passing = run()
  assert.equal(passing.status, 0, passing.stderr)
  assert.match(passing.stdout, /ESM.*core.*8192.*PASS/)
  assert.match(passing.stdout, /CommonJS.*full.*18432.*PASS/)

  writeFileSync(join(dist, 'runtime.mjs'), randomBytes(9 * 1024))
  const oversizedCore = run()
  assert.equal(oversizedCore.status, 1)
  assert.match(oversizedCore.stdout, /ESM.*core.*8192.*FAIL/)
  assert.match(oversizedCore.stdout, /ESM.*full.*18432.*PASS/)

  writeFileSync(join(dist, 'wx-compat.cjs'), randomBytes(19 * 1024))
  const oversizedFull = run()
  assert.equal(oversizedFull.status, 1)
  assert.match(oversizedFull.stdout, /CommonJS.*core.*8192.*PASS/)
  assert.match(oversizedFull.stdout, /CommonJS.*full.*18432.*FAIL/)
  assert.match(readFileSync(summary, 'utf8'), /CommonJS.*full.*18432.*FAIL/)
})

test('the published file-only import bundles only its facade and the shared runtime', async () => {
  const { metafile } = await build({
    stdin: { contents: "export { file } from '@mp/miniapp-sdk/file'", resolveDir: fileURLToPath(new URL('../', import.meta.url)) },
    bundle: true, write: false, metafile: true, format: 'esm', target: 'es2017', platform: 'neutral',
  })
  const bundled = Object.keys(metafile.inputs).filter(path => path.endsWith('.mjs')).map(path => path.split('/').at(-1)).sort()
  assert.deepEqual(bundled, ['file.mjs', 'runtime.mjs'])
})
