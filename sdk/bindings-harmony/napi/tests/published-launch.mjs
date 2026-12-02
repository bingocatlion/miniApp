import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash, generateKeyPairSync, randomUUID, sign } from 'node:crypto'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { createRequire } from 'node:module'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import test from 'node:test'

const require = createRequire(import.meta.url)

/** Restricts the smoke test to disposable loopback services. */
function localHttp(input) {
  const url = new URL(input)
  assert.ok(url.protocol === 'http:' && url.hostname === '127.0.0.1' && !url.username && !url.password,
    'fixture endpoints must be on HTTP loopback')
  return url
}

/** Counts actual Harmony launch reports scoped to the seeded application and release. */
function eventCounts(release) {
  const { app_id: appId, version_code: version } = release
  assert.match(appId, /^mp_app_[0-9A-HJKMNP-TV-Z]{26}$/)
  assert.ok(Number.isSafeInteger(version) && version > 0)
  const filter = JSON.stringify([{ app_id: appId, version_code: version, type: 'launch', scene: '1001' }])
  const sql = `SELECT
    (SELECT count(*) FROM mp_dist.sdk_event_inbox
     WHERE processed_at IS NOT NULL AND batch ->> 'os' = 'harmony'
       AND batch -> 'events' @> '${filter}'::jsonb),
    (SELECT count(*) FROM mp_analytics.analytics_outbox AS outbox
     JOIN mp_miniapp.miniapp AS app ON outbox.payload ->> 'app_id' = app.id::text
     WHERE app.app_id = '${appId}' AND outbox.event = 'MiniAppLaunch'
       AND outbox.payload ->> 'version_code' = '${version}' AND outbox.payload ->> 'os' = 'harmony');`
  const { MP_TEST_BR11_PSQL: psql, MP_TEST_BR11_PG_SOCKET: socket, MP_TEST_BR11_PG_PORT: port } = process.env
  assert.ok(psql && socket?.startsWith('/') && /^\d+$/.test(port), 'provide the isolated PostgreSQL Unix socket')
  return execFileSync(psql, ['-XAqt', '-v', 'ON_ERROR_STOP=1', '-h', socket, '-p', port, '-U', 'postgres',
    '-d', 'mp_platform', '-c', sql], { encoding: 'utf8' }).trim().split('|').map(Number)
}

test('Harmony N-API connects to signed distribution, verifies the publication and reports a launch',
  { timeout: 20_000 }, async t => {
    const { MpSdk } = require(process.env.MP_TEST_HARMONY_SDK_MODULE)
    const seed = JSON.parse(await readFile(process.env.MP_TEST_BR11_SEED, 'utf8'))
    const { release } = seed
    const endpoint = localHttp(process.env.MP_TEST_BR11_DIST_ORIGIN)
    const cdn = localHttp(process.env.MP_TEST_BR11_CDN_ORIGIN)
    const storage = await mkdtemp(join(tmpdir(), 'mp-harmony-published-'))
    const { publicKey, privateKey } = generateKeyPairSync('ed25519')
    let sdk
    t.after(async () => {
      try { await sdk?.shutdown() } finally {
        sdk?.free()
        await rm(storage, { recursive: true, force: true })
      }
    })
    sdk = MpSdk.createPlatform({ base_url: endpoint.origin, host_key: seed.host_key,
      host_secret: seed.host_key_secret, storage_root: storage, device_id: randomUUID(),
      device_public_key_b64: publicKey.export({ format: 'jwk' }).x }, {
      async signDevice(message) { return sign(null, Buffer.from(message, 'base64url'), privateKey).toString('base64url') },
    })

    const before = eventCounts(release)
    const launch = await sdk.prepareLaunch(release.app_alias)
    assert.equal(launch.allowed, true)
    assert.equal(launch.app_id, release.app_id)
    assert.equal(sdk.verifyLaunchTicket(launch.ticket, release.app_id), 0)
    const manifestUrl = localHttp(launch.manifest_url)
    assert.ok(manifestUrl.origin === endpoint.origin, 'manifest stays with distribution')
    assert.deepEqual([...manifestUrl.searchParams.keys()].sort(), ['lang', 'mt'])
    const response = await fetch(manifestUrl, { redirect: 'error' })
    assert.equal(response.status, 200)
    const { code, data } = await response.json()
    assert.equal(code, 0)
    assert.deepEqual([data.appId, data.path, data.versionCode, data.sha256],
      [release.app_id, 'pages/index', release.version_code, release.sha256])
    const packageUrl = localHttp(data.packageUrl)
    assert.ok(packageUrl.origin === cdn.origin, 'archive stays on the fixture CDN')
    const download = await fetch(packageUrl, { redirect: 'error' })
    assert.equal(download.status, 200)
    assert.equal(createHash('sha256').update(Buffer.from(await download.arrayBuffer())).digest('hex'), release.sha256)

    const invoke = async (module, event, args = {}) => JSON.parse(await sdk.bridgeInvoke(module, `${module}.${event}`,
      JSON.stringify({ ...args, __mp: { v: 1, appId: release.app_id, ticket: launch.ticket,
        rid: '0193fc00-0000-7000-8000-000000000001' } }), release.app_id))
    const hello = await invoke('MPAuth', '__hello')
    assert.deepEqual([hello.bridge_version, hello.platform], [1, 'harmony'])
    const info = await invoke('MPUpdate', 'getLaunchInfo')
    assert.deepEqual([info.version_code, info.from_cache], [release.version_code, false])
    assert.deepEqual(await invoke('MPUpdate', 'track', { events: [{ type: 'launch', ts: Date.now(), scene: 1001 }] }), { queued: 1 })
    assert.deepEqual(await invoke('MPUpdate', 'flush'), { sent: 1 })
    assert.deepEqual(eventCounts(release), before.map(count => count + 1))
    sdk.closeLaunchTicket(launch.ticket, release.app_id)
    assert.equal(sdk.verifyLaunchTicket(launch.ticket, release.app_id), 1302)
  })
