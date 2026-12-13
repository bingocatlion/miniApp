import type { Wire2RegisteredCallDevice, Wire2RelayCallEndpoint } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-directory';
import type { Wire2P2pCall } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call';
import type { Wire2P2pCallEvent, Wire2P2pCallEvents } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-events';
import type { Wire2P2pMailboxBatch } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-mailbox';
import type { ConfirmedImScope } from '../session/scope';
import { BrowserRelayCall, type BrowserCallCipher } from './browserRelayCall';
import { BrowserCallLink } from './browserCallLink';
import type { BrowserTurnGrant } from './browserRelayMedia';

export interface BrowserCallConnection {
  readonly scope: ConfirmedImScope;
  subscribe(): Promise<Wire2P2pCallEvents>;
  register(): Promise<Wire2RelayCallEndpoint>;
  pull(limit: number): Promise<Wire2P2pMailboxBatch>;
  list(accountId: string): Promise<Wire2RegisteredCallDevice[]>;
  open(callId: string, accountId: string, deviceId: string): Promise<Wire2P2pCall>;
  getGrant(): Promise<BrowserTurnGrant>;
}

interface CallEventHandlers {
  /** Resolves true only when an event can be confirmed in the offline mailbox. */
  onEvent(event: Wire2P2pCallEvent, signal: AbortSignal): Promise<boolean>;
  onError(error: unknown): void;
}

interface CallMediaHandlers {
  onTrack(track: MediaStreamTrack): void;
  onState?(state: RTCPeerConnectionState): void;
  onError(error: unknown): void;
}

/** Public operations for the current authenticated call workspace. */
export interface BrowserCallAccess {
  listen(handlers: CallEventHandlers): () => void;
  listDevices(accountId: string): Promise<readonly Wire2RegisteredCallDevice[]>;
  openCall(callId: string, peer: Pick<Wire2RegisteredCallDevice, 'appId' | 'accountId' | 'deviceId'>, handlers: CallMediaHandlers): Promise<BrowserRelayCall>;
}

/** Connects the call access port to the account's currently authorized IM connection. */
export class BrowserCallAccessOwner implements BrowserCallAccess {
  private closed = false;
  private listener?: CallEventHandlers;
  private link?: BrowserCallLink;
  private media?: BrowserRelayCall;
  private opening?: object;

  constructor(private connection: BrowserCallConnection, private readonly cipher: BrowserCallCipher) {}

  /** Watches the account's online stream and pending offline events. */
  listen(handlers: CallEventHandlers): () => void {
    if (this.closed || this.listener) throw new Error('A call event listener is unavailable');
    this.listener = handlers;
    this.startListener();
    return () => {
      if (this.listener !== handlers) return;
      this.listener = undefined;
      void this.retire().catch(() => console.debug('im_call_link_cleanup_failed'));
    };
  }

  /** Resolves registered call devices only from the original authenticated connection. */
  async listDevices(accountId: string): Promise<readonly Wire2RegisteredCallDevice[]> {
    const connection = this.connection;
    this.requireCurrent(connection);
    const devices = await connection.list(accountId);
    this.requireCurrent(connection);
    return devices;
  }

  /** Creates one media and signaling owner backed by a single SDK connection. */
  async openCall(callId: string, peer: Pick<Wire2RegisteredCallDevice, 'appId' | 'accountId' | 'deviceId'>, handlers: CallMediaHandlers): Promise<BrowserRelayCall> {
    const connection = this.connection;
    this.requireCurrent(connection);
    const { appId, userId, deviceRef } = connection.scope;
    const deviceId = /^dev_([1-9][0-9]*)$/.exec(deviceRef)?.[1];
    if (!deviceId || peer.appId !== appId || this.opening || this.media?.isOpen()) {
      throw new Error('The current account cannot open this call');
    }
    const local = { appId, accountId: userId, deviceId };
    const remote = { ...peer };
    const opening = {};
    this.opening = opening;
    try {
      const wire = await connection.open(callId, remote.accountId, remote.deviceId);
      if (this.closed || this.connection !== connection || this.opening !== opening) {
        wire.free();
        throw new Error('The IM call connection changed');
      }
      const media = new BrowserRelayCall({
        callId, local, remote, wire, cipher: this.cipher, ...handlers,
        getGrant: async () => {
          this.requireCurrent(connection);
          const grant = await connection.getGrant();
          this.requireCurrent(connection);
          return grant;
        },
      });
      this.media = media;
      return media;
    } finally {
      if (this.opening === opening) this.opening = undefined;
    }
  }

  /** Retires the old subscription and media, then starts the observer on the new link. */
  async replaceConnection(next: BrowserCallConnection): Promise<void> {
    const old = this.connection.scope;
    this.requireCurrent(this.connection);
    if (next.scope.appId !== old.appId || next.scope.userId !== old.userId || next.scope.deviceRef !== old.deviceRef) {
      throw new Error('The IM call account changed');
    }
    const retired = this.retire();
    this.connection = next;
    this.startListener();
    await retired;
  }

  /** Prevents late SDK completions from escaping a signed-out runtime. */
  async close(): Promise<void> {
    if (this.closed) return;
    this.closed = true;
    this.listener = undefined;
    await this.retire();
  }

  /** Captures the connection in every registration and event callback. */
  private startListener(): void {
    const handlers = this.listener;
    if (!handlers) return;
    const source = this.connection;
    this.link = new BrowserCallLink({
      subscribe: () => source.subscribe(), pull: (limit) => source.pull(limit),
      register: async (signal) => {
        if (this.cipher.prepare) await this.cipher.prepare();
        signal.throwIfAborted();
        this.requireCurrent(source);
        return source.register();
      },
      onEvent: (event, signal) => handlers.onEvent(event, signal), onError: (error) => handlers.onError(error),
    });
    void this.link.start();
  }

  /** Ends media and abandons pending handles before waiting on deregistration. */
  private async retire(): Promise<void> {
    this.opening = undefined;
    this.media?.close();
    this.media = undefined;
    const link = this.link;
    this.link = undefined;
    await link?.close();
  }

  /** Rejects operations from retired account or same-account connection generations. */
  private requireCurrent(source: BrowserCallConnection): void {
    if (this.closed || source !== this.connection) throw new Error('The IM call connection changed');
  }
}
