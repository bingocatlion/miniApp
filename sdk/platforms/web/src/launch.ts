import type { BridgeApp, HostBridge } from './index.js'

export interface WebLaunchPlan {
  allowed: boolean
  app_id?: string
  reason: string | null
  action: string | null
  ticket: string | null
  manifest_url: string | null
  entry_path: string | null
  from_cache?: boolean
  version_code?: number
}

export interface WebLaunchSdk extends HostBridge {
  prepareLaunch(appId: string): Promise<WebLaunchPlan>
  verifyLaunchTicket(ticket: string, appId: string): void
  closeLaunchTicket(ticket: string, appId: string): void
}

export interface LaunchApp extends BridgeApp {
  readonly _destroyed: boolean
  readonly _extSubscriptions: Map<string, (() => void) | null>
}

export interface LaunchContainer<App extends LaunchApp> {
  openApp(options: { appId: string; path: string; resourceBaseUrl: string; destroy: boolean }): Promise<App>
  application: { destroyRootView(app: App): Promise<void> }
}

export interface LaunchPorts {
  fetchManifest?: typeof fetch
  manifestStorage?: Pick<Storage, 'removeItem'> & Partial<Pick<Storage, 'getItem' | 'setItem'>>
}

interface Launch<App> {
  ticket: string
  owner?: BridgeApp
  view?: App
}

// dimina invokes every registered disposer when destroying the MiniApp instance.
const LAUNCH_DISPOSER = '@mp/host-web:launch'

/** Returns a redacted host launch error. */
function launchError(code: number, message: string) {
  return Object.assign(new Error(message), { code })
}

export interface LaunchRefusalDetails {
  reason: string | null
  action: string | null
}

/** Platform refusal delivered to the Web host's start caller. */
export class LaunchRefused extends Error {
  readonly name = 'LaunchRefused'
  readonly code = 9018
  readonly error_key = 'sdk.launch_refused'

  constructor(readonly details: LaunchRefusalDetails) {
    super('mini-program launch refused')
  }
}

/** Checks a platform URL before it is used by a browser fetch or the container. */
function webUrl(value: string, base?: string): URL {
  const url = new URL(value, base)
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.hash) {
    throw launchError(9001, 'invalid launch URL')
  }
  return url
}

/** Fetches a fresh Web manifest with the protocol's two query parameters. */
async function manifestBase(fetchManifest: typeof fetch, value: string, appId: string): Promise<{ base: string; versionCode?: number }> {
  try {
    const url = webUrl(value)
    if (Array.from(url.searchParams).length !== 2 || !url.searchParams.get('mt') || !url.searchParams.get('lang')) {
      throw new Error('invalid manifest query')
    }
    const response = await fetchManifest(url.href, {
      cache: 'no-store', credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer',
    })
    if (!response.ok) throw new Error('manifest request failed')
    const receipt = await response.json()
    if (receipt?.code !== 0 || receipt.data?.appId !== appId ||
        typeof receipt.data.webBaseUrl !== 'string' || !receipt.data.webBaseUrl.trim()) {
      throw new Error('invalid Web manifest')
    }
    return { base: webUrl(receipt.data.webBaseUrl, url.href).href, versionCode: receipt.data.versionCode }
  } catch {
    throw launchError(9001, 'could not load the Web manifest')
  }
}

/** Keeps a verified resource address for the same distribution origin, application and release. */
async function resourceBase(ports: LaunchPorts, plan: WebLaunchPlan, appId: string, manifestUrl: string): Promise<string> {
  const origin = webUrl(manifestUrl).origin
  const key = `dimina:manifest:${appId}`
  if (plan.from_cache) {
    try {
      const storage = ports.manifestStorage ?? globalThis.localStorage
      const saved = JSON.parse(storage?.getItem?.(key) ?? 'null')
      if (saved?.origin === origin && saved.versionCode === plan.version_code && typeof saved.base === 'string') {
        return webUrl(saved.base).href
      }
    } catch {
      console.debug('Web manifest cache unavailable')
    }
    throw launchError(9001, 'no cached Web manifest for this launch')
  }
  const { base, versionCode } = await manifestBase(ports.fetchManifest ?? globalThis.fetch, manifestUrl, appId)
  if (versionCode === undefined || versionCode === plan.version_code) {
    try {
      const storage = ports.manifestStorage ?? globalThis.localStorage
      storage?.setItem?.(key, JSON.stringify({ origin, base, versionCode: plan.version_code }))
    } catch {
      console.debug('Web manifest cache unavailable')
    }
  }
  return base
}

