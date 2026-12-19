export type NativeLoginProof = { password: string; otp?: never } | { otp: string; password?: never }

export interface NativeAccountSdk {
  requestNativeOtp(loginId: string, purpose: 'register' | 'login'): Promise<number>
  registerNativeAccount(loginId: string, kind: 'email' | 'phone', password: string, otp: string): Promise<string>
  loginNativeAccount(loginId: string, proof: NativeLoginProof): Promise<string>
  onHostLogout(): Promise<void>
}

export interface NativeAppSdk<Session> extends NativeAccountSdk {
  bindApp(appId: string, ticket: string): Promise<Session>
}

/** Returns true after authentication and retires any result accepted after cancellation. */
export type NativeAccountPresenter = (sdk: NativeAccountSdk, signal?: AbortSignal) => Promise<boolean>

/** Reads a stable platform error code without disclosing the underlying error text. */
function errorCode(error: unknown): unknown {
  return typeof error === 'object' && error !== null && 'code' in error ? error.code : undefined
}

/** Provides the SDK's user-cancellation error to the trusted host. */
function cancelledBinding() {
  return { code: 9003, message: 'Native account sign-in cancelled' }
}

/** Wraps the trusted bind entry point. Reuse the returned binder for each SDK instance. */
export function createNativeAppBinder<Session>(sdk: NativeAppSdk<Session>, present: NativeAccountPresenter = showNativeAccount) {
  let queue = Promise.resolve()
  return function bindNativeApp(appId: string, ticket: string, signal?: AbortSignal): Promise<Session> {
    const binding = queue.then(async () => {
      if (signal?.aborted) throw cancelledBinding()
      try {
        return await sdk.bindApp(appId, ticket)
      } catch (error) {
        if (errorCode(error) !== 9011) throw error
      }
      if (signal?.aborted || !await present(sdk, signal)) throw cancelledBinding()
      if (signal?.aborted) {
        await sdk.onHostLogout()
        throw cancelledBinding()
      }
      return sdk.bindApp(appId, ticket)
    })
    queue = binding.then(() => {}, () => {})
    return binding
  }
}

type Mode = 'password' | 'otp' | 'register'

/** Creates a labelled form field for the browser and password managers. */
function field(name: string, type: string, caption: string) {
  const input = document.createElement('input')
  input.name = name
  input.type = type
  const label = document.createElement('label')
  label.append(caption, ' ', input)
  const row = document.createElement('p')
  row.append(label)
  return { input, row }
}

/** Creates a trusted dialog action with explicit form semantics. */
function button(caption: string, type: 'submit' | 'button' = 'button') {
  const control = document.createElement('button')
  control.type = type
  control.textContent = caption
  return control
}

