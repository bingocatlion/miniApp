import { MpError } from './errors.js'

declare const console: { error(cause: unknown): void }

/** Callbacks accepted by any non-task mini-program SDK operation. */
export interface Callbacks<T> {
  success?: (value: T) => void
  fail?: (error: MpError) => void
  complete?: (result: T | MpError) => void
}

/** Options that select callback mode by providing at least one callback. */
export type CallbackMode<T> = Callbacks<T> & (
  Required<Pick<Callbacks<T>, 'success'>> | Required<Pick<Callbacks<T>, 'fail'>> | Required<Pick<Callbacks<T>, 'complete'>>
)

/** Runs one operation in Promise mode or wx callback mode. */
export function promisify<T>(run: () => T | PromiseLike<T>, callbacks?: undefined): Promise<T>
export function promisify<T>(run: () => T | PromiseLike<T>, callbacks?: Callbacks<T>): Promise<T> | void
export function promisify<T>(run: () => T | PromiseLike<T>, callbacks?: Callbacks<T>): Promise<T> | void {
  const result = Promise.resolve().then(run)
  const { success, fail, complete } = callbacks ?? {}
  if (typeof success !== 'function' && typeof fail !== 'function' && typeof complete !== 'function') {
    return result.catch(cause => { throw MpError.from(cause) })
  }

  void result.then(value => {
    deliverCallback(success, value)
    deliverCallback(complete, value)
  }, cause => {
    const error = MpError.from(cause)
    deliverCallback(fail, error)
    deliverCallback(complete, error)
  })
}

/** Keeps application callback failures separate from the operation's result. */
export function deliverCallback<T>(callback: ((value: T) => void) | undefined, value: T): void {
  if (typeof callback !== 'function') return
  try {
    void Promise.resolve(callback(value)).catch(reportError)
  } catch (cause) {
    reportError(cause)
  }
}

/** Reports synchronous throws and rejected callback promises to the host console. */
export function reportError(cause: unknown): void {
  console.error(cause)
}
