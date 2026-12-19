import assert from 'node:assert/strict'
import { createHash, createHmac, createPublicKey, hkdfSync, randomBytes, verify } from 'node:crypto'

const hostKey = 'hk_' + 'A'.repeat(24)
const signingKey = Buffer.from(hkdfSync('sha256', 'A'.repeat(43), hostKey, 'mp-host-sign-v1', 32))
const hostUser = 'mphu_' + 'A'.repeat(43)

/** Checks production host signatures before accepting fixture mutations. */
function verifyHost(path, request, raw) {
  assert.equal(request.headers['x-host-key'], hostKey)
  const digest = createHash('sha256').update(raw).digest('hex')
  const input = `POST\n${path}\n\n${request.headers['x-host-ts']}\n${digest}`
  const expected = createHmac('sha256', signingKey).update(input).digest('hex')
  assert.equal(request.headers['x-host-sign'] === expected, true)
}

/** Gives each native catalog run a signed local distribution and account fixture. */
export function createBridgeCatalogFixture(appId, deviceKey, platform = 'android') {
  const deviceSession = 'mpdv_' + randomBytes(32).toString('base64url')
  const challenge = randomBytes(32)
  const accessToken = 'mpat_' + randomBytes(32).toString('base64url')
  const developerToken = 'mpat_' + randomBytes(32).toString('base64url')
  let code
  let codeChallenge
  let codeScope
  let codeUsed = false
  let pendingConsent
  let publicKey
  let challenged = false
  const policy = {
    capabilities: ['file', 'media', 'store', 'request', 'im', 'p2p', 'animation'],
    scopes: ['openid', 'im.session'],
    allowed_domains: { request: [], upload: [], download: [], socket: [] },
  }
  return {
    /** Provides independently issued restricted and older launch receipts to the SDK. */
    acceptsSelector(selector) {
      return selector === 'catalog_restricted' || selector === 'catalog_legacy'
    },
    launchPolicy(selector, receipt, developerPort) {
      const result = { ...receipt, ...policy }
      if (developerPort) result.allowed_domains = { ...policy.allowed_domains, request: [`localhost:${developerPort}`] }
      if (selector === 'catalog_restricted') result.capabilities = []
      if (selector === 'catalog_legacy') {
        delete result.version_code
        delete result.version_name
      }
      return result
    },
    /** Accepts only the approved loopback HTTPS request with its verified bearer. */
    developerRequest(request, response) {
      if (request.method !== 'GET' || request.url !== '/status' ||
          request.headers.authorization !== `Bearer ${developerToken}`) {
        response.writeHead(403).end()
        return
      }
      response.writeHead(200, { 'content-type': 'application/json' }).end(JSON.stringify({ isReady: true }))
    },
    /** Handles only catalog fixture endpoints. Distribution responses stay with mock-dist. */
    post(path, request, raw, body) {
      const auth = request.headers.authorization
      if (path === '/oauth2/authorize') {
        assert.equal(auth === `Device ${deviceSession}`, true)
        assert.equal(body.code_challenge_method, 'S256')
        if (body.client_id === appId) {
          assert.equal(body.scope, 'openid')
          if (body.prompt === 'none') {
            return { data: { status: 'code', code: 'mpac_' + randomBytes(32).toString('base64url'), expires_in: 60 } }
          }
          pendingConsent = randomBytes(16).toString('base64url')
          return { data: {
            status: 'consent_required', consent_ref: pendingConsent,
            consent: { app: { name: 'Catalog fixture' }, scopes: [
              { scope: 'openid', title: 'OpenID', description: 'Identify the signed-in account' },
            ] },
          } }
        }
        assert.equal(body.client_id, `${appId}.sdk`)
        assert.ok(['im.session', 'openid'].includes(body.scope))
        code = 'mpac_' + randomBytes(32).toString('base64url')
        codeChallenge = body.code_challenge
        codeScope = body.scope
        codeUsed = false
        return { data: { status: 'code', code, expires_in: 60 } }
      }
      if (path === '/oauth2/authorize:consent') {
        assert.equal(auth === `Device ${deviceSession}`, true)
        assert.ok(pendingConsent && body.consent_ref === pendingConsent)
        assert.equal(body.decision, 'deny')
        assert.deepEqual(body.granted_scopes, [])
        pendingConsent = undefined
        return { data: { status: 'denied' } }
      }
      if (path === '/oauth2/token') {
        assert.equal(auth === `Device ${deviceSession}`, true)
        assert.equal(body.code === code && !codeUsed, true)
        assert.equal(createHash('sha256').update(body.code_verifier).digest('base64url'), codeChallenge)
        codeUsed = true
        return { wire: {
          access_token: codeScope === 'openid' ? developerToken : accessToken,
          token_type: 'Bearer', scope: codeScope, expires_in: 900,
        } }
      }
      if (path === '/oauth2/im:credentials') {
        assert.ok(publicKey)
        assert.equal(auth === `Bearer ${accessToken}`, true)
        assert.equal(request.headers['x-device-session'] === deviceSession, true)
        const message = Buffer.concat([
          Buffer.from('mp-im:wire2-device-key:v1\0'), createHash('sha256').update(deviceSession).digest(),
          Buffer.from(request.headers['x-wire2-device-key'], 'hex'),
        ])
        assert.ok(verify(null, message, publicKey, Buffer.from(request.headers['x-wire2-device-proof'], 'hex')))
        return { status: 403, wire: { code: 3801, error_key: 'error.im.session', message: 'fixture denial' } }
      }
      verifyHost(path, request, raw)
      switch (path) {
        case '/v1/dist/device:register':
          assert.equal(body.platform, platform)
          publicKey = createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: body.public_key }, format: 'jwk' })
          return undefined
        case '/oauth2/device:challenge':
          assert.equal(body.device_key_ref, deviceKey)
          challenged = true
          return { data: { challenge: challenge.toString('base64url'), expires_in: 60 } }
        case '/oauth2/device:session': {
          assert.ok(challenged && publicKey)
          assert.equal(body.device_key_ref, deviceKey)
          assert.equal(body.challenge, challenge.toString('base64url'))
          assert.equal(body.host_user_token === hostUser, true)
          const proof = Buffer.concat([challenge, Buffer.from('https://127.0.0.1')])
          assert.ok(verify(null, proof, publicKey, Buffer.from(body.signature, 'base64url')))
          challenged = false
          return { data: { device_session: deviceSession, expires_in: 86400, user_ref: 'mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ' } }
        }
        case '/v1/dist/events':
          assert.equal(body.os, platform)
          assert.equal(body.events.length, 1)
          assert.equal(body.events[0].app_id, appId)
          assert.equal(body.events[0].type, 'launch')
          return { data: { accepted: 1, dropped: 0 } }
        default:
          return undefined
      }
    },
  }
}
