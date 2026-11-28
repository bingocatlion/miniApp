import { requestId } from './bridge.js'
import { fromWire, type Fields } from './case.js'
import { deliverCallback, reportError, type Callbacks } from './compat.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'
import { createAbortableTask, type AbortableTask } from './task.js'

export interface FileRecord { fileId: string; size: number; sha256: string; url?: string; deduplicated: boolean }
export interface FileListItem { fileId: string; filename: string; size: number; contentType: string; createdAt: string }
export interface LocalFile { path: string; size: number; fromCache: boolean }
export interface Progress { transferred: number; total: number; percent: number }
export interface UploadOptions { path: string; filename?: string; contentType?: string; sha256?: string }
export interface DownloadOptions { fileId?: string; url?: string; to?: string }
type ProgressListener = (progress: Progress) => void
type FileOptions<T> = Callbacks<T> & { onProgress?: ProgressListener }

export type FileTask<T> = AbortableTask<T> & {
  readonly taskId: string
  onProgressUpdate(listener: ProgressListener): void
  offProgressUpdate(listener?: ProgressListener): void
}

/** Creates the file facade for the current launch. */
export function createFile(runtime: SdkRuntime) {
  /** Watches a transfer before starting it and cleans up the watch on every terminal path. */
  function transfer<T>(event: 'upload' | 'download', options: (UploadOptions | DownloadOptions) & FileOptions<T>): FileTask<T> {
    const taskId = `ft_${requestId()}`
    const { onProgress, success, fail, complete, ...args } = options
    const listeners = new Set<ProgressListener>()
    if (onProgress) listeners.add(onProgress)

    const task = createAbortableTask<T>(`MPFile.${event}`, async control => {
      const bridge = await runtime.requireBridge('MPFile', event)
      control.check()
      const stop = await bridge.watch('MPFile', { taskId }, packet => {
        if (control.aborted || packet.type !== 'event') return
        const { kind, taskId: source, transferred, total } = packet.payload
        if (kind !== 'progress' || source !== taskId || typeof transferred !== 'number' || typeof total !== 'number') return
        const percent = total > 0 ? Math.min(100, Math.max(0, Math.floor(100 * transferred / total))) : 0
        for (const listener of listeners) deliverCallback(listener, { transferred, total, percent })
      })
      try {
        control.check()
        control.onAbort(() => {
          stop()
          void bridge.invoke('MPFile', 'abort', { taskId }).catch(reportError)
        })
        return await bridge.invoke('MPFile', event, { ...args, taskId }) as T
      } finally {
        stop()
      }
    }, { success, fail, complete })
    /** Releases callbacks after the public transfer settles. */
    const clear = () => { listeners.clear() }
    void task.then(clear, clear)
    return Object.assign(task, {
      get taskId() { return taskId },
      /** Observes cumulative progress for this task. */
      onProgressUpdate(listener: ProgressListener) { listeners.add(listener) },
      /** Removes one or all progress callbacks. */
      offProgressUpdate(listener?: ProgressListener) {
        if (listener) listeners.delete(listener)
        else listeners.clear()
      },
    })
  }

  return {
    /** Starts an upload within the current mini-program sandbox. */
    upload: (options: UploadOptions & FileOptions<FileRecord>) => transfer<FileRecord>('upload', options),
    /** Starts a download into the current mini-program sandbox. */
    download: (options: DownloadOptions & FileOptions<LocalFile>) => transfer<LocalFile>('download', options),
    /** Looks up an already cached local file. */
    async cache(fileId: string): Promise<string | null> {
      return (await runtime.invoke<{ path?: string }>('MPFile', 'getCached', { fileId })).path ?? null
    },
    /** Lists the current user's files in this app. */
    async query(options: { cursor?: string; limit?: number } = {}): Promise<{ items: FileListItem[]; nextCursor: string | null }> {
      const { items, nextCursor } = await runtime.invoke<{ items: Fields[]; nextCursor: string | null }>('MPFile', 'query', options)
      return { items: items.map(item => fromWire('MPFile.query', item) as unknown as FileListItem), nextCursor }
    },
    /** Removes a file and any cached local copy. */
    async delete(fileId: string): Promise<void> { await runtime.invoke('MPFile', 'delete', { fileId }) },
    /** Clears eligible local file cache entries. */
    clearCache: (options: { olderThanSecs?: number } = {}) => runtime.invoke<{ freedBytes: number }>('MPFile', 'clearCache', options),
  }
}

/** The file facade for the current mini-program launch. */
export const file = createFile(sharedRuntime)
