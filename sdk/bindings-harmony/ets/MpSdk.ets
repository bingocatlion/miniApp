/**
 * ArkTS wrapper over the NAPI module libmp_sdk_napi.so (bindings.md §6, f7 task 10.1).
 *
 * Every async method returns the NAPI Promise directly (no extra hop); failures reject with
 * MpBridgeError carrying the SDK code and the fail body JSON. Nothing here waits synchronously.
 */
import native from 'libmp_sdk_napi.so';
import { HarmonySecureStorage } from './HarmonySecureStorage';

/** Host configuration (subset of MpConfig, mp-sdk-core.md §5). host_secret never leaves the host. */
export interface MpConfig {
  base_url: string;
  host_key: string;
  locale?: string;
  platform?: string;
  modules?: string[];
}

/** Device and origin configuration for a library built with the real platform kernel. */
export interface PlatformMpConfig extends MpConfig {
  host_secret: string;
  storage_root: string;
  device_id: string;
  device_public_key_b64: string;
  auth_issuer?: string;
  virtual_file_prefix?: string;
  im?: PlatformWire2Config;
}

/** Wire2 configuration supplied by the trusted host with the opt-in native IM slice. */
export interface PlatformWire2Config {
  app_ref: string;
  /** Independent 32-byte X25519 private key encoded as unpadded base64url. */
  noise_private_key_b64: string;
  expected_gateway?: string;
}

/** Signs with the host's registered Ed25519 key. Both values use unpadded base64url. */
export interface PlatformDeviceSigner {
  signDevice(messageB64: string): Promise<string>;
}

/** Result of prepareLaunch (mp-sdk-core.md §5 LaunchPlan). */
export interface LaunchPlan {
  allowed: boolean;
  reason: string | null;
  action: string | null;
  app_id: string;
  ticket: string;
  manifest_url: string;
  entry_path: string;
}

/** Readiness vector (mp-sdk-core.md §6) scoped to the current app when applied to AppSession. */
export interface AppReadinessVector {
  foundation: string;
  account: string;
  connection: string;
  im: string;
  p2p: string;
  store: string;
  capabilities: string[];
  contract_release_id: string | null;
}

/** Host readiness and the compiled module list. */
export interface ReadinessVector extends AppReadinessVector {
  modules: string[];
}

/** Authority provided by the trusted application host. */
export interface BindOptions {
  launchTicket: string;
  hostUserToken?: string;
}

/** Optional VirtualPathResolver Port (path.resolve / path.to_virtual). */
export interface MpPathResolver {
  handlePort(port: string, reqJson: string): string | null | undefined;
}

/** Rejection of bridge / launch calls. failJson is the bridge fail body (errCode, errMsg, ...). */
export class MpBridgeError extends Error {
  code: number;
  failJson: string;

  constructor(code: number, failJson: string) {
    super(`mp_sdk error ${code}`);
    this.code = code;
    this.failJson = failJson;
  }
}

interface NativeError {
  code?: number;
  failJson?: string;
}

function toBridgeError(e: Object): MpBridgeError {
  const n: NativeError = e as NativeError;
  return new MpBridgeError(n.code ?? 1000, n.failJson ?? '{}');
}

interface DeviceSignRequest {
  message_b64: string;
}

class DeviceSignature {
  signature_b64: string;

  constructor(signatureB64: string) {
    this.signature_b64 = signatureB64;
  }
}

class AppBindAuthority {
  launch_ticket: string;
  host_user_token?: string;

  /** Encodes the host's authority using the C ABI field names. */
  constructor(options: BindOptions) {
    this.launch_ticket = options.launchTicket;
    this.host_user_token = options.hostUserToken;
  }
}

interface BoundAppId {
  session_id: string;
}

interface AppSessionSnapshot {
  user_ref: string;
  readiness: AppReadinessVector;
}

/** Persisted state of a submitted private message. */
export interface ImSendStatus {
  state: string;
  conv_seq?: string;
  random_id?: string;
  pts?: string;
  code?: number;
}

/** A verified history entry. Wire2 identifiers remain exact decimal strings. */
export interface ImHistoryMessage {
  conv_seq: string;
  author_user_id: string;
  sent_at_ms: string;
  outgoing: boolean;
  text: string | null;
}

/** Private conversation history, latest entry first. */
export interface ImHistoryPage {
  messages: ImHistoryMessage[];
  top_conv_seq: string;
}

/** Committed message or an indication that the consumer must reload history. */
export interface ImMessageEvent {
  kind: string;
  conversation?: string;
  conv_seq?: string;
  author_user_id?: string;
  outgoing?: boolean;
  text?: string | null;
  skipped?: string;
}

interface ImOpenResult {
  user_id: string;
}

interface ImRequest {
  method: string;
  conversation?: string;
  client_message_id?: string;
  text?: string;
  limit?: number;
}

