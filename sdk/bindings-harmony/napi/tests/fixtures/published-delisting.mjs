import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { createHash, generateKeyPairSync, randomUUID, sign } from 'node:crypto'
import { once } from 'node:events'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { createServer } from 'node:http'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { buffer } from 'node:stream/consumers'
import { setTimeout } from 'node:timers/promises'

const register = '/v1/dist/device:register'
const launch = '/v1/dist/launch:check'
const releaseSnapshotTtlMs = 10_500

/** Restricts the fixture transport to the declared loopback services. */
function localHttp(value) {
  const url = new URL(value)
  assert.ok(url.protocol === 'http:' && url.hostname === '127.0.0.1' && url.port && !url.username && !url.password)
  return url
}

/** Moves only the disposable Docker seed between listed and delisted. */
function setListing(release, before, after) {
  const database = new URL(process.env.TEST_DATABASE_URL)
  const container = process.env.MP_TEST_ENV_PG_CONTAINER
  assert.ok(container && ['postgres:', 'postgresql:'].includes(database.protocol) && database.hostname === '127.0.0.1' &&
    database.port && database.pathname === '/mp_platform')
  const format = '{{ index .Config.Labels "mp.test-env" }} {{ range index .NetworkSettings.Ports "5432/tcp" }}{{ .HostIp }}:{{ .HostPort }} {{ end }}'
  const binding = execFileSync('docker', ['inspect', '--type', 'container', '--format', format, '--', container],
    { encoding: 'utf8' }).trim().split(/\s+/)
  assert.deepEqual(binding, ['1', database.host], 'listing changes require the matching disposable Docker database')
  assert.match(release.app_id, /^mp_app_[0-9A-HJKMNP-TV-Z]{26}$/)
  assert.match(release.app_alias, /^[a-z][a-z0-9_]{3,31}$/)
  const sql = `UPDATE mp_miniapp.miniapp SET listing = '${after}'
               WHERE app_id = '${release.app_id}' AND app_alias = '${release.app_alias}'
               AND listing = '${before}' RETURNING app_alias;`
  const env = { ...process.env, PGPASSWORD: decodeURIComponent(database.password) }
  const row = execFileSync(process.env.MP_TEST_BR11_PSQL, ['-XqAt', '-v', 'ON_ERROR_STOP=1',
    '-h', database.hostname, '-p', database.port, '-U', decodeURIComponent(database.username),
    '-d', database.pathname.slice(1)], { input: sql, env, encoding: 'utf8' }).trim()
  assert.equal(row, release.app_alias, 'only the seeded release should change')
}

/** Records signed server decisions and can cut the distribution connection before forwarding. */
async function relayDistribution(t, endpoint, manifestPath) {
  const trace = { devices: [], launches: [], manifests: 0,
    disconnected: { launchChecks: 0, registrations: 0 }, offline: false, invalid: 0 }
  const server = createServer(async (request, reply) => {
    try {
      const target = new URL(request.url, endpoint)
      assert.equal(target.origin, endpoint.origin, 'distribution request must stay on loopback')
      const path = target.pathname
      const sdkRequest = request.method === 'POST' && (path === register || path === launch)
      const manifestRequest = request.method === 'GET' && path === manifestPath
      assert.ok(sdkRequest || manifestRequest, 'unexpected distribution route')
      if (sdkRequest) {
        assert.ok(['x-host-key', 'x-host-sign', 'x-host-ts'].every(name => request.headers[name]),
          'distribution request must be signed')
      }
      if (trace.offline) {
        assert.ok(sdkRequest, 'an offline refusal should never request a manifest')
        if (path === launch) trace.disconnected.launchChecks++
        else trace.disconnected.registrations++
        request.socket.destroy()
        return
      }
      const headers = new Headers(Object.entries(request.headers))
      for (const name of ['host', 'connection', 'accept-encoding', 'content-length']) headers.delete(name)
      const body = sdkRequest ? await buffer(request) : undefined
      const upstream = await fetch(target, { method: request.method, headers, body,
        redirect: 'error', signal: AbortSignal.timeout(5_000) })
      const raw = Buffer.from(await upstream.arrayBuffer())
      const decoded = JSON.parse(raw)
      const data = decoded.data
      if (path === register) {
        trace.devices.push({ status: upstream.status, code: decoded.code, platform: JSON.parse(body).platform })
      } else if (path === launch) {
        trace.launches.push({ status: upstream.status, code: decoded.code, allowed: data?.allowed,
          reason: data?.reason ?? null, action: data?.action ?? null,
          hasTicket: typeof data?.launch_ticket === 'string' && data.launch_ticket.startsWith('mplt_') })
      } else {
        trace.manifests++
      }
      reply.writeHead(upstream.status, { 'Content-Type': 'application/json',
        'Cache-Control': upstream.headers.get('cache-control') ?? 'no-store' })
      reply.end(raw)
    } catch {
      trace.invalid++
      reply.writeHead(502).end('{}')
    }
  })
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => new Promise(resolve => server.close(resolve)))
  return { trace, origin: `http://127.0.0.1:${server.address().port}` }
}

