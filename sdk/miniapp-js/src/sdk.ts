import type { WxBridge } from './bridge.js'
import type { Fields } from './case.js'
import { createAuth, createUser } from './auth.js'
import { createStore } from './store.js'
import { createIm } from './im.js'
import { createFile } from './file.js'
import { createRequest } from './request.js'
import { createP2p } from './p2p.js'
import { createTrack } from './track.js'
import { createMedia } from './media.js'
import { API_MODULES, approvedApi, publicMember, SdkRuntime } from './runtime.js'

/** Creates isolated module instances for an injected mini-program launch. */
function createModules(runtime: SdkRuntime) {
  const auth = createAuth(runtime)
  return {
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
}

/** Creates one SDK for a mini-program using the given platform ports. */
export function createMiniProgramSdk(getWx: () => WxBridge | undefined, getConfig: () => Fields | undefined = () => undefined) {
  const runtime = new SdkRuntime(getWx, getConfig)
  return bindSdk(runtime, createModules(runtime))
}

/** Exposes discovery together with the modules bound to the same runtime. */
export function bindSdk(runtime: SdkRuntime, modules: ReturnType<typeof createModules>) {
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
    ...modules,
  }
  return sdk
}
