import { randomBytes } from 'node:crypto'
import { realpathSync } from 'node:fs'
import { readFile } from 'node:fs/promises'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { parseArgs } from 'node:util'
import { startMockDist } from '../mock-dist/server.mjs'
import { startDistProxy } from './dist-proxy.mjs'

const hostDist = new URL('../../../sdk/platforms/web/dist/', import.meta.url)
const HOST_KEY_ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'

/** Runs the Web host demo alongside a local distribution service. */
export async function startWebDemo({ nativePackage, webAssets, diminaDist, mittPath, wasmPkg, dist, im, port = 0 }) {
  const site = new Map()
  /** Publishes one known file on the same origin as the demo package and WebAssembly. */
  function mount(path, file, type = 'text/javascript') {
    site.set(path, { file, type })
  }
  mount('/', new URL('./index.html', import.meta.url), 'text/html; charset=utf-8')
  mount('/page-frame.html', new URL('./page-frame.html', import.meta.url), 'text/html; charset=utf-8')
  mount('/demo.js', new URL('./demo.js', import.meta.url))
  mount('/im.js', new URL('./im.js', import.meta.url))
  mount('/demo.css', new URL('./demo.css', import.meta.url), 'text/css')
  for (const name of ['index.js', 'service.js', 'pageFrame.js', 'index.css', 'pageFrame.css']) {
    mount(`/dimina/${name}`, join(diminaDist, name), name.endsWith('.css') ? 'text/css' : 'text/javascript')
  }
  mount('/dimina/mitt.mjs', mittPath)
  for (const name of ['index.js', 'launch.js', 'bridgeEvents.js', 'consent.js', 'nativeAccount.js']) {
    mount(`/host-sdk/${name}`, new URL(name, hostDist))
  }
  mount('/wasm/mp_sdk_wasm.js', join(wasmPkg, 'mp_sdk_wasm.js'))
  mount('/wasm/mp_sdk_wasm_bg.wasm', join(wasmPkg, 'mp_sdk_wasm_bg.wasm'), 'application/wasm')
  const config = dist ?? {
    appId: 'demo_app',
    hostKey: `hk_${Array.from(randomBytes(24), byte => HOST_KEY_ALPHABET[byte & 31]).join('')}`,
    hostSecret: randomBytes(32).toString('base64url'),
  }
  if (![config.appId, config.hostKey, config.hostSecret].every(value => typeof value === 'string' && value.trim())) {
    throw new Error('Provide an app selector and both Host Key fields')
  }
  if (im && (!dist || typeof im.wireAppRef !== 'string' || !im.wireAppRef.trim())) {
    throw new Error('IM requires a configured distribution origin and Wire2 app reference')
  }
  site.set('/demo-config.json', {
    type: 'application/json',
    body: JSON.stringify({
      appId: config.appId, hostKey: config.hostKey, hostSecret: config.hostSecret,
      wireAppRef: im?.wireAppRef.trim(),
      storageRoot: `mp-host-demo-${randomBytes(6).toString('hex')}`,
    }),
  })
  if (dist) return startDistProxy({ origin: dist.origin, authOrigin: im ? (im.authOrigin ?? dist.origin) : undefined, port, site })
  return startMockDist({ nativePackage, webAssets, port, site })
}

/** Loads the operator's built dependencies and starts the loopback demo. */
async function main() {
  const { values } = parseArgs({ options: {
    'native-package': { type: 'string' }, 'web-assets': { type: 'string' },
    'dimina-dist': { type: 'string' }, 'mitt-path': { type: 'string' }, 'wasm-pkg': { type: 'string' },
    'dist-origin': { type: 'string' }, 'host-credentials': { type: 'string' }, 'app-id': { type: 'string' },
    'auth-origin': { type: 'string' }, 'wire-app-ref': { type: 'string' },
    port: { type: 'string', default: '5130' },
  } })
  const messaging = values['wire-app-ref'] !== undefined || values['auth-origin'] !== undefined
  const real = messaging || ['dist-origin', 'host-credentials', 'app-id'].some(name => values[name] !== undefined)
  const required = [
    'dimina-dist', 'mitt-path', 'wasm-pkg',
    ...(real ? ['host-credentials', 'app-id'] : ['native-package', 'web-assets']),
    ...(messaging ? ['wire-app-ref'] : []),
  ]
  const missing = required.filter(name => !values[name])
  if (missing.length) throw new Error(`Provide ${missing.map(name => `--${name}`).join(', ')}`)
  let dist
  if (real) {
    const contents = await readFile(values['host-credentials'], 'utf8')
    let profile
    try {
      profile = JSON.parse(contents)
    } catch {
      throw new Error('The local host profile must contain valid JSON')
    }
    if (!profile || typeof profile !== 'object' || Array.isArray(profile)) {
      throw new Error('The local host profile must be a JSON object')
    }
    const { base_url: baseUrl, host_key: hostKey, host_key_secret: hostSecret } = profile
    const origin = values['dist-origin'] ?? baseUrl
    if (typeof origin !== 'string' || !origin.trim()) {
      throw new Error('Provide base_url in the local host profile or pass --dist-origin')
    }
    dist = { origin, hostKey, hostSecret, appId: values['app-id'] }
  }
  const demo = await startWebDemo({
    nativePackage: values['native-package'], webAssets: values['web-assets'], diminaDist: values['dimina-dist'],
    mittPath: values['mitt-path'], wasmPkg: values['wasm-pkg'], dist, port: Number(values.port),
    im: messaging ? { wireAppRef: values['wire-app-ref'], authOrigin: values['auth-origin'] } : undefined,
  })
  console.log(demo.origin)
}

if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  await main()
}