/** Presents native account authentication in the trusted host document. */
export function showNativeAccount(sdk: NativeAccountSdk, signal?: AbortSignal): Promise<boolean> {
  if (signal?.aborted) return Promise.resolve(false)
  const host = document.body
  if (!host) return Promise.reject(new Error('Host document is unavailable'))
  const chinese = navigator.language.toLowerCase().startsWith('zh')
  const title = chinese ? '登录' : 'Sign in'
  const create = chinese ? '创建账户' : 'Create account'
  const dialog = document.createElement('dialog')
  dialog.setAttribute('aria-label', title)
  dialog.dataset.mpNativeAccount = ''
  const heading = document.createElement('h2')
  heading.textContent = title
  const form = document.createElement('form')
  const login = field('username', 'text', chinese ? '邮箱或手机号' : 'Email or phone')
  login.input.autocomplete = 'username'
  login.input.required = true
  const password = field('password', 'password', chinese ? '密码' : 'Password')
  const otp = field('code', 'text', chinese ? '验证码' : 'Verification code')
  otp.input.autocomplete = 'one-time-code'
  otp.input.inputMode = 'numeric'
  otp.input.pattern = '[0-9]{6}'
  otp.input.maxLength = 6
  const send = button(chinese ? '发送验证码' : 'Send code')
  const submit = button(title, 'submit')
  const cancel = button(chinese ? '取消' : 'Cancel')
  const useOtp = button(chinese ? '使用验证码' : 'Use a verification code')
  const usePassword = button(chinese ? '使用密码' : 'Use password')
  const register = button(chinese ? '注册' : 'Register')
  const status = document.createElement('p')
  status.setAttribute('role', 'status')
  form.append(login.row, password.row, otp.row, send, status, submit, ' ', cancel,
    ' ', useOtp, usePassword, ' ', register)
  dialog.append(heading, form)

  return new Promise((resolve, reject) => {
    let mode: Mode = 'password'
    let working = false
    let cancelled = false

    /** Keeps hidden fields out of form validation and guards against duplicate submissions. */
    function render() {
      password.row.hidden = mode === 'otp'
      otp.row.hidden = send.hidden = mode === 'password'
      password.input.disabled = working || password.row.hidden
      otp.input.disabled = working || otp.row.hidden
      password.input.required = !password.row.hidden
      otp.input.required = !otp.row.hidden
      password.input.autocomplete = mode === 'register' ? 'new-password' : 'current-password'
      if (mode === 'register') password.input.minLength = 8
      else password.input.removeAttribute('minlength')
      usePassword.hidden = mode === 'password'
      useOtp.hidden = mode === 'otp'
      register.hidden = mode === 'register'
      submit.textContent = mode === 'register' ? create : title
      for (const control of [login.input, send, submit, useOtp, usePassword, register]) control.disabled = working
    }

    /** Clears credentials belonging to the previous flow before exposing another. */
    function select(next: Mode, message = '') {
      mode = next
      password.input.value = otp.input.value = ''
      status.textContent = message
      render()
    }

    /** Drops the dialog and transient credentials as soon as it closes. */
    function detach() {
      signal?.removeEventListener('abort', stop)
      dialog.removeEventListener('close', stop)
      login.input.value = password.input.value = otp.input.value = ''
      dialog.remove()
    }

    /** Waits for a pending authentication to settle before allowing a new bind. */
    function stop() {
      cancelled = true
      detach()
      if (!working) resolve(false)
    }

    /** Translates an authentication failure and switches to OTP if Auth requires it. */
    function report(error: unknown) {
      switch (errorCode(error)) {
        case 1104:
          select('otp', chinese ? '需要使用验证码登录。' : 'A verification code is required.')
          break
        case 1005:
          status.textContent = chinese ? '请求过于频繁，请稍后重试。' : 'Too many requests. Try again later.'
          break
        case 1001:
        case 1100:
          status.textContent = chinese ? '请检查账号和凭据后重试。' : 'Check your account and credentials and try again.'
          break
        default:
          status.textContent = chinese ? '暂时无法完成请求，请重试。' : 'Could not complete the request. Try again.'
      }
    }

    /** Runs one submission and logs out if authentication completes after cancellation. */
    async function run(authenticate: boolean, action: (loginId: string) => Promise<unknown>) {
      if (working || cancelled) return
      const loginId = login.input.value.trim()
      if (!loginId) {
        status.textContent = chinese ? '请输入邮箱或手机号。' : 'Enter your email or phone number.'
        login.input.focus()
        return
      }
      working = true
      status.textContent = ''
      render()
      try {
        await action(loginId)
      } catch (error) {
        if (cancelled) resolve(false)
        else report(error)
        return
      } finally {
        working = false
        if (!cancelled) render()
      }
      if (cancelled) {
        try {
          if (authenticate) await sdk.onHostLogout()
          resolve(false)
        } catch (error) {
          reject(error)
        }
      } else if (authenticate) {
        detach()
        resolve(true)
      } else {
        status.textContent = chinese ? '验证码已发送。' : 'Verification code sent.'
        otp.input.focus()
      }
    }

    cancel.addEventListener('click', stop)
    dialog.addEventListener('close', stop)
    dialog.addEventListener('cancel', event => { event.preventDefault(); stop() })
    signal?.addEventListener('abort', stop, { once: true })
    usePassword.addEventListener('click', () => select('password'))
    useOtp.addEventListener('click', () => select('otp'))
    register.addEventListener('click', () => select('register'))
    send.addEventListener('click', () => {
      void run(false, loginId => sdk.requestNativeOtp(loginId, mode === 'register' ? 'register' : 'login'))
    })
    form.addEventListener('submit', event => {
      event.preventDefault()
      void run(true, loginId => {
        if (mode === 'register') {
          const kind = loginId.startsWith('+') ? 'phone' : 'email'
          return sdk.registerNativeAccount(loginId, kind, password.input.value, otp.input.value)
        }
        return sdk.loginNativeAccount(loginId, mode === 'otp' ? { otp: otp.input.value } : { password: password.input.value })
      })
    })
    render()
    host.append(dialog)
    try {
      dialog.showModal()
      login.input.focus()
    } catch (error) {
      detach()
      reject(error)
    }
  })
}
