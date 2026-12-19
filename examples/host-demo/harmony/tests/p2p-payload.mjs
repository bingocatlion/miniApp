import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { copyFile, mkdtemp, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, before, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const root = new URL('../../../../', import.meta.url)
const require = createRequire(import.meta.url)
let stage
let ciphertextBase64

before(async () => {
  stage = await mkdtemp(join(tmpdir(), 'mp-harmony-demo-p2p-'))
  await copyFile(new URL('../entry/src/main/ets/host/HostP2pPayload.ets', import.meta.url),
    join(stage, 'HostP2pPayload.ts'))
  const compiler = process.env.TSC ?? fileURLToPath(new URL('sdk/platforms/web/node_modules/.bin/tsc', root))
  execFileSync(compiler, ['--strict', '--target', 'ES2022', '--module', 'commonjs', 'HostP2pPayload.ts'],
    { cwd: stage, stdio: 'inherit' })
  ciphertextBase64 = require(join(stage, 'HostP2pPayload.js')).ciphertextBase64
})

after(async () => {
  if (stage !== undefined) await rm(stage, { recursive: true, force: true })
})

test('preserves exact opaque bytes using canonical padded Base64', () => {
  const bytes = Buffer.from(Array.from({ length: 1024 }, (_, index) => index % 256))
  const encoded = ciphertextBase64(` \n${bytes.toString('base64')}\t`)
  assert.deepEqual(Buffer.from(encoded, 'base64'), bytes)
  assert.equal(ciphertextBase64(Buffer.alloc(65536, 42).toString('base64')).length, 87384)
  for (const invalid of ['', 'QQ', 'Q R==', 'QR==', '_w==', 'QQ===', 'Q==Q', Buffer.alloc(65537).toString('base64')]) {
    assert.throws(() => ciphertextBase64(invalid), /Invalid Base64 ciphertext/)
  }
})