/** Clears the persistent address and any earlier session-scoped record. */
function clearManifest(ports: LaunchPorts, appId: string): void {
  const key = `dimina:manifest:${appId}`
  try {
    const storage = ports.manifestStorage ?? globalThis.localStorage
    storage?.removeItem(key)
  } catch {
    console.debug('Web manifest cache unavailable')
  }
  if (ports.manifestStorage) return
  try {
    globalThis.sessionStorage?.removeItem(key)
  } catch {
    console.debug('Web manifest session cache unavailable')
  }
}

/** Injects the authoritative Web launch identifiers while preserving entry parameters. */
function launchPath(entry: string, appId: string, ticket: string): string {
  const queryStart = entry.indexOf('?')
  const page = queryStart < 0 ? entry : entry.slice(0, queryStart)
  if (!page || /[\\:#%\s\x00-\x1f\x7f]/.test(page) || page.split('/').some(part => !part || part === '.' || part === '..')) {
    throw launchError(1001, 'invalid mini-program entry path')
  }
  const params = new URLSearchParams(queryStart < 0 ? '' : entry.slice(queryStart + 1))
  params.set('__mpt', ticket)
  params.set('__mpa', appId)
  return `${page}?${params}`
}

/** Resolves and retires launches scoped to one installed dimina container. */
export function createWebLauncher<App extends LaunchApp>(ports: LaunchPorts) {
  const launches = new Map<string, Launch<App>>()
  const aliases = new Map<string, string>()
  let pending: Promise<unknown> = Promise.resolve()

  /** Finds the host-issued ticket even if the first bridge call arrives during openApp. */
  function launchFor(app: BridgeApp): string | undefined {
    const launch = launches.get(app.appId)
    if (!launch || launch.ticket !== app.appInfo.query?.__mpt || (launch.owner && launch.owner !== app)) return
    launch.owner = app
    return launch.ticket
  }

  /** Revokes one specific ticket without touching a newer view of the same application. */
  function retire(sdk: WebLaunchSdk, appId: string, launch: Launch<App>): void {
    if (launches.get(appId) !== launch) return
    launches.delete(appId)
    closeTicket(sdk, appId, launch.ticket)
  }

  /** Releases the receipt after a failed launch or an already destroyed container. */
  function closeTicket(sdk: WebLaunchSdk, appId: string, ticket: string): void {
    try {
      sdk.closeLaunchTicket(ticket, appId)
    } catch {
      console.debug('Web launch ticket cleanup finished without an active receipt')
    }
  }

  /** Checks the launch plan, fetches the Web assets base, and opens the verified app. */
  async function start(
    sdk: WebLaunchSdk, container: LaunchContainer<App>, selector: string, entry?: string,
  ): Promise<App> {
    const plan = await sdk.prepareLaunch(selector)
    if (!plan.allowed) {
      if (plan.action === 'uninstall') {
        clearManifest(ports, plan.app_id ?? aliases.get(selector) ?? selector)
      }
      throw new LaunchRefused({ reason: plan.reason, action: plan.action })
    }

    const { app_id: appId, ticket } = plan
    if (!appId || !ticket) throw launchError(9001, 'incomplete launch receipt')
    sdk.verifyLaunchTicket(ticket, appId)
    const prior = launches.get(appId)
    const launch = prior?.ticket === ticket ? prior : { ticket }
    try {
      if (!plan.manifest_url || !plan.entry_path) throw launchError(9001, 'incomplete launch receipt')
      const path = launchPath(entry ?? plan.entry_path, appId, ticket)
      const resourceBaseUrl = await resourceBase(ports, plan, appId, plan.manifest_url)
      sdk.verifyLaunchTicket(ticket, appId)
      if (prior && prior !== launch) {
        if (prior.view) await container.application.destroyRootView(prior.view)
        retire(sdk, appId, prior)
      }
      launches.set(appId, launch)
      const app = await container.openApp({ appId, path, resourceBaseUrl, destroy: true }).catch(() => {
        throw launchError(9001, 'could not open the Web container')
      })
      if (app.appId !== appId || app._destroyed || launchFor(app) !== ticket) {
        throw launchError(1302, 'container did not load the launch ticket')
      }
      launch.view = app
      app._extSubscriptions.set(LAUNCH_DISPOSER, () => retire(sdk, appId, launch))
      if (selector !== appId) aliases.set(selector, appId)
      return app
    } catch (error) {
      if (launch !== prior) {
        if (launches.get(appId) === launch) retire(sdk, appId, launch)
        else closeTicket(sdk, appId, ticket)
      }
      throw error
    }
  }

  return {
    launchFor,
    /** Sequences launches so dimina's same-app cache cannot reuse a stale path. */
    queue(sdk: WebLaunchSdk, container: LaunchContainer<App>, appId: string, entry?: string) {
      const result = pending.then(() => start(sdk, container, appId, entry))
      pending = result.catch(() => {})
      return result
    },
  }
}
