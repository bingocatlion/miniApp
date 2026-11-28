import { createWebLauncher, type LaunchApp, type LaunchContainer, type LaunchPorts, type WebLaunchSdk } from './launch.js'
import { BRIDGE_EVENTS } from './bridgeEvents.js'

/** Browser WASM methods used by the dimina bridge. */
export interface HostBridge {
  bridgeInvoke(module: string, event: string, dataJson: string, appId: string): Promise<string>
  bridgeSubscribe(module: string, ticket: string, callback: (eventJson: string) => void, appId: string): HostSubscription
  shutdown(): Promise<void>
}

/** A callback handle owned by one dimina subscription. */
export interface HostSubscription {
  cancel(): void
  free(): void
}

/** The subset of the dimina MiniApp API used to preserve callback and teardown behavior. */
export interface BridgeApp {
  readonly appId: string
  readonly appInfo: { query?: Readonly<Record<string, string>> }
  _handleExtCall(name: string, params?: BridgeArgs): void
}

interface BridgeArgs {
  module?: string
  data?: unknown
  success?: unknown
  fail?: unknown
  complete?: unknown
  evtId?: unknown
}

export interface ExtCall {
  event: string
  data?: unknown
  success?: (value: unknown) => void
  fail?: (error: { errMsg: string }) => void
}

export interface DiminaBridgeOptions {
  apis?: Record<string, (this: BridgeApp, args?: unknown) => void>
  extModules?: Record<string, (call: ExtCall) => (() => void) | void>
}

const UPDATE = 'MPUpdate'
const UPDATE_EVENTS = BRIDGE_EVENTS.filter(event => event.startsWith('MPUpdate.') && event !== 'MPUpdate.onEvent')
const UPDATE_STREAM = 'MPUpdate_onEvent'
const UUID_V7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i

interface LaunchContext {
  appId: string
  ticket?: string
}

/** Reads a serialized object without treating arrays or primitives as envelopes. */
function fields(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? value as Record<string, unknown> : {}
}

/** Builds the ticket failure for a dimina call outside its host-bound launch. */
function ticketMismatch(event: string, requestId: unknown) {
  return {
    errMsg: `${event}:fail ticket mismatch`, code: 1302, error_key: 'error.tenant.access_denied',
    request_id: typeof requestId === 'string' && UUID_V7.test(requestId) ? requestId.toLowerCase() : null,
    retryable: false, details: { reason: 'ticket_mismatch' },
  }
}

/** Passes the core's structured bridge failure through dimina's fail callback. */
function bridgeFailure(event: string, cause: unknown) {
  const result = fields(cause)
  if (typeof result.errMsg === 'string' && typeof result.code === 'number') {
    return { ...result, errMsg: result.errMsg, code: result.code }
  }
  return { errMsg: `${event}:fail bridge unavailable`, code: typeof result.code === 'number' ? result.code : 1000 }
}

/** Gives dimina ownership of a Rust callback until off or container destruction. */
function subscribe(sdk: HostBridge, context: Required<LaunchContext>, call: ExtCall): (() => void) | void {
  let active = true
  try {
    const handle = sdk.bridgeSubscribe(UPDATE, context.ticket, json => {
      if (active) call.success?.(JSON.parse(json))
    }, context.appId)
    return () => {
      if (!active) return
      active = false
      handle.cancel()
      handle.free()
    }
  } catch (error) {
    call.fail?.(bridgeFailure('MPUpdate.onEvent', error))
  }
}

