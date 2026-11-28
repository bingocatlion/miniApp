import { createContainer } from '/dimina/index.js'
import { createMiniProgramWebHost } from '/host-sdk/index.js'

const start = document.getElementById('start')
const close = document.getElementById('close')
const status = document.getElementById('status')
let host
let app

/** Starts the platform SDK with a demo device signing key from this browser. */
async function createHost() {
  const response = await fetch('/demo-config.json')
  if (!response.ok) throw new Error('Demo configuration unavailable')
  const config = await response.json()
  const { publicKey, privateKey } = await crypto.subtle.generateKey('Ed25519', false, ['sign', 'verify'])
  return createMiniProgramWebHost({
    loadWasm: () => import('/wasm/mp_sdk_wasm.js'),
    config: { ...config, baseUrl: location.origin },
    ports: {
      devicePublicKey: new Uint8Array(await crypto.subtle.exportKey('raw', publicKey)),
      async signDevice(message) { return new Uint8Array(await crypto.subtle.sign('Ed25519', privateKey, message)) },
    },
    createContainer,
    containerOptions: {
      mount: document.getElementById('mount'), pageFrameUrl: new URL('/page-frame.html', location.href).href,
    },
  })
}

/** Opens the app selected by the distribution fixture. */
async function launch() {
  start.disabled = true
  status.textContent = '正在启动'
  try {
    host ??= await createHost()
    app = await host.startMiniProgram('demo_app')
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
    await host.container.application.destroyRootView(app)
    app = undefined
    status.textContent = '小程序已关闭'
    start.disabled = false
  } catch {
    status.textContent = '小程序关闭失败'
    close.disabled = false
  }
}

start.addEventListener('click', launch)
close.addEventListener('click', stop)
