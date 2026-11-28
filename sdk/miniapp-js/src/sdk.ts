import { MiniProgramBridge, type WxBridge } from './bridge.js'
import { record, type Fields } from './case.js'
import { surfaceDisabled } from './errors.js'
import { createAuth, createUser } from './auth.js'
import { reportError } from './compat.js'
import { createStore } from './store.js'
import { createIm } from './im.js'
import { createFile } from './file.js'
import { createRequest } from './request.js'
import { createP2p } from './p2p.js'
import { createTrack } from './track.js'
import { createMedia } from './media.js'

const API_MODULES = {
  auth: 'MPAuth', user: 'MPAuth', file: 'MPFile', media: 'MPMedia', store: 'MPStore',
  request: 'MPRequest', im: 'MPIM', p2p: 'MPP2P', track: 'MPUpdate',
} as const

const CAPABILITY_MODULES = {
  file: 'MPFile', media: 'MPMedia', store: 'MPStore', request: 'MPRequest', im: 'MPIM',
  p2p: 'MPP2P', animation: 'MPMedia', e2ee: 'MPIM',
} as const

export type MpModule = typeof API_MODULES[keyof typeof API_MODULES]
export type MpCapability = keyof typeof CAPABILITY_MODULES
export type MpPlatform = 'android' | 'ios' | 'harmony' | 'web' | 'desktop' | 'unknown'

/** The negotiated state for the active mini-program launch. */
export interface MpEnv {
  readonly available: boolean
  readonly bridgeVersion: number
  readonly sdkVersion: string
  readonly platform: MpPlatform
  readonly modules: readonly MpModule[]
  readonly capabilities: readonly MpCapability[]
}

const UNAVAILABLE: MpEnv = Object.freeze({
  available: false, bridgeVersion: 0, sdkVersion: '', platform: 'unknown',
  modules: Object.freeze([]), capabilities: Object.freeze([]),
})

const PLATFORMS: readonly string[] = ['android', 'ios', 'harmony', 'web', 'desktop']
const MODULES: readonly string[] = Object.values(API_MODULES)

/** Owns the one readiness attempt and bridge for a mini-program runtime. */
export class SdkRuntime {
  private environment = UNAVAILABLE
  private bridge?: MiniProgramBridge
  private initializing?: Promise<MpEnv>

  /** Delays reading Dimina globals until the application initializes the SDK. */
  constructor(private readonly getWx: () => WxBridge | undefined, private readonly getConfig: () => Fields | undefined) {}

  /** Returns the current immutable environment snapshot. */
  get env(): MpEnv { return this.environment }

  /** Resolves to an unavailable environment for ordinary or incompatible launches. */
  ready(): Promise<MpEnv> {
    this.initializing ??= this.initialize()
    return this.initializing
  }

  /** Obtains the live bridge or reports a disabled public operation. */
  async requireBridge(module: MpModule, event: string): Promise<MiniProgramBridge> {
    await this.ready()
    if (!this.bridge || !this.environment.modules.includes(module)) throw surfaceDisabled(`${module}.${event}`)
    return this.bridge
  }

  /** Forwards an operation with the public type declared by its facade. */
  async invoke<T = Fields>(module: MpModule, event: string, args: Fields = {}): Promise<T> {
    const bridge = await this.requireBridge(module, event)
    return await bridge.invoke(module, event, args) as T
  }

  /** Starts a public listener and lets it be cancelled before the native watch settles. */
  subscribe(module: MpModule, args: Fields, listener: (payload: Fields) => void): () => void {
    let active = true
    let stop: (() => void) | undefined
    void this.requireBridge(module, 'watch').then(bridge => {
      if (!active) return
      return bridge.watch(module, args, packet => {
        if (!active) return
        if (packet.type === 'event') listener(packet.payload)
        else if (packet.type === 'error') reportError(packet.error)
      })
    }).then(cancel => {
      if (active) stop = cancel
      else cancel?.()
    }).catch(cause => { if (active) reportError(cause) })
    return () => {
      active = false
      stop?.()
      stop = undefined
    }
  }

