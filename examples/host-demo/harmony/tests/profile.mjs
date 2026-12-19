import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createPrivateKey, createPublicKey, randomUUID, sign, verify } from 'node:crypto'
import { copyFile, mkdtemp, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { after, before, test } from 'node:test'
import { fileURLToPath } from 'node:url'

const require = createRequire(import.meta.url)
const root = new URL('../../../../', import.meta.url)
let stage
let profile

before(async () => {
  stage = await mkdtemp(join(tmpdir(), 'mp-harmony-demo-profile-'))
  await copyFile(new URL('../entry/src/main/ets/host/DemoProfile.ets', import.meta.url), join(stage, 'DemoProfile.ts'))
  const tsc = process.env.TSC ?? fileURLToPath(new URL('sdk/platforms/web/node_modules/.bin/tsc', root))
  execFileSync(tsc, ['--strict', '--target', 'ES2022', '--module', 'commonjs', 'DemoProfile.ts'],
    { cwd: stage, stdio: 'inherit' })
  profile = require(join(stage, 'DemoProfile.js'))
})

after(async () => {
  if (stage !== undefined) await rm(stage, { recursive: true, force: true })
})

const seed = Array.from({ length: 32 }, (_, index) => index)
const sample = {
  origin: 'http://127.0.0.1:8080', app_id: 'local-demo', host_key: 'fixture-id',
  host_secret: 'fixture-secret', host_user_token: 'mphu_fixture',
  wire_app_ref: 'fixture-demo', wire_endpoint: null,
  signer_seed: seed, signer_public_key: seed, noise_key: seed,
}

test('parses the local JSON schema and refuses unsafe, partial or malformed input', () => {
  assert.deepEqual(profile.parseDemoProfile(JSON.stringify(sample)), sample)
  assert.throws(() => profile.parseDemoProfile('['), /^Error: Invalid demo profile JSON$/)
  for (const change of [{ signer_seed: [255] }, { noise_key: Array(32).fill(256) },
    { host_user_token: 'mphu_' }, { auth_issuer: true }, { device_id: '' }, { wire_endpoint: '' }]) {
    assert.throws(() => profile.parseDemoProfile(JSON.stringify({ ...sample, ...change })),
      /^Error: Incomplete demo profile$/)
  }
})

test('uses the shared base_url field for the native distribution origin', () => {
  const { origin, ...rest } = sample
  assert.equal(profile.parseDemoProfile(JSON.stringify({ ...rest, base_url: origin })).origin, origin)
  const override = 'http://127.0.0.1:8081'
  assert.equal(profile.parseDemoProfile(JSON.stringify({ ...sample, base_url: override })).origin, override)
})

test('the profile PKCS#8 encoding produces interoperable Ed25519 device signatures', () => {
  const key = createPrivateKey({ key: Buffer.from(profile.ed25519PrivateDer(seed)), format: 'der', type: 'pkcs8' })
  const expected = '03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8'
  const publicKey = createPublicKey(key)
  assert.equal(publicKey.export({ type: 'spki', format: 'der' }).subarray(-32).toString('hex'), expected)
  const challenge = Buffer.from('exact device request bytes')
  const signature = sign(null, challenge, key)
  assert.equal(signature.length, 64)
  assert.ok(verify(null, challenge, publicKey, signature))
})

test('the outbox UUID uses the full timestamp and preserves the random UUID variant', () => {
  const entropy = randomUUID()
  const id = profile.demoMessageId(1785448302721, entropy)
  assert.match(id, /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/)
  assert.equal(Number.parseInt(id.slice(0, 13).replace('-', ''), 16), 1785448302721)
  assert.equal(id.slice(15), entropy.slice(15))
})
