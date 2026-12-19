import { createHash, randomBytes } from 'node:crypto'
import { realpathSync } from 'node:fs'
import { readFile, realpath, stat } from 'node:fs/promises'
import { createServer } from 'node:http'
import { createServer as createHttpsServer } from 'node:https'
import { extname, join, sep } from 'node:path'
import { pathToFileURL } from 'node:url'
import { parseArgs } from 'node:util'
import { serveSiteAsset } from '../site-assets.mjs'
import { createBridgeCatalogFixture } from './bridge-catalog.mjs'

const DAY = 86_400_000
const DIST = '/v1/dist'
const CONTROL = '/__demo/state'
const ZIP = '/packages/demo.zip'
const WEB = '/packages/web/'
const MODES = new Set(['online', 'refused', 'uninstall', 'offline'])
const CONTENT_TYPES = new Map([
  ['.css', 'text/css'], ['.js', 'text/javascript'], ['.mjs', 'text/javascript'],
  ['.json', 'application/json'], ['.png', 'image/png'], ['.jpg', 'image/jpeg'],
  ['.webp', 'image/webp'], ['.svg', 'image/svg+xml'], ['.wasm', 'application/wasm'],
])

/** Loads the exported distribution contracts used by server and SDK teams. */
async function fixture(name) {
  const path = new URL(`../../../docs/contracts/fixtures/dist/${name}.json`, import.meta.url)
  return JSON.parse(await readFile(path, 'utf8'))
}

/** Issues an opaque test token in the format parsed by each production SDK. */
function token(prefix) {
  return `${prefix}_${randomBytes(32).toString('base64url')}`
}

/** Writes a cache-safe JSON response without including request metadata in logs. */
function json(response, status, value) {
  response.writeHead(status, { 'content-type': 'application/json', 'cache-control': 'no-store' })
  response.end(JSON.stringify(value))
}

/** Creates a distribution success envelope. */
function success(data) {
  return { code: 0, message: 'ok', data }
}

/** Reads a small JSON request object for the local fixture routes. */
async function requestBody(request, form = false) {
  const contentType = form ? 'application/x-www-form-urlencoded' : 'application/json'
  if (request.headers['content-type']?.split(';')[0] !== contentType) return undefined
  const chunks = []
  let size = 0
  for await (const chunk of request) {
    size += chunk.length
    if (size > 32 * 1024) return undefined
    chunks.push(chunk)
  }
  try {
    const raw = Buffer.concat(chunks)
    const text = raw.toString('utf8')
    const body = form ? Object.fromEntries(new URLSearchParams(text)) : JSON.parse(text)
    if (!body || typeof body !== 'object' || Array.isArray(body)) return undefined
    return { body, raw }
  } catch {
    return undefined
  }
}

/** Resolves a compiled asset confined to this demo app directory. */
async function webFile(root, relative) {
  try {
    const parts = relative.split('/').map(decodeURIComponent)
    if (parts.some(part => !part || part === '.' || part === '..' || /[/\\\0]/.test(part))) return undefined
    const target = await realpath(join(root, ...parts))
    if (!target.startsWith(root + sep) || !(await stat(target)).isFile()) return undefined
    return { bytes: await readFile(target), type: CONTENT_TYPES.get(extname(target)) ?? 'application/octet-stream' }
  } catch (error) {
    if (error instanceof URIError || error.code === 'ENOENT' || error.code === 'ENOTDIR') return undefined
    throw error
  }
}

