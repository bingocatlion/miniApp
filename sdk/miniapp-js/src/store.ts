import { fromWire, type Fields } from './case.js'
import { sharedRuntime, type SdkRuntime } from './runtime.js'

export interface StoreItem<T> { key: string; value: T; updatedAt: string }
export interface StoreQuery { prefix: string; limit?: number; cursor?: string }

/** Creates the app-scoped Store facade. */
export function createStore(runtime: SdkRuntime) {
  return {
    /** Returns the application value without altering its keys. */
    async get<T = unknown>(key: string): Promise<T | undefined> {
      return (await runtime.invoke<{ value?: T }>('MPStore', 'get', { key })).value
    },
    /** Stores a JSON value with an optional lifetime in seconds. */
    async set(key: string, value: unknown, options: { ttlSecs?: number } = {}): Promise<void> {
      await runtime.invoke('MPStore', 'set', { key, value, ttlSecs: options.ttlSecs })
    },
    /** Removes a single app key. */
    async remove(key: string): Promise<void> { await runtime.invoke('MPStore', 'remove', { key }) },
    /** Lists values by key prefix and converts only the record metadata. */
    async query<T = unknown>(options: StoreQuery): Promise<{ items: StoreItem<T>[]; nextCursor: string | null }> {
      const { items, nextCursor } = await runtime.invoke<{ items: Fields[]; nextCursor: string | null }>('MPStore', 'query', { ...options })
      return { items: items.map(item => fromWire('MPStore.query', item) as unknown as StoreItem<T>), nextCursor }
    },
    /** Clears this app's Store and returns the number of removed keys. */
    clear: () => runtime.invoke<{ removed: number }>('MPStore', 'clear'),
    /** Reads the current Store usage and limit. */
    info: () => runtime.invoke<{ keys: number; bytes: number; limitBytes: number }>('MPStore', 'info'),
    /** Synchronizes keys with the platform when the launch is authorized. */
    sync: () => runtime.invoke<{ pushed: number; pulled: number; conflicts: number }>('MPStore', 'sync'),
  }
}

/** The store facade for the current mini-program launch. */
export const store = createStore(sharedRuntime)
