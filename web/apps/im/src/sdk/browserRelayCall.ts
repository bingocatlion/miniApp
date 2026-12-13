import type { Wire2P2pCall, Wire2P2pCallDelivery } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call';
import type { Wire2P2pCallEvent, Wire2P2pOnlineSignal } from '../../../../../sdk/bindings-wasm/types/wire2-p2p-call-events';
import type { ConfirmedImScope } from '../session/scope';
import type { LoadBrowserCallDeviceKey } from './browserCallDeviceKey';
import type { BrowserCallKeyDirectory } from './browserCallDeviceKeyProof';
import { BrowserRelayMedia, type BrowserTurnGrant } from './browserRelayMedia';

type CallPayload = { kind: 'offer'; sdp: string } | { kind: 'answer'; sdp: string } | { kind: 'ice'; candidate: RTCIceCandidateInit };
interface CallDevice { readonly appId: string; readonly accountId: string; readonly deviceId: string; }
interface CipherContext { readonly callId: string; readonly sender: CallDevice; readonly recipient: CallDevice; }
type Capture = () => Promise<MediaStream>;
const MAX_PENDING_ICE = 128;
const MAX_TRACKED_ICE = 256;

/** Indicates that an incoming call is still available after media capture failed. */
export class IncomingCallCaptureError extends Error {
  constructor(cause: unknown) {
    super('Cannot capture media for the incoming call', { cause });
    this.name = 'IncomingCallCaptureError';
  }
}

/** Authenticated device encryption provided by the host. */
export interface BrowserCallCipher {
  /** Makes the current device's public key available before a call can be advertised. */
  prepare?(): Promise<void>;
  seal(payload: CallPayload, context: CipherContext): Promise<Uint8Array>;
  open(bytes: Uint8Array, context: CipherContext, kind: CallPayload['kind']): Promise<CallPayload>;
}

/** Creates a host cipher from the verified Wire2 identity for one authenticated browser runtime. */
export type BrowserCallCipherFactory = (
  scope: ConfirmedImScope,
  lifetime: AbortSignal,
  loadDeviceKey: LoadBrowserCallDeviceKey,
  directory?: BrowserCallKeyDirectory,
) => BrowserCallCipher | undefined;

interface BrowserRelayCallOptions {
  callId: string;
  local: CallDevice;
  remote: CallDevice;
  wire: Wire2P2pCall;
  cipher: BrowserCallCipher;
  getGrant(): Promise<BrowserTurnGrant>;
  onTrack(track: MediaStreamTrack): void;
  onState?(state: RTCPeerConnectionState): void;
  onError(error: unknown): void;
}

/** Coordinates media for one authorized call using the host's device cipher. */
export class BrowserRelayCall {
  private readonly outbound: CipherContext;
  private readonly inbound: CipherContext;
  private phase: 'idle' | 'outgoing' | 'incoming' | 'closed' = 'idle';
  private media?: BrowserRelayMedia;
  private sendingDescription = false;
  private pendingDescription?: Promise<unknown>;
  private descriptionConfirmed = false;
  private answerFingerprint?: string;
  private sendingIce = false;
  private readonly localIce: RTCIceCandidateInit[] = [];
  private readonly remoteIce: RTCIceCandidateInit[] = [];
  private readonly acceptedIce = new Set<string>();
  private pendingIncomingOffer?: { ciphertext: Uint8Array; sdp: string };
  private incoming: Promise<unknown> = Promise.resolve();

  constructor(private readonly options: BrowserRelayCallOptions) {
    const local = callDeviceCoordinates(options.local);
    const remote = callDeviceCoordinates(options.remote);
    this.outbound = { callId: options.callId, sender: local, recipient: remote };
    this.inbound = { callId: options.callId, sender: remote, recipient: local };
  }

  /** Reports whether the workspace still has a live controller. */
  isOpen(): boolean { return this.phase !== 'closed'; }

  /** Sends an encrypted offer and releases local ICE only after the gateway confirms it. */
  async invite(capture: Capture): Promise<Wire2P2pCallDelivery> {
    this.begin('outgoing');
    try {
      if (this.options.cipher.prepare) await this.options.cipher.prepare();
      this.requireOpen();
      const media = await this.prepare();
      this.requireOpen();
      const sdp = await media.createOffer(await capture());
      const encrypted = await this.seal({ kind: 'offer', sdp });
      this.sendingDescription = true;
      const route = await this.submitDescription(() => this.options.wire.invite(encrypted));
      this.confirmDescription();
      return route;
    } catch (error) {
      this.close();
      throw error;
    }
  }

  /** Authenticates the invitation before the workspace presents it or requests media. */
  async verifyIncomingOffer(event: Wire2P2pOnlineSignal): Promise<void> {
    await this.readOffer(event, this.offerCiphertext(event));
  }