/** Starts the local fixture service with a real zip and compiled Web package. */
export async function startMockDist({
  nativePackage, webAssets, port = 0, mode = 'online', site = new Map(),
  appId: selectedApp, entryPath, bridgeCatalog = false, bridgePlatform = 'android', developerTls,
}) {
  if (!MODES.has(mode)) throw new Error('Unknown mock distribution mode')
  if (!['android', 'ios'].includes(bridgePlatform)) throw new Error('Unknown native catalog platform')
  const [launch, manifest, archive] = await Promise.all([fixture('launch'), fixture('manifest'), readFile(nativePackage)])
  if (archive.length < 4 || archive.readUInt32LE(0) !== 0x04034b50) throw new Error('Provide a non-empty Dimina zip package')
  const appId = selectedApp ?? manifest.request.app_id
  if (!/^mp_app_[0-7][0-9A-HJKMNP-TV-Z]{25}$/.test(appId)) throw new Error('Invalid fixture app id')
  if (entryPath !== undefined && !/^[a-zA-Z0-9_-]+(?:\/[a-zA-Z0-9_-]+)*$/.test(entryPath)) throw new Error('Invalid fixture path')
  const alias = launch.launch_request.app_id
  const deviceKey = launch.launch_request.device_key_ref
  const catalog = bridgeCatalog ? createBridgeCatalogFixture(appId, deviceKey, bridgePlatform) : undefined
  const developer = developerTls && catalog ? createHttpsServer(developerTls, catalog.developerRequest) : undefined
  let developerPort
  const appRoot = await realpath(join(webAssets, appId))
  const archiveHash = createHash('sha256').update(archive).digest('hex')
  const manifestTokens = new Map()
  let currentToken
  let enrolledPlatform
  let origin

  /** Creates a replacement manifest token and keeps unexpired predecessors during rotation. */
  function renew(now) {
    for (const [previous, expiresAt] of manifestTokens) {
      if (expiresAt <= now) manifestTokens.delete(previous)
      else manifestTokens.set(previous, Math.min(expiresAt, now + 7 * DAY))
    }
    currentToken = token('mpmt')
    const expiresAt = now + 30 * DAY
    manifestTokens.set(currentToken, expiresAt)
    return expiresAt
  }

  /** Applies the demo scenario to a distribution request. */
  async function handle(request, response) {
    const url = new URL(request.url, origin)
    const path = url.pathname
    if (path === CONTROL && request.method === 'POST') {
      const input = await requestBody(request)
      const body = input?.body
      if (!MODES.has(body?.mode)) return json(response, 400, { code: 1001, message: 'Invalid demo mode' })
      mode = body.mode
      return json(response, 200, success({ mode }))
    }
    if (await serveSiteAsset(request, response, site, path)) return
    if (mode === 'offline') {
      request.socket.destroy()
      return
    }
    if (request.method === 'POST') {
      const input = await requestBody(request, Boolean(catalog) && path === '/oauth2/token')
      const now = Date.now()
      if (!input) return json(response, 400, { code: 1001, message: 'Invalid request' })
      const { body, raw } = input
      const catalogReply = catalog?.post(path, request, raw, body)
      if (catalogReply) return json(response, catalogReply.status ?? 200, catalogReply.wire ?? success(catalogReply.data))
      if (path === `${DIST}/device:register`) {
        if (!['device', 'public_key', 'platform', 'sdk'].every(key => typeof body[key] === 'string' && body[key])) {
          return json(response, 400, { code: 1001, message: 'Missing device registration fields' })
        }
        enrolledPlatform = body.platform
        const currentExpiry = manifestTokens.get(currentToken) ?? 0
        const expiresAt = currentExpiry > now ? currentExpiry : renew(now)
        return json(response, 200, success({
          device_key_ref: deviceKey, manifest_token: currentToken, manifest_token_expires_at: new Date(expiresAt).toISOString(),
        }))
      }
      if (path === `${DIST}/launch:check` || path === `${DIST}/manifest-token:rotate`) {
        if (!enrolledPlatform || body.device_key_ref !== deviceKey) return json(response, 401, launch.foreign_device_response)
        if (path.endsWith(':rotate')) {
          const expiresAt = renew(now)
          return json(response, 200, success({ manifest_token: currentToken, expires_at: new Date(expiresAt).toISOString() }))
        }
        if (body.app_id !== alias && body.app_id !== appId && !catalog?.acceptsSelector(body.app_id)) {
          return json(response, 404, { code: 1002, message: 'Unknown demo app' })
        }
        if (mode !== 'online') {
          const refusal = launch.refused_response
          return json(response, 200, { ...refusal, data: { ...refusal.data, action: mode === 'uninstall' ? 'uninstall' : 'keep' } })
        }
        const allowed = launch.allowed_response
        const policy = catalog ? catalog.launchPolicy(body.app_id, allowed.data, developerPort) : allowed.data
        return json(response, 200, { ...allowed, data: {
          ...policy, app_id: appId, path: entryPath ?? allowed.data.path,
          launch_ticket: token('mplt'), ticket_expires_at: new Date(now + DAY).toISOString(),
        } })
      }
    }
    if (request.method === 'GET') {
      if (path === `${DIST}/apps/${appId}/manifest`) {
        if (!((manifestTokens.get(url.searchParams.get('mt')) ?? 0) > Date.now())) {
          return json(response, 401, manifest.expired_response)
        }
        return json(response, 200, { ...manifest.response, data: {
          ...manifest.response.data, appId,
          path: entryPath ?? (enrolledPlatform === 'ios' ? launch.allowed_response.data.path : manifest.response.data.path),
          packageUrl: origin + ZIP, webBaseUrl: origin + WEB,
          size: archive.length, sha256: archiveHash,
        } })
      }
      if (path === ZIP) {
        response.writeHead(200, { 'content-type': 'application/zip', 'content-length': archive.length })
        response.end(archive)
        return
      }
      const prefix = `${WEB}${appId}/`
      if (path.startsWith(prefix)) {
        const file = await webFile(appRoot, path.slice(prefix.length))
        if (file) {
          response.writeHead(200, { 'content-type': file.type, 'content-length': file.bytes.length })
          response.end(file.bytes)
          return
        }
      }
    }
    json(response, 404, { code: 1002, message: 'Unknown demo route' })
  }

  const server = createServer((request, response) => void handle(request, response).catch(() => {
    if (!response.headersSent) json(response, 500, { code: 1000, message: 'Mock distribution failure' })
    else response.destroy()
  }))
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(port, '127.0.0.1', resolve)
  })
  origin = `http://127.0.0.1:${server.address().port}`
  if (developer) {
    await new Promise((resolve, reject) => {
      developer.once('error', reject)
      developer.listen(0, '127.0.0.1', resolve)
    })
    developerPort = developer.address().port
  }
  return {
    origin,
    developerOrigin: developerPort ? `https://localhost:${developerPort}` : undefined,
    /** Ends the local HTTP server and frees its in-memory fixture state. */
    async close() {
      await Promise.all([server, developer].filter(Boolean).map(entry =>
        new Promise((resolve, reject) => entry.close(error => error ? reject(error) : resolve()))))
    },
  }
}

