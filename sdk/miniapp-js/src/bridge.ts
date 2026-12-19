import { fromWire, record, toWire, type Fields } from './case.js'
import { promisify, type Callbacks } from './compat.js'
import { MpError, MpErrorCode, surfaceDisabled } from './errors.js'
import { ModuleSubscriptions, type BridgeStreamEvent } from './subscriptions.js'

const BRIDGE_VERSION = 1
const IOS_STREAM_SCOPE = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

declare const crypto: { getRandomValues?(bytes: Uint8Array): Uint8Array } | undefined

/** The Dimina APIs needed for a bridge tied to one mini-program launch. */
export interface WxBridge {
  getLaunchOptionsSync?(): { query?: { __mpt?: unknown; __mpa?: unknown; __mpTransport?: unknown; __mpStream?: unknown } }
  getAccountInfoSync?(): { miniProgram?: { appId?: unknown } }
  extBridge?(options: {
    module: string
    event: string
    data: Fields
    success(value: unknown): void
    fail(cause: unknown): void
  }): unknown
  extOnBridge?(options: { module: string; event: 'onEvent' | `onEvent_${string}`; callBack(packet: unknown): void }): unknown
}

export type { BridgeStreamEvent } from './subscriptions.js'

interface Launch {
  appId: string
  ticket: string
  namedRequest: boolean
}

interface NegotiatedBridge {
  launch: Launch
  version: number
  hello: Fields
}

/** Sends requests through the extension bridge for one launch ticket. */
export class MiniProgramBridge {
  private connection?: Promise<NegotiatedBridge>
  private readonly subscriptions = new Map<string, ModuleSubscriptions>()

  /** The shell version is overridable for testing protocol compatibility. */
  constructor(private readonly wx: WxBridge, private readonly shellVersion = BRIDGE_VERSION) {}

  /** Negotiates the host protocol and returns the advertised capabilities. */
  async hello(): Promise<Fields> {
    return (await this.connect()).hello
  }

  /** Sends a qualified event over the wire version negotiated for this launch. */
  invoke(module: string, event: string, fields?: Fields): Promise<Fields>
  invoke(module: string, event: string, fields: Fields, callbacks?: Callbacks<Fields>): Promise<Fields> | void
  invoke(module: string, event: string, fields: Fields = {}, callbacks?: Callbacks<Fields>): Promise<Fields> | void {
    return promisify(async () => {
      const { launch, version } = await this.connect()
      return this.send(launch, version, module, event, fields)
    }, callbacks)
  }

  /** Starts a logical watch and returns its idempotent cancellation function. */
  async watch(module: string, fields: Fields, listener: (event: BridgeStreamEvent) => void): Promise<() => void> {
    const extOnBridge = this.wx.extOnBridge
    if (!extOnBridge) throw surfaceDisabled(`${module}.watch`)
    let stream = this.subscriptions.get(module)
    if (!stream) {
      let event: 'onEvent' | `onEvent_${string}` = 'onEvent'
      const query = this.wx.getLaunchOptionsSync?.()?.query
      if (query?.__mpTransport === 'dimina-ios') {
        const scope = query.__mpStream
        // DiminaKit passes the event name but no launch metadata to extOnBridge.
        if (typeof scope !== 'string' || !IOS_STREAM_SCOPE.test(scope)) throw surfaceDisabled(`${module}.watch`)
        event = `onEvent_${scope}`
      }
      stream = new ModuleSubscriptions(
        module,
        (operation, args) => this.invoke(module, operation, args),
        callBack => extOnBridge.call(this.wx, { module, event, callBack }),
      )
      this.subscriptions.set(module, stream)
    }
    return stream.watch(fields, listener)
  }

  /** Shares one in-flight or completed handshake for the lifetime of this launch. */
  private connect(): Promise<NegotiatedBridge> {
    this.connection ??= this.negotiate().catch(cause => { throw MpError.from(cause) })
    return this.connection
  }

  /** Reads the Dimina launch context and selects a version supported by both sides. */
  private async negotiate(): Promise<NegotiatedBridge> {
    const query = this.wx.getLaunchOptionsSync?.()?.query
    const ticket = query?.__mpt
    if (typeof ticket !== 'string' || !ticket) throw surfaceDisabled('MPAuth.__hello')
    // Dimina Web does not provide this synchronous account API. Its launcher supplies __mpa.
    const appId = query?.__mpa ?? this.wx.getAccountInfoSync?.()?.miniProgram?.appId
    if (typeof appId !== 'string' || !appId) throw surfaceDisabled('MPAuth.__hello')
    const launch = { appId, ticket, namedRequest: query?.__mpTransport === 'dimina-ios' }
    const hello = await this.send(launch, this.shellVersion, 'MPAuth', '__hello', {})
    const { bridgeVersion, minBridgeVersion } = hello
    if (typeof bridgeVersion !== 'number' || !Number.isSafeInteger(bridgeVersion)
      || typeof minBridgeVersion !== 'number' || !Number.isSafeInteger(minBridgeVersion)
      || minBridgeVersion < 1 || minBridgeVersion > bridgeVersion) {
      throw new MpError({ code: 1000, errMsg: 'MPAuth.__hello:fail invalid version', error_key: 'error.general', retryable: false })
    }
    if (this.shellVersion < minBridgeVersion) {
      throw new MpError({
        code: MpErrorCode.BridgeTooOld, errMsg: 'MPAuth.__hello:fail bridge too old',
        error_key: 'sdk.bridge_too_old', retryable: false,
      })
    }
    return { launch, version: Math.min(this.shellVersion, bridgeVersion), hello }
  }

  /** Sends an envelope with trusted launch metadata and converts the response fields. */
  private async send(launch: Launch, version: number, module: string, event: string, fields: Fields): Promise<Fields> {
    const qualified = `${module}.${event}`
    const endpoint = this.wx.extBridge
    if (!endpoint) throw surfaceDisabled(qualified)
    const request = {
      ...toWire(qualified, fields),
      __mp: { v: version, appId: launch.appId, ticket: launch.ticket, rid: requestId() },
    }
    const data = launch.namedRequest ? { request } : request
    // Dimina reads this flag locally. Keep it out of both JSON and structured-clone payloads.
    Object.defineProperty(data, 'isSustain', { value: false })
    const reply = record(await new Promise<unknown>((success, fail) => endpoint.call(this.wx, {
      module, event: qualified, data, success, fail,
    })))
    if (!reply) {
      throw new MpError({ code: 1000, errMsg: `${qualified}:fail invalid response`, error_key: 'error.general', retryable: false })
    }
    return fromWire(qualified, reply)
  }
}

/** Generates a non-secret UUIDv7 identifier for a bridge call or operation. */
export function requestId(): string {
  const bytes = new Uint8Array(16)
  if (typeof crypto !== 'undefined' && crypto?.getRandomValues) {
    crypto.getRandomValues(bytes)
  } else {
    // Native QuickJS hosts may omit Web Crypto. The ID carries no launch authority.
    for (let index = 6; index < bytes.length; index++) bytes[index] = Math.floor(Math.random() * 256)
  }
  let ms = Date.now()
  for (let index = 5; index >= 0; index--) {
    bytes[index] = ms % 256
    ms = Math.floor(ms / 256)
  }
  bytes[6] = (bytes[6] & 0x0f) | 0x70
  bytes[8] = (bytes[8] & 0x3f) | 0x80
  const hex = Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('')
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`
}