  /** Copies a scoped invitation and rejects any change to an already authenticated offer. */
  private offerCiphertext(event: Wire2P2pOnlineSignal): Uint8Array {
    if (event.signalType !== 'offer' || !this.matchesSignal(event)) throw new Error('The call offer has a different device');
    const ciphertext = event.encryptedSignal.slice();
    const retained = this.pendingIncomingOffer;
    if (retained && (retained.ciphertext.byteLength !== ciphertext.byteLength
      || !ciphertext.every((byte, index) => byte === retained.ciphertext[index]))) {
      throw new Error('The call offer differs from the retained invitation');
    }
    return ciphertext;
  }

  /** Retains the approved bytes and SDP together until the call answers or closes. */
  private async readOffer(event: Wire2P2pOnlineSignal, ciphertext: Uint8Array): Promise<string> {
    this.requireOpen();
    if (this.pendingIncomingOffer) return this.pendingIncomingOffer.sdp;
    const { sdp } = await this.open({ ...event, encryptedSignal: ciphertext.slice() }, 'offer');
    this.pendingIncomingOffer = { ciphertext, sdp };
    return sdp;
  }

  /** Opens only the selected device's offer before capturing or attaching media. */
  async accept(event: Wire2P2pOnlineSignal, capture: Capture): Promise<void> {
    const ciphertext = this.offerCiphertext(event);
    this.begin('incoming');
    try {
      const sdpOffer = await this.readOffer(event, ciphertext);
      if (this.options.cipher.prepare) await this.options.cipher.prepare();
      this.requireOpen();
      const media = this.media ?? await this.prepare();
      this.requireOpen();
      let stream: MediaStream;
      try { stream = await capture(); }
      catch (cause) {
        this.requireOpen();
        // No answer was submitted. Keep the original handle and any ICE already processed.
        this.phase = 'idle';
        throw new IncomingCallCaptureError(cause);
      }
      this.pendingIncomingOffer = undefined;
      const sdp = await media.acceptOffer(sdpOffer, stream);
      const encrypted = await this.seal({ kind: 'answer', sdp });
      await this.submitDescription(() => this.options.wire.answer(encrypted));
      this.confirmDescription();
    } catch (error) {
      if (!(error instanceof IncomingCallCaptureError)) this.close();
      throw error;
    }
  }

  /** Applies scoped answer and ICE events in order. A terminal event closes immediately. */
  async receive(event: Wire2P2pCallEvent): Promise<boolean> {
    if (this.phase === 'closed' || event.callId !== this.inbound.callId) return false;
    if (event.kind === 'terminal') { this.close(); return true; }
    if (!this.matchesSignal(event) || (event.signalType !== 'ice' && event.signalType !== 'answer')) return false;
    const snapshot = { ...event, encryptedSignal: event.encryptedSignal.slice() };
    const operation = this.incoming.then(() => this.receiveSignal(snapshot));
    this.incoming = operation.catch(() => undefined);
    return operation;
  }

  /** Releases local media immediately and requests the server's hangup state. */
  async hangup(): Promise<void> {
    if (this.phase === 'closed') return;
    try { await this.finish(() => this.options.wire.hangup()); }
    finally { this.options.wire.free(); }
  }

  /** Declines the incoming invitation and releases any local media. */
  async reject(): Promise<void> {
    if (this.phase === 'closed') return;
    try { await this.finish(() => this.options.wire.reject()); }
    finally { this.options.wire.free(); }
  }

  /** Tears down the local call on workspace exit or a verified remote terminal event. */
  close(): void {
    if (this.phase === 'closed') return;
    this.stopMedia();
    this.options.wire.free();
  }

  /** Stops media immediately and orders the terminal request after a submitted description. */
  private async finish(notify: () => Promise<void>): Promise<void> {
    this.stopMedia();
    // A lost description receipt can still leave the call committed on the gateway.
    if (this.pendingDescription) await this.pendingDescription.catch(() => undefined);
    await notify();
  }

  /** Transitions once and drops all pending ICE. */
  private stopMedia(): void {
    this.phase = 'closed';
    this.pendingIncomingOffer = undefined;
    this.localIce.length = 0;
    this.remoteIce.length = 0;
    this.acceptedIce.clear();
    this.media?.close();
  }

  /** Permits one offer or acceptance during the lifetime of this handle. */
  private begin(direction: 'outgoing' | 'incoming'): void {
    if (this.phase !== 'idle') throw new Error('This call has already started or ended');
    this.phase = direction;
  }

  /** Creates the TURN-only media connection and transfers any queued remote ICE. */
  private async prepare(): Promise<BrowserRelayMedia> {
    const grant = await this.options.getGrant();
    this.requireOpen();
    const media = new BrowserRelayMedia(grant, {
      onCandidate: (candidate) => this.queueLocalIce(candidate),
      onTrack: (track) => this.options.onTrack(track),
      onState: this.options.onState,
    });
    this.media = media;
    await Promise.all(this.remoteIce.splice(0).map((candidate) => media.addRemoteCandidate(candidate)));
    this.requireOpen();
    return media;
  }

