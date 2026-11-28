import { SCOPES, type Scope } from './auth.js'
import { record, type Fields } from './case.js'
import { promisify, reportError, type Callbacks } from './compat.js'
import { mp, MpError, MpErrorCode } from './index.js'

type Options = Fields & Callbacks<Fields>
type WxMethod = (this: unknown, ...args: unknown[]) => unknown
type Route = (options: Options, receiver: unknown) => Promise<Fields>

const installed = new WeakSet<object>()

/** Installs the optional wx compatibility methods for one mini-program. */
export function installWxCompat(host: object, sdk = mp): void {
  if (installed.has(host)) return
  const wxHost = host as Fields
  const nativeGetSetting = nativeMethod(wxHost.getSetting)

  /** Maps an authorized profile to the wx response fields. */
  async function profile(name: string): Promise<Fields> {
    const user = await sdk.user.profile()
    return {
      userInfo: { nickName: user.nickname ?? '', avatarUrl: user.avatarUrl ?? '', language: user.locale ?? '' },
      rawData: JSON.stringify(user), signature: '', errMsg: `${name}:ok`,
    }
  }

  /** Combines the host's device permissions with this app's platform scopes. */
  async function settings(options: Options, receiver: unknown): Promise<Fields> {
    const [native, session] = await Promise.all([
      readNativeSettings(nativeGetSetting, options, receiver), sdk.auth.getSession(),
    ])
    const authSetting = { ...record(native.authSetting) }
    for (const scope of session.scopes) authSetting[`scope.mp.${scope}`] = true
    return { ...native, authSetting }
  }

  const routes: Record<string, Route> = {
    /** Issues the platform code and preserves its paired verifier. */
    async login() {
      const { code, codeVerifier } = await sdk.auth.login()
      return { code, codeVerifier, errMsg: 'login:ok' }
    },
    /** Checks the account state of the current mini-program session. */
    async checkSession() {
      if ((await sdk.auth.getSession()).accountState !== 'authenticated') {
        throw new MpError({
          code: MpErrorCode.AccountNotBound, errMsg: 'checkSession:fail session expired',
          error_key: 'sdk.account_not_bound', retryable: false,
        })
      }
      return { errMsg: 'checkSession:ok' }
    },
    /** Returns the consented profile in the legacy wx shape. */
    getUserInfo: () => profile('getUserInfo'),
    /** Returns the consented profile using the profile call's wx status. */
    getUserProfile: () => profile('getUserProfile'),
    /** Forwards only platform scopes to the SDK. */
    async authorize(options) {
      await sdk.auth.authorize({ scope: [platformScope(options.scope)!] })
      return { errMsg: 'authorize:ok' }
    },
    /** Includes device and platform permissions in the same reply. */
    async getSetting(options, receiver) {
      return { ...await settings(options, receiver), errMsg: 'getSetting:ok' }
    },
    /** Opens the platform UI and refreshes the returned settings. */
    async openSetting(options, receiver) {
      await sdk.auth.openAuthorizations()
      return { ...await settings(options, receiver), errMsg: 'openSetting:ok' }
    },
  }

  for (const [name, route] of Object.entries(routes)) {
    const original = nativeMethod(wxHost[name])
    wxHost[name] = replace(name, route, original, sdk)
  }
  installed.add(host)
}

/** Wraps one method while preserving native arguments and callback ownership on fallback. */
function replace(name: string, route: Route, original: WxMethod | undefined, sdk: typeof mp): WxMethod {
  return function (this: unknown, ...args: unknown[]) {
    const options = (record(args[0]) ?? {}) as Options
    const receiver = this
    const nativeScope = name === 'authorize' && platformScope(options.scope) === undefined
    if (nativeScope && original) return original.apply(receiver, args)

    /** Normalizes a platform error without altering native fallback failures. */
    async function invoke(): Promise<Fields> {
      try {
        return await route(options, receiver)
      } catch (cause) {
        throw wxFailure(name, cause)
      }
    }

    const ready = nativeScope ? Promise.resolve(false) : sdk.ready().then(env => env.available)
    const callbackMode = typeof options.success === 'function' || typeof options.fail === 'function' || typeof options.complete === 'function'
    if (callbackMode) {
      void ready.then(available => {
        if (available) promisify(invoke, options)
        else if (original) return original.apply(receiver, args)
        else promisify(() => { throw missingMethod(name) }, options)
      }).catch(reportError)
      return
    }
    return ready.then(available => {
      if (available) return invoke()
      if (original) return original.apply(receiver, args)
      throw missingMethod(name)
    })
  }
}

/** Reads the unmodified native getSetting in callback or Promise-style hosts. */
function readNativeSettings(original: WxMethod | undefined, options: Options, receiver: unknown): Promise<Fields> {
  if (!original) return Promise.resolve({})
  return new Promise((resolve, reject) => {
    const { success: _success, fail: _fail, complete: _complete, ...args } = options
    const reply = original.call(receiver, { ...args, success: (value: unknown) => resolve(record(value) ?? {}), fail: reject })
    void Promise.resolve(reply).then(value => {
      const result = record(value)
      if (result) resolve(result)
    }, reject)
  })
}

/** Converts a wx scope label while leaving ordinary device permission labels to wx. */
function platformScope(scope: unknown): Scope | undefined {
  if (scope === 'scope.userInfo') return 'profile'
  if (typeof scope !== 'string') return undefined
  if (scope.startsWith('scope.mp.') && scope.length > 'scope.mp.'.length) return scope.slice('scope.mp.'.length) as Scope
  return (SCOPES as readonly string[]).includes(scope) ? scope as Scope : undefined
}

/** Checks whether the original host API is callable. */
function nativeMethod(value: unknown): WxMethod | undefined {
  return typeof value === 'function' ? value as WxMethod : undefined
}

/** Rewrites the failure prefix while retaining platform codes and diagnostics. */
function wxFailure(name: string, cause: unknown): MpError {
  const error = MpError.from(cause)
  const marker = error.errMsg.indexOf(':fail')
  return new MpError({
    code: error.code, errMsg: marker < 0 ? `${name}:fail unavailable` : `${name}${error.errMsg.slice(marker)}`,
    error_key: error.errorKey, request_id: error.requestId, retryable: error.retryable, details: error.details,
  })
}

/** Provides the wx failure when neither the SDK nor a native method is available. */
function missingMethod(name: string): MpError {
  return new MpError({
    code: MpErrorCode.SurfaceDisabled, errMsg: `${name}:fail surface disabled`,
    error_key: 'sdk.surface_disabled', retryable: false,
  })
}

declare const wx: object | undefined
if (typeof wx === 'object' && wx !== null) installWxCompat(wx)
