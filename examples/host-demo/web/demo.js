import { createContainer } from '/dimina/index.js'
import { createMiniProgramWebHost } from '/host-sdk/index.js'
import { createImPanel } from '/im.js'

const start = document.getElementById('start')
const close = document.getElementById('close')
const status = document.getElementById('status')
let host
let app
const im = createImPanel()
const configuration = fetch('/demo-config.json').then(response => {
  if (!response.ok) throw new Error('Demo configuration unavailable')
  return response.json()
})

/** Starts the platform SDK with a demo device signing key from this browser. */
async function createHost() {
  const { appId, wireAppRef, ...config } = await configuration
  const { publicKey, privateKey } = await crypto.subtle.generateKey('Ed25519', false, ['sign', 'verify'])
  const runtime = await createMiniProgramWebHost({
    loadWasm: () => import('/wasm/mp_sdk_wasm.js'),
    config: {
      ...config, baseUrl: location.origin, deviceId: crypto.randomUUID(),
      im: wireAppRef ? { wireAppRef, noisePrivateKey: crypto.getRandomValues(new Uint8Array(32)) } : undefined,
    },
    ports: {
      devicePublicKey: new Uint8Array(await crypto.subtle.exportKey('raw', publicKey)),
      async signDevice(message) { return new Uint8Array(await crypto.subtle.sign('Ed25519', privateKey, message)) },
    },
    createContainer,
    containerOptions: {
      mount: document.getElementById('mount'), pageFrameUrl: new URL('/page-frame.html', location.href).href,
    },
  })
  return { appId, runtime }
}

/** Opens the app selected by the configured distribution environment. */
async function launch() {
  start.disabled = true
  status.textContent = '正在启动'
  try {
    host ??= await createHost()
    app = await host.runtime.startMiniProgram(host.appId)
    im.start(host.runtime.sdk, app)
    status.textContent = '小程序已启动'
    close.disabled = false
  } catch (error) {
    status.textContent = error?.code === 9018 ? '小程序当前无法启动（9018）' : '小程序启动失败'
    start.disabled = false
  }
}

/** Destroys the active app and ends its launch ticket. */
async function stop() {
  close.disabled = true
  try {
    await im.pause()
    await host.runtime.container.application.destroyRootView(app)
    im.stop()
    app = undefined
    status.textContent = '小程序已关闭'
    start.disabled = false
  } catch {
    im.resume()
    status.textContent = '小程序关闭失败'
    close.disabled = false
  }
}

start.addEventListener('click', launch)
close.addEventListener('click', stop)

configuration.then(({ wireAppRef }) => im.show(Boolean(wireAppRef)), () => {})
