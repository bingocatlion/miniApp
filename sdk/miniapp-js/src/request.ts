import { requestId } from './bridge.js'
import { reportError, type Callbacks } from './compat.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'
import { createAbortableTask, type AbortableTask } from './task.js'

export interface RequestOptions {
  url: string
  method?: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE'
  header?: Record<string, string>
  data?: unknown
  dataType?: 'json' | 'text'
  timeout?: number
  withToken?: boolean
}
export interface RequestResult<T> { statusCode: number; header: Record<string, string>; data: T }
export type RequestTask<T> = AbortableTask<RequestResult<T>>

/** Creates the trusted HTTP request facade. */
export function createRequest(runtime: SdkRuntime) {
  /** Sends a request through the host's allowlist and authorization checks. */
  return function request<T = unknown>(options: RequestOptions & Callbacks<RequestResult<T>>): RequestTask<T> {
    const { success, fail, complete, method = 'GET', ...args } = options
    const taskId = requestId()
    return createAbortableTask<RequestResult<T>>('MPRequest.request', async control => {
      const bridge = await runtime.requireBridge('MPRequest', 'request')
      control.check()
      control.onAbort(() => { void bridge.invoke('MPRequest', 'abort', { taskId }).catch(reportError) })
      return await bridge.invoke('MPRequest', 'request', { ...args, method, taskId }) as unknown as RequestResult<T>
    }, { success, fail, complete })
  }
}

/** The request facade for the current mini-program launch. */
export const request = createRequest(sharedRuntime)