  /** Compares the event against the full authenticated route before invoking the cipher. */
  private matchesSignal(event: Wire2P2pOnlineSignal): boolean {
    const { callId, sender, recipient } = this.inbound;
    return event.callId === callId && event.appId === recipient.appId && sender.appId === recipient.appId
      && event.senderAccountId === sender.accountId && event.senderDeviceId === sender.deviceId
      && event.targetAccountId === recipient.accountId && event.targetDeviceId === recipient.deviceId;
  }

  /** Accepts an applied signal's exact replay so its mailbox copy can be confirmed. */
  private async receiveSignal(event: Wire2P2pOnlineSignal & { encryptedSignal: Uint8Array<ArrayBuffer> }): Promise<boolean> {
    if (this.phase === 'closed') return false;
    const digest = await crypto.subtle.digest('SHA-256', event.encryptedSignal);
    this.requireOpen();
    const fingerprint = String.fromCharCode(...new Uint8Array(digest));
    if (event.signalType === 'answer') {
      if (this.phase !== 'outgoing' || !this.sendingDescription || !this.media) return false;
      if (this.answerFingerprint !== undefined) return this.answerFingerprint === fingerprint;
      const answer = await this.open(event, 'answer');
      await this.media.applyAnswer(answer.sdp);
      this.answerFingerprint = fingerprint;
    } else {
      if (this.acceptedIce.has(fingerprint)) return true;
      const ice = await this.open(event, 'ice');
      if (this.media) await this.media.addRemoteCandidate(ice.candidate);
      else {
        if (this.remoteIce.length >= MAX_PENDING_ICE) throw new Error('Too many pending remote ICE candidates');
        this.remoteIce.push(ice.candidate);
      }
      this.acceptedIce.add(fingerprint);
      if (this.acceptedIce.size > MAX_TRACKED_ICE) {
        const oldest = this.acceptedIce.values().next().value;
        if (oldest !== undefined) this.acceptedIce.delete(oldest);
      }
    }
    return true;
  }

  /** Verifies that the decrypted payload agrees with the authenticated signal kind. */
  private async open<K extends CallPayload['kind']>(event: Wire2P2pOnlineSignal, kind: K): Promise<Extract<CallPayload, { kind: K }>> {
    const value = await this.options.cipher.open(event.encryptedSignal, this.inbound, kind);
    this.requireOpen();
    if (value.kind !== kind) throw new Error('The decrypted call signal has a different type');
    return value as Extract<CallPayload, { kind: K }>;
  }

  /** Encrypts all outbound SDP and ICE for the selected device. */
  private async seal(value: CallPayload): Promise<Uint8Array> {
    this.requireOpen();
    const encrypted = await this.options.cipher.seal(value, this.outbound);
    this.requireOpen();
    if (!encrypted.byteLength) throw new Error('The encrypted call signal is empty');
    return encrypted;
  }

  /** Tracks the request taking effect on the gateway, independently of local media setup. */
  private submitDescription<T>(send: () => Promise<T>): Promise<T> {
    this.requireOpen();
    const request = send();
    this.pendingDescription = request;
    return request.finally(() => { this.pendingDescription = undefined; }).catch((error: unknown) => {
      // The gateway may have delivered the description before the response was lost.
      void this.hangup().catch(() => console.debug('im_call_hangup_unconfirmed'));
      throw error;
    });
  }

  /** Resumes local ICE once there is a confirmed remote signaling destination. */
  private confirmDescription(): void {
    this.requireOpen();
    this.descriptionConfirmed = true;
    void this.flushLocalIce();
  }

  /** Holds browser-generated candidates that arrive before the offer or answer receipt. */
  private queueLocalIce(candidate: RTCIceCandidateInit): void {
    if (this.phase === 'closed') return;
    if (this.localIce.length >= MAX_PENDING_ICE) {
      this.options.onError(new Error('Too many pending local ICE candidates'));
      return;
    }
    this.localIce.push(candidate);
    void this.flushLocalIce();
  }

  /** Sends candidates sequentially over the same signaling handle. */
  private async flushLocalIce(): Promise<void> {
    if (!this.descriptionConfirmed || this.sendingIce) return;
    this.sendingIce = true;
    try {
      while (this.phase !== 'closed') {
        const candidate = this.localIce.shift();
        if (!candidate) break;
        await this.options.wire.sendIce(await this.seal({ kind: 'ice', candidate }));
      }
    } catch (error) {
      this.localIce.length = 0;
      if (this.phase !== 'closed') this.options.onError(error);
    } finally {
      this.sendingIce = false;
    }
  }

  /** Rejects permission or signaling results resumed after this call has ended. */
  private requireOpen(): void {
    if (this.phase === 'closed') throw new Error('The browser call is closed');
  }
}

/** Gives both sides the same authenticated route, even when the directory adds display fields. */
function callDeviceCoordinates({ appId, accountId, deviceId }: CallDevice): CallDevice {
  return { appId, accountId, deviceId };
}
