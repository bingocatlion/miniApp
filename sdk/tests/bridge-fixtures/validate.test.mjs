import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { test } from 'node:test'
import { appendFileSync, mkdtempSync, readFileSync, rmSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { generate, render } from './gen.mjs'
import { loadCatalog, materializeFixture, validateCatalog, validateFailure } from './validate.mjs'

const failure = {
  name: 'ticket_mismatch', event: 'MPUpdate.watch',
  result: {
    code: 1302, errCode: 1302, errMsg: 'MPUpdate.watch:fail ticket mismatch',
    error_key: 'error.tenant.access_denied', request_id: '0193fc00-0000-7000-8000-000000000001',
    retryable: false, details: { reason: 'ticket_mismatch' },
  },
}

test('accepts a canonical framework failure and rejects token or path text', () => {
  assert.doesNotThrow(() => validateFailure(failure))
  for (const message of ['mplt_fake-value', 'difile://tmp/photo', '/Users/example/photo', 'C:\\private\\photo']) {
    const invalid = structuredClone(failure)
    invalid.result.errMsg += ` ${message}`
    assert.throws(() => validateFailure(invalid), /fail message/)
  }
})

test('rejects inconsistent error codes and the wrong qualified event', () => {
  const invalid = structuredClone(failure)
  invalid.result.errCode = 9012
  assert.throws(() => validateFailure(invalid), /error codes/)
  invalid.result.errCode = 1302
  invalid.result.errMsg = 'MPAuth.__hello:fail ticket mismatch'
  assert.throws(() => validateFailure(invalid), /fail message/)
})

test('requires implicit onEvent companions and preserves the exact version 1 names', () => {
  const protocol = '## 6. 事件目录\n### MPUpdate\n| `onEvent` | — | payload |\n## 7. 能力门控\n'
  const envelope = { v: 1, appId: 'mp_app_01K99YKXYVF3ER0CQ2VP4SH0ZZ', ticket: 'mplt_' + 'A'.repeat(43), rid: failure.result.request_id }
  const events = ['__hello', 'watch', 'unwatch', 'onEvent'].map(event => ({
    module: 'MPUpdate', event, capability: null, feature: null, implemented: false,
    request: event === 'onEvent' ? null : {},
    success: event === 'onEvent' ? { type: 'event', sub: 'w_1', seq: 1, payload: { kind: 'readiness' } } : {},
    fail: ['ticket_mismatch'],
  }))
  const catalog = {
    bridge_version: 1, envelope, failures: [failure],
    modules: [{ module: 'MPUpdate', capability: null, feature: 'updates', native_only: false, events }],
  }
  assert.doesNotThrow(() => validateCatalog(catalog, protocol))
  catalog.modules[0].events = events.filter(event => event.event !== 'unwatch')
  assert.throws(() => validateCatalog(catalog, protocol), /missing.*MPUpdate.unwatch/)
})

test('materializes real envelopes and event-specific failure messages from the catalog', () => {
  const catalog = loadCatalog()
  const media = catalog.modules.find(module => module.module === 'MPMedia')
  const event = media.events.find(event => event.event === 'pause')
  const ticket = 'mplt_' + 'A'.repeat(43)
  const fixture = materializeFixture(catalog, event, ticket)
  assert.equal(fixture.request.__mp.ticket, ticket)
  assert.equal(fixture.request.player_id, 'player_fixture')
  assert.equal(fixture.fail[0].errMsg, 'MPMedia.pause:fail ticket mismatch')
  assert.deepEqual(fixture.success, { player_id: 'player_fixture', state: 'paused', frame: 0 })
})

test('emits identical event names on every target and detects local artifact drift', t => {
  const catalog = loadCatalog()
  const artifacts = render(catalog)
  const expected = catalog.modules.flatMap(module => module.events.map(event => `${module.module}.${event.event}`))
  assert.equal(artifacts.size, 5)
  const root = mkdtempSync(join(tmpdir(), 'mp-bridge-fixtures-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  generate(root, catalog)
  const first = [...artifacts.keys()].map(path => readFileSync(join(root, path), 'utf8'))
  for (const source of first) {
    assert.deepEqual([...source.matchAll(/"(MP[A-Za-z0-9]+\.(?:__hello|[a-z][A-Za-z0-9]*))"/g)].map(match => match[1]), expected)
  }
  generate(root, catalog)
  assert.deepEqual([...artifacts.keys()].map(path => readFileSync(join(root, path), 'utf8')), first)
  assert.deepEqual(generate(root, catalog, true), [])
  const target = 'sdk/platforms/web/src/bridgeEvents.ts'
  appendFileSync(join(root, target), '// manual edit\n')
  assert.deepEqual(generate(root, catalog, true), [target])
})

test('executes both CLI entry points through a symlinked checkout path', t => {
  const root = mkdtempSync(join(tmpdir(), 'mp-bridge-cli-'))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const alias = join(root, 'fixtures')
  symlinkSync(fileURLToPath(new URL('./', import.meta.url)), alias, 'dir')
  const validate = execFileSync(process.execPath, [join(alias, 'validate.mjs')], { encoding: 'utf8' })
  const check = execFileSync(process.execPath, [join(alias, 'gen.mjs'), '--check'], { encoding: 'utf8' })
  assert.match(validate, /bridge v1: 80 events/)
  assert.match(check, /bridge event artifacts are current/)
})