/** One application-scoped committed message listener. */
export class ImMessageSubscription {
  private close: (() => void) | null;

  /** Retains its native cancellation action. */
  constructor(close: () => void) {
    this.close = close;
  }

  /** Stops future events and releases the native callback. */
  cancel(): void {
    const close = this.close;
    this.close = null;
    close?.();
  }
}

/** Trusts only the SDK's admitted application session for private IM operations. */
export class AppImClient {
  private readonly sdk: native.NativeSdk;
  private readonly sessionId: string;
  private readonly wireUserId: string;

  /** Holds an opaque session field without carrying launch or device credentials. */
  constructor(sdk: native.NativeSdk, sessionId: string, wireUserId: string) {
    this.sdk = sdk;
    this.sessionId = sessionId;
    this.wireUserId = wireUserId;
  }

  /** Reads the exact Wire2 account identifier while the app session remains valid. */
  userId(): string {
    try {
      this.sdk.appSessionJson(this.sessionId);
      return this.wireUserId;
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** Queues a private text message with a caller-provided stable UUIDv7. */
  async send(conversation: string, clientMessageId: string, text: string): Promise<void> {
    await this.invoke({ method: 'send', conversation: conversation, client_message_id: clientMessageId, text: text });
  }

  /** Reads the outbox state and precise server receipt coordinates. */
  async sendStatus(clientMessageId: string): Promise<ImSendStatus | null> {
    return JSON.parse(await this.invoke({ method: 'send_status', client_message_id: clientMessageId })) as ImSendStatus | null;
  }

  /** Reads the latest page from the admitted conversation's verified history. */
  async history(conversation: string, limit: number): Promise<ImHistoryPage> {
    return JSON.parse(await this.invoke({ method: 'history', conversation: conversation, limit: limit })) as ImHistoryPage;
  }

  /** Suspends the current connection. Call AppSession.im() to reopen the same launch. */
  async disconnect(): Promise<void> {
    await this.invoke({ method: 'disconnect' });
  }

  /** Preserves the SDK code for all host IM commands. */
  private async invoke(request: ImRequest): Promise<string> {
    try {
      return await this.sdk.appImInvoke(this.sessionId, JSON.stringify(request));
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }
}

/** Host-only account binding for one admitted launch. Native state enforces its lifetime. */
export class AppSession {
  readonly appId: string;
  private readonly sdk: native.NativeSdk;
  private readonly id: string;

  /** Retains only the local session identifier, never the host token or launch ticket. */
  constructor(sdk: native.NativeSdk, id: string, appId: string) {
    this.sdk = sdk;
    this.id = id;
    this.appId = appId;
  }

  /** Returns the public account reference if this launch is still bound. */
  userRef(): string {
    return this.snapshot().user_ref;
  }

  /** Returns current readiness and capabilities for this bound launch. */
  readiness(): AppReadinessVector {
    return this.snapshot().readiness;
  }

  /** Opens or reconnects Wire2 for this exact admitted application and account. */
  async im(): Promise<AppImClient> {
    const request: ImRequest = { method: 'open' };
    try {
      const opened: ImOpenResult = JSON.parse(await this.sdk.appImInvoke(this.id, JSON.stringify(request))) as ImOpenResult;
      return new AppImClient(this.sdk, this.id, opened.user_id);
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** Observes committed messages on this application's launch across reconnects. */
  subscribeImMessages(listener: (event: ImMessageEvent) => void): ImMessageSubscription {
    let id: number = 0;
    const subscription: ImMessageSubscription = new ImMessageSubscription(() => this.sdk.unsubscribe(id));
    try {
      id = this.sdk.appImSubscribe(this.id, (json: string) => {
        const event: ImMessageEvent = JSON.parse(json) as ImMessageEvent;
        if (event.kind === 'closed') {
          subscription.cancel();
          return;
        }
        try {
          this.snapshot();
        } catch (_e) {
          // Native delivery may have queued this event just before the launch was revoked.
          subscription.cancel();
          return;
        }
        listener(event);
      });
      return subscription;
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** Reads live native state, allowing the exact ticket and account epoch to be rechecked. */
  private snapshot(): AppSessionSnapshot {
    try {
      return JSON.parse(this.sdk.appSessionJson(this.id)) as AppSessionSnapshot;
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }
}

/** Forwards the exact challenge to the configured signing key without exporting private key bytes. */
async function signDevice(reqJson: string, signer?: PlatformDeviceSigner): Promise<string> {
  if (signer === undefined) {
    throw new MpBridgeError(9012, '{}');
  }
  const request: DeviceSignRequest = JSON.parse(reqJson) as DeviceSignRequest;
  if (typeof request.message_b64 !== 'string' || request.message_b64.length === 0) {
    throw new MpBridgeError(1001, '{}');
  }
  return JSON.stringify(new DeviceSignature(await signer.signDevice(request.message_b64)));
}

export class MpSdk {
  private readonly inner: native.NativeSdk;

  private constructor(inner: native.NativeSdk) {
    this.inner = inner;
  }

  /**
   * Creates an SDK instance with optional SecureStorage, paths and device signing Ports.
   * Throws MpBridgeError (1001) for an invalid configuration.
   */
  static create(config: MpConfig, storage?: HarmonySecureStorage, paths?: MpPathResolver,
    signer?: PlatformDeviceSigner): MpSdk {
    const handler: native.PortHandler = (port: string, reqJson: string): native.PortValue | Promise<native.PortValue> => {
      if (port === 'device.sign') {
        return signDevice(reqJson, signer);
      }
      if (storage !== undefined && port.startsWith('secure_storage.')) {
        return storage.handlePort(port, reqJson);
      }
      if (paths !== undefined && port.startsWith('path.')) {
        return paths.handlePort(port, reqJson);
      }
      return null;
    };
    try {
      return new MpSdk(native.create(JSON.stringify(config), handler));
    } catch (e) {
      const failure: MpBridgeError = toBridgeError(e as Object);
      const reply: NativeError = JSON.parse(failure.failJson) as NativeError;
      throw new MpBridgeError(reply.code ?? failure.code, failure.failJson);
    }
  }

  /** Creates a real platform SDK using an enrolled key supplied by the Harmony host. */
  static createPlatform(config: PlatformMpConfig, signer: PlatformDeviceSigner,
    storage?: HarmonySecureStorage, paths?: MpPathResolver): MpSdk {
    return MpSdk.create(config, storage, paths, signer);
  }

  /** One bridge call; appId is the DMPApp's appId (cross-checked with __mp.appId, R28). */
  bridgeInvoke(module: string, event: string, dataJson: string, appId?: string): Promise<string> {
    return this.inner.bridgeInvoke(module, event, dataJson, appId).catch((e: Object) => {
      throw toBridgeError(e);
    });
  }

  /** Subscribes `onEvent` of a module under a ticket. Throws MpBridgeError(1302) when refused. */
  bridgeSubscribe(module: string, ticket: string, onEvent: (eventJson: string) => void): number {
    const id: number = this.inner.bridgeSubscribe(module, ticket, onEvent);
    if (id === 0) {
      throw new MpBridgeError(1302, '{"code":1302,"details":{"reason":"ticket_mismatch"}}');
    }
    return id;
  }

  /** Idempotent. */
  unsubscribe(subId: number): void {
    this.inner.unsubscribe(subId);
  }

  async prepareLaunch(appId: string): Promise<LaunchPlan> {
    try {
      return JSON.parse(await this.inner.prepareLaunch(appId)) as LaunchPlan;
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** Proves the enrolled device and binds its authorized account to this exact launch. */
  async bindApp(appId: string, options: BindOptions): Promise<AppSession> {
    try {
      const result: BoundAppId = JSON.parse(await this.inner.bindApp(
        appId, JSON.stringify(new AppBindAuthority(options)))) as BoundAppId;
      return new AppSession(this.inner, result.session_id, appId);
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** Ends all bindings for the canonical app. */
  async unbindApp(appId: string, keepData: boolean): Promise<void> {
    try {
      await this.inner.unbindApp(appId, keepData);
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** Ends the current host account and revokes its application tickets. */
  async onHostLogout(): Promise<void> {
    try {
      await this.inner.onHostLogout();
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** 0 or 1302. */
  verifyLaunchTicket(ticket: string, appId: string): number {
    return this.inner.verifyLaunchTicket(ticket, appId);
  }

  /** Synchronously revokes the exact launch ticket and leaves other containers intact. */
  closeLaunchTicket(ticket: string, appId: string): void {
    let code: number;
    try {
      code = this.inner.closeLaunchTicket(ticket, appId);
    } catch (e) {
      throw toBridgeError(e as Object);
    }
    if (code !== 0) {
      const body: string = code === 1302
        ? '{"code":1302,"details":{"reason":"ticket_mismatch"}}'
        : `{"code":${code}}`;
      throw new MpBridgeError(code, body);
    }
  }

  /** Launch ticket of the container running appId ('' when none). */
  ticketOf(appId: string): string {
    return this.inner.ticketOf(appId) ?? '';
  }

  readiness(): ReadinessVector {
    return JSON.parse(this.inner.readinessJson()) as ReadinessVector;
  }

  shutdown(): Promise<void> {
    return this.inner.shutdown().then(() => {}, (e: Object) => {
      throw toBridgeError(e);
    });
  }

  /** Releases the native instance now instead of waiting for GC. */
  free(): void {
    this.inner.free();
  }
}
