import { reportError } from './compat.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'

/** Creates the host analytics facade. */
export function createTrack(runtime: SdkRuntime) {
  const pending = new Set<Promise<unknown>>()

  /** Adds a single event to the launch's native analytics queue. */
  function track(type: string, props?: Record<string, string | number | boolean>, options?: { scene?: number }): void {
    const write = runtime.invoke('MPUpdate', 'track', { events: [{ type, props, scene: options?.scene, ts: Date.now() }] })
      .catch(reportError)
    pending.add(write)
    void write.then(() => { pending.delete(write) })
  }

  return Object.assign(track, {
    /** Flushes events after the bridge acknowledges all writes already started. */
    async flush() {
      await Promise.all(pending)
      return runtime.invoke<{ sent: number }>('MPUpdate', 'flush')
    },
  })
}

/** The track facade for the current mini-program launch. */
export const track = createTrack(sharedRuntime)