/** Confirms the native host honors the same delisting through a new SDK handle while offline. */
export async function checkPublishedDelisting(t, { MpMiniProgramHost, DMPAppManager }, MpSdk) {
  const seed = JSON.parse(await readFile(process.env.MP_TEST_BR11_SEED, 'utf8'))
  const { release } = seed
  const endpoint = localHttp(process.env.MP_TEST_BR11_DIST_ORIGIN)
  const cdn = localHttp(process.env.MP_TEST_BR11_CDN_ORIGIN)
  const manifestPath = `/v1/dist/apps/${release.app_id}/manifest`
  const { trace, origin } = await relayDistribution(t, endpoint, manifestPath)
  const dataDir = await mkdtemp(join(tmpdir(), 'mp-harmony-delisted-'))
  const archivePath = join(dataDir, 'publication.zip')
  const { publicKey, privateKey } = generateKeyPairSync('ed25519')
  const config = { base_url: origin, host_key: seed.host_key, host_secret: seed.host_key_secret,
    storage_root: join(dataDir, 'sdk'), device_id: randomUUID(), device_public_key_b64: publicKey.export({ format: 'jwk' }).x }
  const signer = { async signDevice(message) {
    return sign(null, Buffer.from(message, 'base64url'), privateKey).toString('base64url')
  } }
  const manager = DMPAppManager.sharedInstance()
  let sdk
  let delisted = false

  /** Closes the current runtime so the next attempt must load persistent admission state. */
  async function closeSdk() {
    if (!sdk) return
    try { await sdk.shutdown() } finally { sdk.free(); sdk = undefined }
  }
  t.after(async () => {
    try { await closeSdk() } finally {
      if (delisted) setListing(release, 'delisted', 'listed')
      await rm(dataDir, { recursive: true, force: true })
    }
  })
  /** Uses the production wrapper with the Node fixture's Dimina presentation boundary. */
  function openHost() {
    sdk = MpSdk.createPlatform(config, signer)
    return new MpMiniProgramHost(sdk, (app, ticket) => { app.registeredTicket = ticket })
  }

  let host = openHost()
  const presentation = await host.startMiniProgram({}, release.app_alias, 'Delisting contract')
  assert.equal(presentation.appId, release.app_id)
  const app = manager.existApp(release.app_id)
  const ticket = app.lastConfig.query.get('__mpt')
  assert.ok(typeof ticket === 'string' && ticket.startsWith('mplt_'))
  assert.equal(sdk.verifyLaunchTicket(ticket, release.app_id), 0)
  const manifest = localHttp(app.appConfig.updateManifestUrl)
  assert.equal(manifest.origin, origin)
  assert.deepEqual([...manifest.searchParams.keys()].sort(), ['lang', 'mt'])
  const manifestResponse = await fetch(manifest, { redirect: 'error' })
  assert.equal(manifestResponse.status, 200)
  const { data } = await manifestResponse.json()
  assert.deepEqual([data.appId, data.path, data.versionCode, data.sha256],
    [release.app_id, 'pages/index', release.version_code, release.sha256])
  const archive = localHttp(data.packageUrl)
  assert.equal(archive.origin, cdn.origin)
  const download = await fetch(archive, { redirect: 'error' })
  assert.equal(download.status, 200)
  const archiveBytes = Buffer.from(await download.arrayBuffer())
  assert.equal(createHash('sha256').update(archiveBytes).digest('hex'), release.sha256)
  await writeFile(archivePath, archiveBytes)
  await presentation.close()
  assert.equal(sdk.verifyLaunchTicket(ticket, release.app_id), 1302)
  await host.installMiniProgram(release.app_id, archivePath)
  const beforeRefusal = [manager.configLogs.length, manager.operations.length, trace.manifests]

  setListing(release, 'listed', 'delisted')
  delisted = true
  await setTimeout(releaseSnapshotTtlMs)
  const expectRefusal = error => error.code === 9018 && error.errorKey === 'sdk.launch_refused' &&
    error.details.reason === 'delisted' && error.details.action === 'keep' && !error.uninstallFailed
  await assert.rejects(host.startMiniProgram({}, release.app_alias, 'Delisted online'), expectRefusal)
  assert.deepEqual(trace.devices, [{ status: 200, code: 0, platform: 'harmony' }])
  assert.deepEqual(trace.launches.map(({ status, code, allowed, hasTicket }) => [status, code, allowed, hasTicket]),
    [[200, 0, true, true], [200, 0, false, false]])
  assert.deepEqual([trace.launches[1].reason, trace.launches[1].action], ['delisted', 'keep'])

  trace.offline = true
  await assert.rejects(host.startMiniProgram({}, release.app_alias, 'Delisted on disconnected session'), expectRefusal)
  assert.ok(trace.disconnected.launchChecks >= 1, 'the running SDK should attempt a launch check')
  await closeSdk()
  host = openHost()
  await assert.rejects(host.startMiniProgram({}, release.app_alias, 'Delisted offline'), expectRefusal)
  await assert.rejects(host.startMiniProgram({}, release.app_id, 'Canonical ID offline'), expectRefusal)
  assert.equal(manager.existApp(release.app_id), null)
  assert.equal(sdk.verifyLaunchTicket(ticket, release.app_id), 1302)
  assert.deepEqual([manager.configLogs.length, manager.operations.length, trace.manifests], beforeRefusal)
  assert.deepEqual(await readFile(archivePath), archiveBytes)
  assert.ok(trace.disconnected.registrations >= 2, 'the reopened SDK should attempt enrollment for both selectors')
  assert.equal(trace.launches.length, 2)
  assert.equal(trace.devices.length, 1)
  assert.equal(trace.invalid, 0)

  setListing(release, 'delisted', 'listed')
  delisted = false
  console.log('HARMONY_PUBLISHED_DELISTING_PASS ' + JSON.stringify({
    signedRegistrations: trace.devices.length, launchResponses: trace.launches,
    offlineAttempts: trace.disconnected, offlineRefusalCodes: [9018, 9018, 9018], cachedAfterReopen: true,
    manifestRequests: trace.manifests, packageDownloads: 1, containerCreationsAfterDelisting: 0,
    uninstallAttemptsAfterDelisting: 0, retainedPackageDigest: release.sha256, listingRestored: true,
  }))
}
