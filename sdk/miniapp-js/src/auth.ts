import { fromWire, type Fields } from './case.js'
import { promisify, type CallbackMode, type Callbacks } from './compat.js'
import { MpError, MpErrorCode } from './errors.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'

export const SCOPES = [
  'openid', 'unionid', 'profile', 'phone', 'email', 'file.read', 'file.write',
  'store.sync', 'im.session', 'p2p', 'offline_access',
] as const
export type Scope = typeof SCOPES[number]

export interface LoginResult { code: string; codeVerifier: string; expiresIn: number }
export interface AuthorizeResult extends LoginResult { grantedScopes: Scope[] }
export interface UserInfo {
  openid: string
  unionid?: string
  nickname?: string
  avatarUrl?: string
  locale?: string
  phoneNumber?: string
  email?: string
}
export interface Session {
  openid: string
  scopes: Scope[]
  accountState: 'authenticated' | 'reauth_required' | 'unbound'
  expiresAt: string
}
export interface Authorization { id: string; scopes: Scope[]; grantedAt: string; lastUsedAt?: string }
export interface AuthorizeOptions { scope: Scope[]; prompt?: 'none' | 'consent' }
export interface UserInfoOptions { withScopes?: Scope[] }

/** Creates the authorization and profile facades for the current launch. */
export function createAuth(runtime: SdkRuntime) {
  /** Requests an OAuth code in Promise or wx callback mode. */
  function authorize(options: AuthorizeOptions & CallbackMode<AuthorizeResult>): void
  function authorize(options: AuthorizeOptions): Promise<AuthorizeResult>
  function authorize(options: AuthorizeOptions & Callbacks<AuthorizeResult>): Promise<AuthorizeResult> | void {
    const { scope, prompt, success, fail, complete } = options
    return promisify(() => runtime.invoke<AuthorizeResult>('MPAuth', 'authorize', { scope, prompt }), { success, fail, complete })
  }

  /** Requests an OpenID authorization code using the silent login route. */
  function login(options: CallbackMode<LoginResult>): void
  function login(options?: Callbacks<LoginResult>): Promise<LoginResult>
  function login(options?: Callbacks<LoginResult>): Promise<LoginResult> | void {
    return promisify(() => runtime.invoke<LoginResult>('MPAuth', 'login'), options)
  }

  /** Reads profile fields covered by the given scopes. */
  function getUserInfo(options: UserInfoOptions & CallbackMode<UserInfo>): void
  function getUserInfo(options?: UserInfoOptions): Promise<UserInfo>
  function getUserInfo(options: UserInfoOptions & Callbacks<UserInfo> = {}): Promise<UserInfo> | void {
    const { withScopes, success, fail, complete } = options
    return promisify(() => runtime.invoke<UserInfo>('MPAuth', 'getUserInfo', { withScopes }), { success, fail, complete })
  }

  return {
    authorize, login, getUserInfo,
    /** Retrieves the current platform user session. */
    getSession: () => runtime.invoke<Session>('MPAuth', 'getSession'),
    /** Reads the app's authorizations with public field names. */
    async getAuthorizations(): Promise<Authorization[]> {
      const { items } = await runtime.invoke<{ items: Fields[] }>('MPAuth', 'getAuthorizations')
      return items.map(item => fromWire('MPAuth.getAuthorizations', item) as unknown as Authorization)
    },
    /** Revokes the chosen app authorization. */
    async revokeAuthorization(id: string): Promise<void> { await runtime.invoke('MPAuth', 'revokeAuthorization', { id }) },
    /** Opens the host authorization management page. */
    openAuthorizations: () => runtime.invoke<{ changed: boolean }>('MPAuth', 'openAuthorizations'),
    /** Observes authentication and revocation changes. */
    onChange(listener: (value: Pick<Session, 'accountState' | 'scopes'>) => void) {
      return runtime.subscribe('MPAuth', {}, payload => {
        if (payload.kind === 'auth_changed') {
          listener({ accountState: payload.accountState as Session['accountState'], scopes: payload.scopes as Scope[] })
        } else if (payload.kind === 'authorization_revoked') {
          listener({ accountState: 'reauth_required', scopes: [] })
        }
      })
    },
  }
}

/** Exposes scoped user information using the same authorization operations. */
export function createUser(auth: ReturnType<typeof createAuth>) {
  /** Reads the requested field family, requesting consent when required by the SDK. */
  async function read(scope: 'profile' | 'phone' | 'email'): Promise<UserInfo> {
    if (scope === 'phone') {
      await auth.authorize({ scope: [scope], prompt: 'consent' })
    } else {
      try {
        return await auth.getUserInfo({ withScopes: [scope] })
      } catch (cause) {
        if (!(cause instanceof MpError) || cause.code !== MpErrorCode.OAuthConsentRequired) throw cause
      }
      await auth.authorize({ scope: [scope] })
    }
    return auth.getUserInfo({ withScopes: [scope] })
  }

  return {
    /** Returns profile fields approved by the current user. */
    async profile() {
      const { openid, nickname, avatarUrl, locale } = await read('profile')
      return { openid, nickname, avatarUrl, locale }
    },
    /** Retrieves a phone number after per-call consent. */
    async phone() { return { phoneNumber: (await read('phone')).phoneNumber } },
    /** Retrieves an email address after any required consent. */
    async email() { return { email: (await read('email')).email } },
  }
}

/** The auth facade for the current mini-program launch. */
export const auth = createAuth(sharedRuntime)

/** The scoped user facade for the current mini-program launch. */
export const user = createUser(auth)