  /** Validates capability discovery and initializes one bridge. */
  private async initialize(): Promise<MpEnv> {
    try {
      const wx = this.getWx()
      if (!wx) return this.environment
      const bridge = new MiniProgramBridge(wx)
      const hello = await bridge.hello()
      const env = resolveEnvironment(hello, record(this.getConfig()?.ext)?.mpCapabilities)
      if (env.available) this.bridge = bridge
      this.environment = env
    } catch {
      return UNAVAILABLE
    }
    return this.environment
  }
}

/** Creates one SDK for the current mini-program launch. */
export function createMiniProgramSdk(getWx: () => WxBridge | undefined, getConfig: () => Fields | undefined = () => undefined) {
  const runtime = new SdkRuntime(getWx, getConfig)
  const auth = createAuth(runtime)
  const sdk = {
    get env() { return runtime.env },
    /** Initializes the platform environment before app calls. */
    ready: () => runtime.ready(),
    /** Reports whether the launched app can call a known public API. */
    canIUse(api: string): boolean {
      if (!runtime.env.available) return false
      const [namespace, ...path] = api.split('.')
      if (!Object.prototype.hasOwnProperty.call(API_MODULES, namespace)) return false
      const module = API_MODULES[namespace as keyof typeof API_MODULES]
      return runtime.env.modules.includes(module) && publicMember(sdk, [namespace, ...path])
        && approvedApi(runtime.env, namespace, path)
    },
    auth,
    user: createUser(auth),
    store: createStore(runtime),
    im: createIm(runtime),
    file: createFile(runtime),
    request: createRequest(runtime),
    p2p: createP2p(runtime),
    track: createTrack(runtime),
    media: createMedia(runtime),
  }
  return sdk
}

/** Builds app-visible capabilities from the host's compiled modules and reviewed launch policy. */
function resolveEnvironment(hello: Fields, declaration: unknown): MpEnv {
  const { bridgeVersion, sdkVersion, platform } = hello
  const modules = Array.isArray(hello.modules) ? hello.modules.filter((module): module is MpModule =>
    MODULES.includes(module) && (platform !== 'web' || module !== 'MPP2P'),
  ) : []
  if (typeof bridgeVersion !== 'number' || typeof sdkVersion !== 'string' || !modules.includes('MPAuth')) return UNAVAILABLE
  const approved: unknown[] = Array.isArray(hello.capabilities) ? hello.capabilities : []
  const capabilities = (Object.keys(CAPABILITY_MODULES) as MpCapability[]).filter(capability =>
    approved.includes(capability) && modules.includes(CAPABILITY_MODULES[capability])
    && (!Array.isArray(declaration) || declaration.includes(capability)),
  )
  return Object.freeze({
    available: true, bridgeVersion, sdkVersion,
    platform: typeof platform === 'string' && PLATFORMS.includes(platform) ? platform as MpPlatform : 'unknown',
    modules: Object.freeze([...new Set(modules)]), capabilities: Object.freeze(capabilities),
  })
}

/** Checks only exposed own members, including methods on callable namespaces. */
function publicMember(sdk: object, path: readonly string[]): boolean {
  let current: unknown = sdk
  for (const name of path) {
    if ((!current || (typeof current !== 'object' && typeof current !== 'function'))
      || !Object.prototype.hasOwnProperty.call(current, name)) return false
    current = (current as Fields)[name]
  }
  return typeof current === 'function' || record(current) !== undefined
}

/** Applies capability and platform rules to public discovery. */
function approvedApi(env: MpEnv, namespace: string, path: string[]): boolean {
  if (namespace === 'p2p' && env.platform === 'web') return false
  if (namespace === 'media' && env.platform === 'web' && ['compressVideo', 'transcode', 'compose'].includes(path[0])) return false
  if (namespace === 'media' && ['animation', 'sticker'].includes(path[0])) return env.capabilities.includes('animation')
  if (!Object.prototype.hasOwnProperty.call(CAPABILITY_MODULES, namespace)) return true
  return env.capabilities.includes(namespace as MpCapability)
}
