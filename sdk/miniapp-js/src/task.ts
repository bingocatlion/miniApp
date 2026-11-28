import { promisify, type Callbacks } from './compat.js'
import { MpError, MpErrorCode } from './errors.js'

export type AbortableTask<T> = Promise<T> & { abort(): void }

interface TaskControl {
  readonly aborted: boolean
  check(): void
  onAbort(cancel: () => void): void
}

/** Starts one Promise-compatible operation with an idempotent abort hook. */
export function createAbortableTask<T>(
  event: string, run: (control: TaskControl) => Promise<T>, callbacks?: Callbacks<T>,
): AbortableTask<T> {
  const cancelled = new MpError({
    code: MpErrorCode.Cancelled, errMsg: `${event}:fail cancel`, error_key: 'sdk.cancelled', retryable: false,
  })
  let aborted = false
  let settled = false
  let cancelNative: (() => void) | undefined
  let rejectCancellation!: (error: MpError) => void
  const signal = new Promise<never>((_, reject) => { rejectCancellation = reject })
  const control: TaskControl = {
    get aborted() { return aborted },
    check() { if (aborted) throw cancelled },
    onAbort(cancel) { cancelNative = cancel },
  }
  const execution = Promise.resolve().then(() => {
    control.check()
    return run(control)
  })
  const result = Promise.race([signal, execution])
  /** Releases the native abort closure after the public Promise settles. */
  const complete = () => { settled = true; cancelNative = undefined }
  void result.then(complete, complete)

  if (typeof callbacks?.success === 'function' || typeof callbacks?.fail === 'function' || typeof callbacks?.complete === 'function') {
    promisify(() => result, callbacks)
  }
  return Object.assign(result, {
    /** Rejects locally and signals native cancellation for an operation already sent. */
    abort() {
      if (settled || aborted) return
      aborted = true
      rejectCancellation(cancelled)
      cancelNative?.()
    },
  })
}
