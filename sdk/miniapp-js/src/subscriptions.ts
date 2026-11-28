import { fromWire, record, type Fields } from './case.js'
import { deliverCallback, reportError } from './compat.js'
import { MpError, MpErrorCode } from './errors.js'

/** A decoded packet for one logical watch. */
export type BridgeStreamEvent =
  | { type: 'event'; sub: string; seq: number; payload: Fields }
  | { type: 'error'; sub: string; error: MpError }
  | { type: 'end'; sub: string }

type Listener = (event: BridgeStreamEvent) => void
const MAX_EARLY_PACKETS = 256

interface Watch {
  fields: Fields
  listener: Listener
  seq: number
  active: boolean
  sub?: string
}

/** Multiplexes a persistent Dimina callback across one module's logical watches. */
export class ModuleSubscriptions {
  private listening = false
  private readonly watches = new Map<string, Watch>()
  private attaching = 0
  private early: Fields[] = []

  /** Accepts the bridge operations used to manage this module's watches. */
  constructor(
    private readonly module: string,
    private readonly invoke: (event: 'watch' | 'unwatch', args: Fields) => Promise<Fields>,
    private readonly register: (callback: (value: unknown) => void) => void,
  ) {}

  /** Creates a watch and returns cleanup for the current or its replacement subscription. */
  async watch(fields: Fields, listener: Listener): Promise<() => void> {
    const watch: Watch = { fields: { ...fields }, listener, seq: 0, active: true }
    await this.attach(watch)
    return () => {
      watch.active = false
      const sub = this.detach(watch)
      if (sub) void this.invoke('unwatch', { sub }).catch(reportError)
    }
  }

  /** Installs a native watch and registers the persistent callback on the first success. */
  private async attach(watch: Watch): Promise<void> {
    this.attaching++
    try {
      const { sub } = await this.invoke('watch', watch.fields)
      if (typeof sub !== 'string' || !sub) {
        throw new MpError({
          code: 1000, errMsg: `${this.module}.watch:fail invalid response`, error_key: 'error.general', retryable: false,
        })
      }
      if (!watch.active) {
        await this.invoke('unwatch', { sub })
        return
      }
      watch.sub = sub
      watch.seq = 0
      this.watches.set(sub, watch)
      const queued = this.early.filter(packet => packet.sub === sub)
      this.early = this.early.filter(packet => packet.sub !== sub)
      for (const packet of queued) this.receive(packet, false)

      if (this.listening) return
      this.listening = true
      try {
        this.register(packet => this.receive(packet))
      } catch (cause) {
        this.listening = false
        this.detach(watch)
        await this.invoke('unwatch', { sub }).catch(reportError)
        throw MpError.from(cause)
      }
    } finally {
      this.attaching--
      if (this.attaching === 0) this.early = []
    }
  }

  /** Removes the current watch from JS dispatch before native cleanup. */
  private detach(watch: Watch): string | undefined {
    const sub = watch.sub
    watch.sub = undefined
    if (sub) this.watches.delete(sub)
    return sub
  }

  /** Routes ordered packets and retires overflowed watch IDs before recovery. */
  private receive(value: unknown, mayArriveEarly = true): void {
    const packet = record(value)
    const sub = packet?.sub
    if (!packet || typeof sub !== 'string') return
    const watch = this.watches.get(sub)
    if (!watch) {
      // A subsequent watch can receive its first packet in the same callback batch as its ID.
      if (mayArriveEarly && this.attaching > 0 && this.early.length < MAX_EARLY_PACKETS) this.early.push(packet)
      return
    }
    switch (packet.type) {
      case 'end':
        watch.active = false
        this.detach(watch)
        deliverCallback(watch.listener, { type: 'end', sub })
        return
      case 'error': {
        const error = MpError.from(packet)
        if (error.code === MpErrorCode.EventOverflow) {
          this.detach(watch)
          void this.recover(watch, sub)
        } else {
          deliverCallback(watch.listener, { type: 'error', sub, error })
        }
        return
      }
      case 'event': {
        const payload = record(packet.payload)
        const seq = packet.seq
        if (!payload || typeof seq !== 'number' || !Number.isSafeInteger(seq) || seq <= watch.seq) return
        watch.seq = seq
        deliverCallback(watch.listener, { type: 'event', sub, seq, payload: fromWire(`${this.module}.onEvent`, payload) })
      }
    }
  }

  /** Replaces only the overflowed watch, respecting cancellation during either request. */
  private async recover(watch: Watch, sub: string): Promise<void> {
    try {
      await this.invoke('unwatch', { sub })
      if (watch.active) await this.attach(watch)
    } catch (cause) {
      if (watch.active) {
        watch.active = false
        deliverCallback(watch.listener, { type: 'error', sub, error: MpError.from(cause) })
      }
    }
  }
}
