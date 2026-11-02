/**
 * Events an SDK instance reports to the app (telemetry and UI hints).
 */

/** Event names. */
export type SdkEventName = 'console.sdk.fallback' | 'console.sdk.rate_limit_low' | 'console.sdk.reauth_required';

/** One event. */
export interface SdkEvent {
  name: SdkEventName;
  /** instance key `(surface, baseUrl, tenantId?)` when known */
  instance?: string;
  data: Record<string, unknown>;
}

/** Listener. */
export type SdkEventListener = (e: SdkEvent) => void;

/** Small synchronous fan-out; a throwing listener does not stop the others. */
export class EventHub {
  private readonly listeners = new Set<SdkEventListener>();

  /**
   * @param onListenerError receives errors thrown by listeners (the client logs them as warn)
   */
  constructor(private readonly onListenerError: (err: unknown, e: SdkEvent) => void = () => undefined) {}

  /**
   * Subscribes a listener.
   * @param l listener
   * @returns unsubscribe function
   */
  on(l: SdkEventListener): () => void {
    this.listeners.add(l);
    return () => {
      this.listeners.delete(l);
    };
  }

  /**
   * Delivers an event to every listener.
   * @param e event
   */
  emit(e: SdkEvent): void {
    for (const l of [...this.listeners]) {
      try {
        l(e);
      } catch (err) {
        this.onListenerError(err, e);
      }
    }
  }

  /** Removes all listeners. */
  clear(): void {
    this.listeners.clear();
  }
}