/** Starts the demo service using CLI-local paths and the selected scenario. */
async function main() {
  const { values } = parseArgs({ options: {
    'native-package': { type: 'string' }, 'web-assets': { type: 'string' },
    port: { type: 'string', default: '5129' }, mode: { type: 'string', default: 'online' },
    'app-id': { type: 'string' }, 'entry-path': { type: 'string' }, 'bridge-catalog': { type: 'boolean' },
    'bridge-platform': { type: 'string' },
    'developer-key': { type: 'string' }, 'developer-cert': { type: 'string' },
  } })
  if (!values['native-package'] || !values['web-assets']) throw new Error('Provide --native-package and --web-assets')
  const key = values['developer-key']
  const cert = values['developer-cert']
  if ((key || cert) && (!values['bridge-catalog'] || !key || !cert)) {
    throw new Error('Developer TLS requires the catalog fixture and both TLS files')
  }
  const developerTls = key ? { key: await readFile(key), cert: await readFile(cert) } : undefined
  const server = await startMockDist({
    nativePackage: values['native-package'], webAssets: values['web-assets'], port: Number(values.port), mode: values.mode,
    appId: values['app-id'], entryPath: values['entry-path'], bridgeCatalog: values['bridge-catalog'],
    bridgePlatform: values['bridge-platform'], developerTls,
  })
  console.log(server.developerOrigin ? JSON.stringify({ origin: server.origin, developerOrigin: server.developerOrigin }) : server.origin)
}

if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  await main()
}
