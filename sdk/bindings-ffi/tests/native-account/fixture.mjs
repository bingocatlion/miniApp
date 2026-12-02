// Exercises a compiled Swift or Kotlin probe against the shared loopback fixture.
import assert from 'node:assert/strict'
import { spawn } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { startNativeAccountFixture } from '../../../tests/native-account-fixture.mjs'

const [executable, ...args] = process.argv.slice(2)
assert.ok(executable, 'pass a compiled Swift or Kotlin probe')
const storage = await mkdtemp(join(tmpdir(), 'mp-native-account-probe-'))
const fixture = await startNativeAccountFixture()
try {
  const child = spawn(executable, [...args, fixture.origin, storage], { stdio: 'inherit', timeout: 30_000 })
  const result = await new Promise((resolve, reject) => {
    child.once('error', reject)
    child.once('exit', (code, signal) => resolve({ code, signal }))
  })
  const requests = fixture.assertComplete()
  assert.deepEqual(result, { code: 0, signal: null })
  console.log(`Verified ${requests} native account requests, including rate limit, OTP login and session rotation`)
} finally {
  await fixture.close()
  await rm(storage, { recursive: true, force: true })
}
