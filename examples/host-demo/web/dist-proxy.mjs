import { createServer, request as requestHttp } from 'node:http'
import { request as requestHttps } from 'node:https'
import { serveSiteAsset } from '../site-assets.mjs'

const DIST_POST = new Set([
  '/v1/dist/device:register', '/v1/dist/launch:check', '/v1/dist/manifest-token:rotate',
  '/v1/dist/events',
])
const DIST_MANIFEST = /^\/v1\/dist\/apps\/[A-Za-z0-9_-]+\/manifest$/
const AUTH_POST = new Set([
  '/oauth2/device:challenge', '/oauth2/device:session', '/oauth2/authorize', '/oauth2/token',
  '/oauth2/im:credentials',
])
const REQUEST_HEADERS = [
  'accept-language', 'content-length', 'content-type', 'if-none-match', 'x-device-sign',
  'x-device-ts', 'x-dimina-version', 'x-host-key', 'x-host-sign', 'x-host-ts', 'x-request-id',
  'x-sdk-version',
]
const AUTH_HEADERS = [
  ...REQUEST_HEADERS, 'authorization', 'x-device-session', 'x-wire2-device-key', 'x-wire2-device-proof',
]
const RESPONSE_HEADERS = [
  'cache-control', 'content-encoding', 'content-length', 'content-type', 'etag', 'retry-after',
]

/** Copies only the headers consumed by the signed distribution protocol. */
function selectHeaders(headers, names) {
  return Object.fromEntries(names.filter(name => headers[name] !== undefined).map(name => [name, headers[name]]))
}

/** Finishes a failed demo request without including upstream details or credentials. */
function fail(response, status) {
  if (response.destroyed) return
  if (response.headersSent) return response.destroy()
  response.writeHead(status, { 'cache-control': 'no-store' })
  response.end()
}

/** Streams an unchanged request target and body to the configured distribution origin. */
function forward(request, response, origin, { headers = REQUEST_HEADERS, cacheControl } = {}) {
  const send = origin.protocol === 'https:' ? requestHttps : requestHttp
  const upstream = send(origin, {
    method: request.method, path: request.url, headers: selectHeaders(request.headers, headers),
  }, reply => {
    reply.once('error', () => fail(response, 502))
    const responseHeaders = selectHeaders(reply.headers, RESPONSE_HEADERS)
    if (cacheControl) responseHeaders['cache-control'] = cacheControl
    response.writeHead(reply.statusCode, responseHeaders)
    reply.pipe(response)
  })
  upstream.once('error', () => fail(response, 502))
  request.once('aborted', () => upstream.destroy())
  response.once('close', () => upstream.destroy())
  request.pipe(upstream)
}

/** Validates that a configured service is an HTTP origin. */
function serviceOrigin(origin, name) {
  const backend = new URL(origin)
  if (!['http:', 'https:'].includes(backend.protocol) || backend.username || backend.password
      || backend.href !== `${backend.origin}/`) {
    throw new Error(`Provide a ${name} HTTP(S) origin without credentials or a path`)
  }
  return backend
}

/** Hosts the demo with its configured distribution and optional IM authorization routes. */
export async function startDistProxy({ origin, authOrigin, port, site }) {
  const backend = serviceOrigin(origin, 'distribution')
  const auth = authOrigin === undefined ? undefined : serviceOrigin(authOrigin, 'Auth')
  /** Selects a local asset or an exact distribution path without resolving caller-supplied origins. */
  async function handle(request, response) {
    const path = request.url.split('?', 1)[0]
    if (await serveSiteAsset(request, response, site, path)) return
    if (auth && request.method === 'POST' && AUTH_POST.has(path)) {
      return forward(request, response, auth, { headers: AUTH_HEADERS, cacheControl: 'no-store' })
    }
    const allowed = request.method === 'POST' && DIST_POST.has(path)
      || request.method === 'GET' && DIST_MANIFEST.test(path)
    if (!allowed) return fail(response, 404)
    forward(request, response, backend)
  }
  const server = createServer((request, response) => void handle(request, response).catch(() => fail(response, 500)))
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(port, '127.0.0.1', resolve)
  })
  return {
    origin: `http://127.0.0.1:${server.address().port}`,
    /** Ends the loopback demo server. */
    close: () => new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve())),
  }
}
