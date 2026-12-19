import { createWebLauncher, type LaunchApp, type LaunchContainer, type LaunchPorts, type WebLaunchSdk } from './launch.js'
import { BRIDGE_EVENTS } from './bridgeEvents.js'
import { withConsentUi } from './consent.js'

export type { HostConsentDecision, HostConsentPrompt } from './consent.js'
export { createNativeAppBinder, showNativeAccount } from './nativeAccount.js'
export type { NativeAccountPresenter, NativeAccountSdk, NativeAppSdk, NativeLoginProof } from './nativeAccount.js'

/** Browser WASM methods used by the dimina bridge. */
export interface HostBridge {
  compiledBridgeModules?(): readonly string[]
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

const KNOWN_EVENTS: ReadonlySet<string> = new Set(BRIDGE_EVENTS)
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
    errMsg: `${event}:fail ticket mismatch`, errCode: 1302, code: 1302, error_key: 'error.tenant.access_denied',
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

/** Returns dimina's teardown callback before attaching the WASM subscription. */
function subscribe(sdk: HostBridge, module: string, context: Required<LaunchContext>, call: ExtCall): () => void {
  let active = true
  let release: (() => void) | undefined
  queueMicrotask(() => {
    if (!active) return
    try {
      const handle = sdk.bridgeSubscribe(module, context.ticket, json => {
        if (active) call.success?.(JSON.parse(json))
      }, context.appId)
      const cleanup = () => {
        try {
          handle.cancel()
        } finally {
          handle.free()
        }
      }
      // The host callback may have closed the container while the SDK attached the stream.
      if (active) release = cleanup
      else cleanup()
    } catch (error) {
      if (active) call.fail?.(bridgeFailure(`${module}.onEvent`, error))
    }
  })
  return () => {
    active = false
    const cleanup = release
    release = undefined
    cleanup?.()
  }
}

/** Installs the platform API and extension module handlers before any app opens. */
export function createBridgeRegistration(
  sdk: HostBridge,
  launchFor: (app: BridgeApp) => string | undefined,
): Required<DiminaBridgeOptions> {
  // dimina invokes module handlers synchronously and owns callback conversion and teardown.
  // Capture the actual invoking MiniApp only while that dispatch is on the stack.
  let caller: (LaunchContext & { module: string }) | undefined
  const apis: NonNullable<DiminaBridgeOptions['apis']> = {}
  const extModules: NonNullable<DiminaBridgeOptions['extModules']> = {}
  const compiled = new Set(sdk.compiledBridgeModules?.() ?? ['MPUpdate'])

  /** Binds one dimina API entry to the qualified event and trusted MiniApp. */
  function route(module: string, event: string, stream: boolean) {
    return function (this: BridgeApp, value?: unknown) {
      const args = fields(value)
      const previous = caller
      caller = { appId: this.appId, ticket: launchFor(this), module }
      try {
        const { data, success, fail, complete, evtId } = args
        this._handleExtCall(event, { module: stream ? undefined : module, data, success, fail, complete, evtId })
      } finally {
        caller = previous
      }
    }
  }

  /** Delivers one handler call using only catalog names in local diagnostics. */
  function dispatch(module: string, call: ExtCall) {
    const context = caller
    const stream = call.event === 'onEvent'
    const name = stream ? `${module}.onEvent` : call.event
    const label = KNOWN_EVENTS.has(name) ? name : 'MPBridge.unknown'
    const data = call.data ?? {}
    const { ticket: suppliedTicket, rid } = fields(fields(data).__mp)
    if (!context?.ticket || context.module !== module ||
        (typeof suppliedTicket === 'string' && suppliedTicket !== context.ticket)) {
      call.fail?.(ticketMismatch(label, rid))
      return
    }
    if (stream) return subscribe(sdk, module, { appId: context.appId, ticket: context.ticket }, call)
    try {
      void sdk.bridgeInvoke(module, call.event, JSON.stringify(data), context.appId)
        .then(json => JSON.parse(json))
        .then(call.success, error => call.fail?.(bridgeFailure(label, error)))
        .catch(() => { console.debug('dimina bridge callback failed') })
    } catch (error) {
      call.fail?.(bridgeFailure(label, error))
    }
  }

  for (const event of BRIDGE_EVENTS) {
    const module = event.slice(0, event.indexOf('.'))
    if (module === 'MPP2P' || !compiled.has(module)) continue
    extModules[module] ??= call => dispatch(module, call)
    const stream = event.endsWith('.onEvent')
    const name = stream ? `${module}_onEvent` : event
    apis[name] = route(module, name, stream)
  }

  return { apis, extModules }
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

export { LaunchRefused } from './launch.js'
export type { LaunchApp, LaunchContainer, LaunchRefusalDetails, WebLaunchPlan, WebLaunchSdk } from './launch.js'

/** Loads the generated Web SDK before handing registered APIs to dimina. */
export async function createHostWeb<Sdk extends HostBridge, Config, Ports, Options, Container>(
  options: WebHostOptions<Sdk, Config, Ports, Options, Container>,
): Promise<{ sdk: Sdk, container: Container }> {
  const wasm = await options.loadWasm()
  await wasm.default()
  const sdk = await wasm.MpSdk.create(options.config, withConsentUi(options.ports))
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
