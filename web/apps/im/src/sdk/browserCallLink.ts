import type { Wire2P2pCallEvents, Wire2P2pCallEvent } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-events';
import type { Wire2P2pMailboxBatch } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-mailbox';
import type { Wire2RelayCallEndpoint } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-directory';

interface BrowserCallLinkOptions {
  subscribe(): Promise<Wire2P2pCallEvents>;
  register(signal: AbortSignal): Promise<Wire2RelayCallEndpoint>;
  pull(limit: number): Promise<Wire2P2pMailboxBatch>;
  onEvent(event: Wire2P2pCallEvent, signal: AbortSignal): Promise<boolean>;
  onError(error: unknown): void;
}

const MAILBOX_LIMIT = 32;
const ONLINE_SIGNAL_LIMIT = 32;
const POLL_MS = 5_000;
const RENEW_AHEAD_MS = 15_000;
const UNREGISTER_WAIT_MS = 5_000;

/** Owns the online call subscription and registration for one browser connection. */
export class BrowserCallLink {
  private started?: Promise<void>;
  private closing?: Promise<void>;
  private stream?: Wire2P2pCallEvents;
  private endpoint?: Wire2RelayCallEndpoint;
  private renewAt = 0;
  private registrationTimer?: ReturnType<typeof setTimeout>;
  private mailboxTimer?: ReturnType<typeof setTimeout>;
  private signalDelivery: Promise<unknown> = Promise.resolve();
  private readonly onlineSignals = new Set<Promise<boolean>>();
  private readonly retired = new AbortController();

  constructor(private readonly options: BrowserCallLinkOptions) {}

  /** Starts registration and delivers pending call events. */
  start(): Promise<void> {
    if (this.closing) return this.closing;
    return this.started ??= this.initialize();
  }

  /** Stops delivery immediately and withdraws the latest registration on its original link. */
  close(): Promise<void> {
    return this.closing ??= Promise.resolve().then(() => this.release());
  }

  /** Releases resources even when stopped before their current request settles. */
  private async release(): Promise<void> {
    this.retired.abort();
    clearTimeout(this.registrationTimer);
    clearTimeout(this.mailboxTimer);
    const stream = this.stream;
    this.stream = undefined;
    if (stream) this.releaseStream(stream);
    const endpoint = this.endpoint;
    this.endpoint = undefined;
    if (endpoint) await this.withdraw(endpoint);
  }

  /** Attempts the initial online registration before reading the offline mailbox. */
  private async initialize(): Promise<void> {
    await this.maintainRegistration();
    await this.pollMailbox();
  }

  /** Restores the online reader and renews its endpoint independently of offline work. */
  private async maintainRegistration(): Promise<void> {
    if (this.closing) return;
    try {
      if (!this.stream) await this.openStream();
      if (!this.closing && Date.now() >= this.renewAt) await this.refreshEndpoint();
    } catch (error) { this.report(error); }
    finally {
      if (!this.closing) this.registrationTimer = setTimeout(() => { void this.maintainRegistration(); }, POLL_MS);
    }
  }

  /** Keeps no more than one mailbox batch active while the link is owned. */
  private async pollMailbox(): Promise<void> {
    if (this.closing) return;
    try {
      await this.recoverMailbox();
    } catch (error) { this.report(error); }
    finally {
      if (!this.closing) this.mailboxTimer = setTimeout(() => { void this.pollMailbox(); }, POLL_MS);
    }
  }

  /** Starts the online reader before advertising the device. */
  private async openStream(): Promise<void> {
    const stream = await this.options.subscribe();
    if (this.closing) { this.releaseStream(stream); return; }
    this.stream = stream;
    void this.readOnline(stream);
  }

  /** Reads verified terminals past pending signal handlers, with bounded online buffering. */
  private async readOnline(stream: Wire2P2pCallEvents): Promise<void> {
    try {
      while (!this.closing && this.stream === stream) {
        const event = await stream.recv();
        if (this.closing || this.stream !== stream) return;
        if (event.kind === 'terminal') {
          await this.deliver(event);
          continue;
        }
        if (this.onlineSignals.size >= ONLINE_SIGNAL_LIMIT) await Promise.race(this.onlineSignals);
        if (this.closing || this.stream !== stream) return;
        const delivery = this.deliver(event).finally(() => { this.onlineSignals.delete(delivery); });
        this.onlineSignals.add(delivery);
      }
    } catch (error) { this.report(error); }
    finally {
      if (this.stream === stream) {
        this.stream = undefined;
        this.releaseStream(stream);
      }
    }
  }

  /** Replaces the lease and frees the old handle after the new endpoint is confirmed. */
  private async refreshEndpoint(): Promise<void> {
    const next = await this.options.register(this.retired.signal);
    if (this.closing) { await this.withdraw(next); return; }
    const expiresAt = Number(next.expiresAt);
    if (!Number.isSafeInteger(expiresAt) || String(expiresAt) !== next.expiresAt || expiresAt <= Date.now()) {
      await this.withdraw(next);
      throw new Error('Call registration returned an invalid expiration');
    }
    const previous = this.endpoint;
    this.endpoint = next;
    this.renewAt = expiresAt - RENEW_AHEAD_MS;
    previous?.free();
  }

  /** Reads original batch events and confirms only the items the host has finished handling. */
  private async recoverMailbox(): Promise<void> {
    const batch = await this.options.pull(MAILBOX_LIMIT);
    try {
      if (this.closing) return;
      const deliveries: Promise<string | null>[] = [];
      for (const { itemId } of batch.items) {
        if (this.closing) break;
        try {
          const event = await batch.readCallEvent(itemId);
          if (!event) continue;
          const delivery = this.deliver(event);
          deliveries.push(delivery.then((handled) => handled ? itemId : null));
          if (event.kind === 'terminal') await delivery;
        } catch (error) { this.report(error); }
      }
      const processed = (await Promise.all(deliveries)).filter((itemId) => itemId !== null);
      if (!this.closing && processed.length) await batch.acknowledge(processed);
    } finally { batch.free(); }
  }

  /** Serializes ordinary signals across both sources and dispatches terminal notices promptly. */
  private deliver(event: Wire2P2pCallEvent): Promise<boolean> {
    if (event.kind === 'terminal') return this.dispatch(event);
    const delivery = this.signalDelivery.then(() => this.dispatch(event));
    this.signalDelivery = delivery.catch(() => undefined);
    return delivery;
  }

  /** Applies an event only on its original link and allows acknowledgement after success. */
  private async dispatch(event: Wire2P2pCallEvent): Promise<boolean> {
    if (this.closing) return false;
    try {
      const handled = await this.options.onEvent(event, this.retired.signal);
      return !this.closing && handled;
    } catch (error) {
      this.report(error);
      return false;
    }
  }

  /** Stops the Rust receive wait before freeing the browser handle. */
  private releaseStream(stream: Wire2P2pCallEvents): void {
    try { stream.close(); }
    finally { stream.free(); }
  }

  /** Gives exact deregistration a bounded wait and always releases its handle. */
  private async withdraw(endpoint: Wire2RelayCallEndpoint): Promise<void> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      const deadline = new Promise<void>((resolve) => { timer = setTimeout(resolve, UNREGISTER_WAIT_MS); });
      await Promise.race([endpoint.unregister(), deadline]);
    }
    catch (error) { this.report(error); }
    finally {
      clearTimeout(timer);
      endpoint.free();
    }
  }

  /** Reports current-link failures without surfacing errors from intentional retirement. */
  private report(error: unknown): void {
    if (!this.closing) this.options.onError(error);
  }
}