/** Installs the platform API and extension module handlers before any app opens. */
export function createBridgeRegistration(
  sdk: HostBridge,
  launchFor: (app: BridgeApp) => string | undefined,
): Required<DiminaBridgeOptions> {
  // dimina invokes module handlers synchronously and owns callback conversion and teardown.
  // Capture the actual invoking MiniApp only while that dispatch is on the stack.
  let caller: LaunchContext | undefined
  const apis: NonNullable<DiminaBridgeOptions['apis']> = {}

  /** Binds one dimina API entry to the qualified event and trusted MiniApp. */
  function route(event: string, stream: boolean) {
    return function (this: BridgeApp, value?: unknown) {
      const args = fields(value)
      const previous = caller
      caller = { appId: this.appId, ticket: launchFor(this) }
      try {
        const { data, success, fail, complete, evtId } = args
        this._handleExtCall(event, { module: stream ? undefined : UPDATE, data, success, fail, complete, evtId })
      } finally {
        caller = previous
      }
    }
  }

  for (const event of UPDATE_EVENTS) apis[event] = route(event, false)
  apis[UPDATE_STREAM] = route(UPDATE_STREAM, true)

  return {
    apis,
    extModules: {
      [UPDATE](call) {
        const context = caller
        const data = call.data ?? {}
        const { ticket: suppliedTicket, rid } = fields(fields(data).__mp)
        if (!context?.ticket) {
          call.fail?.(ticketMismatch(call.event, rid))
          return
        }
        const ticket = context.ticket
        if (call.event === 'onEvent') return subscribe(sdk, { appId: context.appId, ticket }, call)
        if (typeof suppliedTicket === 'string' && suppliedTicket !== ticket) {
          call.fail?.(ticketMismatch(call.event, rid))
          return
        }
        try {
          void sdk.bridgeInvoke(UPDATE, call.event, JSON.stringify(data), context.appId)
            .then(json => JSON.parse(json))
            .then(call.success, error => call.fail?.(bridgeFailure(call.event, error)))
            .catch(() => { console.debug('dimina bridge callback failed') })
        } catch (error) {
          call.fail?.(bridgeFailure(call.event, error))
        }
      },
    },
  }
}

export interface WebHostOptions<Sdk extends HostBridge, Config, Ports, Options, Container> {
  loadWasm: () => Promise<{
    default: () => Promise<unknown>
    MpSdk: { create(config: Config, ports: Ports): Promise<Sdk> }
  }>
  config: Config
  ports: Ports
  containerOptions: Options & DiminaBridgeOptions
  createContainer: (options: Options & Required<DiminaBridgeOptions>) => Container
  launchFor: (app: BridgeApp) => string | undefined
}

export type { LaunchApp, LaunchContainer, WebLaunchPlan, WebLaunchSdk } from './launch.js'

/** Loads the generated Web SDK before handing registered APIs to dimina. */
export async function createHostWeb<Sdk extends HostBridge, Config, Ports, Options, Container>(
  options: WebHostOptions<Sdk, Config, Ports, Options, Container>,
): Promise<{ sdk: Sdk, container: Container }> {
  const wasm = await options.loadWasm()
  await wasm.default()
  const sdk = await wasm.MpSdk.create(options.config, options.ports)
  try {
    const bridge = createBridgeRegistration(sdk, options.launchFor)
    const container = options.createContainer({
      ...options.containerOptions,
      apis: { ...options.containerOptions.apis, ...bridge.apis },
      extModules: { ...options.containerOptions.extModules, ...bridge.extModules },
    })
    return { sdk, container }
  } catch (error) {
    await sdk.shutdown()
    throw error
  }
}

/** Creates a dimina host with platform-controlled launch and ticket lifetime. */
export async function createMiniProgramWebHost<
  Sdk extends WebLaunchSdk, Config, Ports, Options, App extends LaunchApp, Container extends LaunchContainer<App>,
>(options: Omit<WebHostOptions<Sdk, Config, Ports, Options, Container>, 'launchFor'> & LaunchPorts) {
  const launcher = createWebLauncher<App>(options)
  const host = await createHostWeb({
    ...options,
    // dimina's default address bar and share link include the launch query.
    containerOptions: { ...options.containerOptions, urlSync: false as const },
    launchFor: launcher.launchFor,
  })
  return {
    ...host,
    /** Preflights and starts one mini-program on this container. */
    startMiniProgram(appId: string, entry?: string) {
      return launcher.queue(host.sdk, host.container, appId, entry)
    },
  }
}
