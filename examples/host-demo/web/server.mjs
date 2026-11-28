import { randomBytes } from 'node:crypto'
import { realpathSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'
import { parseArgs } from 'node:util'
import { startMockDist } from '../mock-dist/server.mjs'

const hostDist = new URL('../../../sdk/platforms/web/dist/', import.meta.url)
const HOST_KEY_ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'

/** Runs the Web host demo alongside a local distribution service. */
export async function startWebDemo({ nativePackage, webAssets, diminaDist, mittPath, wasmPkg, port = 0 }) {
  const site = new Map()
  /** Publishes one known file on the same origin as the demo package and WebAssembly. */
  function mount(path, file, type = 'text/javascript') {
    site.set(path, { file, type })
  }
  mount('/', new URL('./index.html', import.meta.url), 'text/html; charset=utf-8')
  mount('/page-frame.html', new URL('./page-frame.html', import.meta.url), 'text/html; charset=utf-8')
  mount('/demo.js', new URL('./demo.js', import.meta.url))
  mount('/demo.css', new URL('./demo.css', import.meta.url), 'text/css')
  for (const name of ['index.js', 'service.js', 'pageFrame.js', 'index.css', 'pageFrame.css']) {
    mount(`/dimina/${name}`, join(diminaDist, name), name.endsWith('.css') ? 'text/css' : 'text/javascript')
  }
  mount('/dimina/mitt.mjs', mittPath)
  for (const name of ['index.js', 'launch.js', 'bridgeEvents.js']) mount(`/host-sdk/${name}`, new URL(name, hostDist))
  mount('/wasm/mp_sdk_wasm.js', join(wasmPkg, 'mp_sdk_wasm.js'))
  mount('/wasm/mp_sdk_wasm_bg.wasm', join(wasmPkg, 'mp_sdk_wasm_bg.wasm'), 'application/wasm')
  site.set('/demo-config.json', {
    type: 'application/json',
    body: JSON.stringify({
      hostKey: `hk_${Array.from(randomBytes(24), byte => HOST_KEY_ALPHABET[byte & 31]).join('')}`,
      hostSecret: randomBytes(32).toString('base64url'),
      storageRoot: `mp-host-demo-${randomBytes(6).toString('hex')}`,
      deviceId: 'web-host-demo',
    }),
  })
  return startMockDist({ nativePackage, webAssets, port, site })
}

/** Loads the operator's built dependencies and starts the loopback demo. */
async function main() {
  const { values } = parseArgs({ options: {
    'native-package': { type: 'string' }, 'web-assets': { type: 'string' },
    'dimina-dist': { type: 'string' }, 'mitt-path': { type: 'string' }, 'wasm-pkg': { type: 'string' },
    port: { type: 'string', default: '5130' },
  } })
  const required = ['native-package', 'web-assets', 'dimina-dist', 'mitt-path', 'wasm-pkg']
  const missing = required.filter(name => !values[name])
  if (missing.length) throw new Error(`Provide ${missing.map(name => `--${name}`).join(', ')}`)
  const demo = await startWebDemo({
    nativePackage: values['native-package'], webAssets: values['web-assets'], diminaDist: values['dimina-dist'],
    mittPath: values['mitt-path'], wasmPkg: values['wasm-pkg'], port: Number(values.port),
  })
  console.log(demo.origin)
}

if (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href) {
  await main()
}
