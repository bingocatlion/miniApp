import { fromWire, toWire } from './case.js'
import { promisify, type Callbacks } from './compat.js'
import { MpError, MpErrorCode } from './errors.js'

type Fields = Record<string, unknown>
const BRIDGE_VERSION = 1

declare const crypto: { getRandomValues?(bytes: Uint8Array): Uint8Array } | undefined

/** The Dimina APIs needed for a bridge tied to one mini-program launch. */
export interface WxBridge {
  getLaunchOptionsSync?(): { query?: { __mpt?: unknown } }
  getAccountInfoSync?(): { miniProgram?: { appId?: unknown } }
  extBridge?(options: {
    module: string
    event: string
    data: Fields
    success(value: unknown): void
    fail(cause: unknown): void
  }): unknown
}

interface Launch {
  appId: string
  ticket: string
}

interface NegotiatedBridge {
  launch: Launch
  version: number
  hello: Fields
}

/** Sends requests through the extension bridge for one launch ticket. */
export class MiniProgramBridge {
  private connection?: Promise<NegotiatedBridge>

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

  /** Shares one in-flight or completed handshake for the lifetime of this launch. */
  private connect(): Promise<NegotiatedBridge> {
    this.connection ??= this.negotiate().catch(cause => { throw MpError.from(cause) })
    return this.connection
  }

  /** Reads the Dimina launch context and selects a version supported by both sides. */
  private async negotiate(): Promise<NegotiatedBridge> {
    const ticket = this.wx.getLaunchOptionsSync?.()?.query?.__mpt
    if (typeof ticket !== 'string' || !ticket) throw unavailable('MPAuth.__hello')
    const appId = this.wx.getAccountInfoSync?.()?.miniProgram?.appId
    if (typeof appId !== 'string' || !appId) throw unavailable('MPAuth.__hello')
    const launch = { appId, ticket }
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
    if (!endpoint) throw unavailable(qualified)
    const data = {
      ...toWire(qualified, fields),
      __mp: { v: version, appId: launch.appId, ticket: launch.ticket, rid: requestId() },
    }
    const reply = await new Promise<unknown>((success, fail) => endpoint.call(this.wx, {
      module, event: qualified, data, success, fail,
    }))
    if (reply === null || typeof reply !== 'object' || Array.isArray(reply)) {
      throw new MpError({ code: 1000, errMsg: `${qualified}:fail invalid response`, error_key: 'error.general', retryable: false })
    }
    return fromWire(qualified, reply as Fields)
  }
}

/** Builds the local error used when the platform host or its launch context is absent. */
function unavailable(event: string): MpError {
  return new MpError({
    code: MpErrorCode.SurfaceDisabled, errMsg: `${event}:fail surface disabled`,
    error_key: 'sdk.surface_disabled', retryable: false,
  })
}

/** Generates the non-secret UUIDv7 correlation ID used by the bridge. */
function requestId(): string {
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
