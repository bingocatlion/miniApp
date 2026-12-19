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
  /** Opts into platform-issued native accounts. Mapped hosts use the default. */
  native_account?: boolean;
  mapped_host_token_port?: boolean;
  secure_credential_store_port?: boolean;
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

interface ConsentApp {
  name: string;
  icon?: string;
}

export interface ConsentScope {
  scope: string;
  title: string;
  description: string;
}

/** Issuer-provided display fields for the trusted host's own authorization prompt. */
export interface ConsentPrompt {
  app: ConsentApp;
  scopes: ConsentScope[];
}

export interface ConsentDecision {
  decision: string;
  granted_scopes?: string[];
}

/** Returns an approval or denial after the host displays the requested scopes. */
export interface PlatformConsentUi {
  decide(prompt: ConsentPrompt): Promise<ConsentDecision>;
}

/** Reads a memory-only mapped credential and schedules host-owned renewal. */
export interface PlatformHostUserTokenProvider {
  currentToken(): string | null;
  requestRefresh(reason: string): Promise<void>;
}

interface HostTokenReceipt {
  token: string;
}

interface HostTokenRefresh {
  reason: string;
}

/** A password or a one-time login code. The SDK requires exactly one. */
export interface NativeLoginProof {
  password?: string;
  otp?: string;
}

interface NativeAccountRequest {
  method: string;
  login_id: string;
  purpose?: string;
  kind?: string;
  password?: string;
  otp?: string;
  proof?: NativeLoginProof;
}

interface NativeOtpReceipt {
  expires_in: number;
}

interface NativeUserReceipt {
  user_ref: string;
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

/** Provider and environment for a token obtained by the trusted host. */
export enum ImPushTokenProvider {
  Apns = 'apns',
  ApnsSandbox = 'apns_sandbox',
  Fcm = 'fcm',
  Harmony = 'harmony',
}

interface ImRequest {
  method: string;
  conversation?: string;
  client_message_id?: string;
  text?: string;
  limit?: number;
  provider?: ImPushTokenProvider;
  token?: string;
  session_ref?: string;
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

  /** Registers the current verified device's system notification token. */
  async registerPushToken(provider: ImPushTokenProvider, token: string): Promise<void> {
    await this.invoke({ method: 'register_push_token', provider: provider, token: token });
  }

  /** Returns the exact peer ID for a visible private notification, or null if it cannot be found. */
  async resolvePrivatePushPeer(sessionRef: string): Promise<string | null> {
    return JSON.parse(await this.invoke({ method: 'resolve_private_push_peer', session_ref: sessionRef })) as string | null;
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

/** An authenticated device identity. Numeric coordinates stay exact in ArkTS. */
export interface P2pPeerId {
  app_id: string;
  account_id: string;
  device_id: string;
  endpoint_id: string;
}

/** A peer in the current application's online device directory. */
export interface P2pPeer {
  id: P2pPeerId;
  display_name: string;
  same_user: boolean;
}

/** A directory change, or a terminal status for the observation. */
export interface P2pPeerEvent {
  kind: string;
  peer?: P2pPeer;
  code?: number;
}

/** Direct or mailbox acceptance of the exact supplied ciphertext. */
export interface P2pSendReceipt {
  trace_id: string;
  delivery: string;
}

/** Opaque direct ciphertext from the authenticated endpoint. */
export interface P2pReceivedMessage {
  trace_id: string;
  endpoint_id: string;
  user_ref: string;
  device_key_ref: string;
  encrypted_payload_b64: string;
}

/** One pending device mailbox record. Binary payloads use canonical standard Base64. */
export interface P2pMailboxItem {
  item_id: string;
  trace_id: string;
  sender_account_id: string;
  sender_device_id: string;
  payload_type: number;
  encrypted_payload_b64: string;
  encrypted_file_refs: string[];
  created_at: string;
  expires_at: string;
}

/** Deletion and already missing records in this exact batch. */
export interface P2pMailboxAcknowledgement {
  deleted_item_ids: string[];
  missing_item_ids: string[];
}

interface P2pRequest {
  method: string;
  peer?: P2pPeerId;
  connection_id?: string;
  encrypted_payload_b64?: string;
  limit?: number;
  batch_id?: string;
}

interface P2pConnectionResult {
  connection_id: string;
}

interface P2pMailboxResult {
  batch_id: string;
  items: P2pMailboxItem[];
}

type P2pInvoke = (request: P2pRequest) => Promise<string>;

/** Cancellable observation scoped to one bound application. */
export class P2pPeerSubscription {
  private cancelNative: (() => void) | undefined;

  constructor(cancelNative: () => void) {
    this.cancelNative = cancelNative;
  }

  /** Ends this observation without affecting other listeners. */
  cancel(): void {
    const operation = this.cancelNative;
    this.cancelNative = undefined;
    operation?.();
  }
}

/** Authenticated Iroh connection retained by one exact application lease. */
export class AppP2pConnection {
  private readonly invoke: P2pInvoke;
  private readonly id: string;

  constructor(invoke: P2pInvoke, id: string) {
    this.invoke = invoke;
    this.id = id;
  }

  /** Sends 1 to 65536 encrypted bytes represented as canonical padded standard Base64. */
  async send(encryptedPayloadB64: string): Promise<P2pSendReceipt> {
    return JSON.parse(await this.invoke({
      method: 'send', connection_id: this.id, encrypted_payload_b64: encryptedPayloadB64,
    })) as P2pSendReceipt;
  }

  /** Releases this host handle. Closing the launch releases all its handles. */
  async close(): Promise<void> {
    await this.invoke({ method: 'release', connection_id: this.id });
  }
}

/** One retained pull. A newer pull replaces the previous acknowledgement handle. */
export class AppP2pMailboxBatch {
  private readonly invoke: P2pInvoke;
  private readonly result: P2pMailboxResult;

  constructor(invoke: P2pInvoke, result: P2pMailboxResult) {
    this.invoke = invoke;
    this.result = result;
  }

  /** Reads received items without acknowledging them. */
  items(): P2pMailboxItem[] {
    return this.result.items.slice();
  }

  /** Acknowledges only the items retained by the native SDK for this batch. */
  async acknowledge(): Promise<P2pMailboxAcknowledgement> {
    return JSON.parse(await this.invoke({ method: 'mailbox_ack', batch_id: this.result.batch_id })) as P2pMailboxAcknowledgement;
  }
}

/** Trusted-host P2P on a bound application with the optional native Iroh mode. */
export class AppP2pClient {
  private readonly sdk: native.NativeSdk;
  private readonly sessionId: string;

  constructor(sdk: native.NativeSdk, sessionId: string) {
    this.sdk = sdk;
    this.sessionId = sessionId;
  }

  /** Starts or renews the application's signed device listener. */
  async listen(): Promise<P2pPeerId> {
    return JSON.parse(await this.invoke({ method: 'listen' })) as P2pPeerId;
  }

  /** Reads online devices visible to this application binding. */
  async discover(): Promise<P2pPeer[]> {
    return JSON.parse(await this.invoke({ method: 'discover' })) as P2pPeer[];
  }

  /** Forwards current peer changes and releases the callback on terminal status. */
  onPeer(listener: (event: P2pPeerEvent) => void): P2pPeerSubscription {
    let id: number = 0;
    const subscription = new P2pPeerSubscription((): void => this.sdk.unsubscribe(id));
    try {
      id = this.sdk.appP2pSubscribe(this.sessionId, (json: string): void => {
        const event = JSON.parse(json) as P2pPeerEvent;
        try {
          this.sdk.appSessionJson(this.sessionId);
        } catch (_error) {
          subscription.cancel();
          return;
        }
        if (event.kind === 'closed') subscription.cancel();
        listener(event);
      });
      return subscription;
    } catch (error) {
      throw toBridgeError(error as Object);
    }
  }

  /** Opens a handle only after the SDK resolves the registered peer and proves both device identities. */
  async connect(peer: P2pPeerId): Promise<AppP2pConnection> {
    const result = JSON.parse(await this.invoke({ method: 'connect', peer: peer })) as P2pConnectionResult;
    return new AppP2pConnection((request: P2pRequest): Promise<string> => this.invoke(request), result.connection_id);
  }

  /** Drains opaque ciphertext from the certified native listener. */
  async receive(): Promise<P2pReceivedMessage[]> {
    return JSON.parse(await this.invoke({ method: 'receive' })) as P2pReceivedMessage[];
  }

  /** Pulls the current device mailbox without deleting anything from the gateway. */
  async mailboxSync(limit?: number): Promise<AppP2pMailboxBatch> {
    const result = JSON.parse(await this.invoke({ method: 'mailbox_sync', limit: limit })) as P2pMailboxResult;
    return new AppP2pMailboxBatch((request: P2pRequest): Promise<string> => this.invoke(request), result);
  }

  /** Preserves the native SDK error code on every host-only P2P command. */
  private async invoke(request: P2pRequest): Promise<string> {
    try {
      return await this.sdk.appP2pInvoke(this.sessionId, JSON.stringify(request));
    } catch (error) {
      throw toBridgeError(error as Object);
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
  im(): Promise<AppImClient> {
    return this.openIm('open');
  }

  /** Opens Wire2, asking the native account host for consent when required. */
  imWithConsent(): Promise<AppImClient> {
    return this.openIm('open_with_consent');
  }

  /** Dispatches an open operation without exposing the session ID to the host. */
  private async openIm(method: string): Promise<AppImClient> {
    const request: ImRequest = { method: method };
    try {
      const opened: ImOpenResult = JSON.parse(await this.sdk.appImInvoke(this.id, JSON.stringify(request))) as ImOpenResult;
      return new AppImClient(this.sdk, this.id, opened.user_id);
    } catch (e) {
      throw toBridgeError(e as Object);
    }
  }

  /** Opens the application's optional native P2P client after checking its current grant. */
  async p2p(): Promise<AppP2pClient> {
    const request: P2pRequest = { method: 'open' };
    try {
      await this.sdk.appP2pInvoke(this.id, JSON.stringify(request));
      return new AppP2pClient(this.sdk, this.id);
    } catch (error) {
      throw toBridgeError(error as Object);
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
    signer?: PlatformDeviceSigner, consent?: PlatformConsentUi): MpSdk {
    return MpSdk.createWithPorts(config, storage, paths, signer, consent);
  }

  private static createWithPorts(config: MpConfig, storage?: HarmonySecureStorage, paths?: MpPathResolver,
    signer?: PlatformDeviceSigner, consent?: PlatformConsentUi,
    tokenProvider?: PlatformHostUserTokenProvider): MpSdk {
    const handler: native.PortHandler = (port: string, reqJson: string): native.PortValue | Promise<native.PortValue> => {
      if (port === 'device.sign') {
        return signDevice(reqJson, signer);
      }
      if (port === 'auth.consent' && consent !== undefined) {
        return consent.decide(JSON.parse(reqJson) as ConsentPrompt)
          .then((decision: ConsentDecision): string => JSON.stringify(decision));
      }
      if (port === 'auth.host_user_token.current' && tokenProvider !== undefined) {
        const token = tokenProvider.currentToken();
        if (token === null) {
          return null;
        }
        const receipt: HostTokenReceipt = { token: token };
        return JSON.stringify(receipt);
      }
      if (port === 'auth.host_user_token.refresh' && tokenProvider !== undefined) {
        const notice: HostTokenRefresh = JSON.parse(reqJson) as HostTokenRefresh;
        return tokenProvider.requestRefresh(notice.reason).then((): null => null);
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
    storage?: HarmonySecureStorage, paths?: MpPathResolver, consent?: PlatformConsentUi,
    tokenProvider?: PlatformHostUserTokenProvider): MpSdk {
    const resolved: PlatformMpConfig = {
      base_url: config.base_url, host_key: config.host_key, locale: config.locale,
      platform: config.platform, modules: config.modules, host_secret: config.host_secret,
      storage_root: config.storage_root, device_id: config.device_id,
      device_public_key_b64: config.device_public_key_b64, auth_issuer: config.auth_issuer,
      virtual_file_prefix: config.virtual_file_prefix, native_account: config.native_account,
      mapped_host_token_port: tokenProvider !== undefined, im: config.im,
      secure_credential_store_port: storage !== undefined,
    };
    return MpSdk.createWithPorts(resolved, storage, paths, signer, consent, tokenProvider);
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

  /** Submits a renewed credential for this mapped host's current account. */
  async updateHostUserToken(token: string): Promise<void> {
    try {
      await this.inner.updateHostUserToken(token);
    } catch (error) {
      throw toBridgeError(error as Object);
    }
  }

  /** Requests a code for registration or login and returns its lifetime in seconds. */
  async requestNativeOtp(loginId: string, purpose: string): Promise<number> {
    const request: NativeAccountRequest = { method: 'request_code', login_id: loginId, purpose: purpose };
    const receipt = JSON.parse(await this.invokeNativeAccount(request)) as NativeOtpReceipt;
    return receipt.expires_in;
  }

  /** Registers a native email or phone account and returns its public user reference. */
  async registerNativeAccount(loginId: string, kind: string, password: string, otp: string): Promise<string> {
    const request: NativeAccountRequest = {
      method: 'register', login_id: loginId, kind: kind, password: password, otp: otp,
    };
    const receipt = JSON.parse(await this.invokeNativeAccount(request)) as NativeUserReceipt;
    return receipt.user_ref;
  }

  /** Signs in the current device using a native account proof. */
  async loginNativeAccount(loginId: string, proof: NativeLoginProof): Promise<string> {
    const request: NativeAccountRequest = { method: 'login', login_id: loginId, proof: proof };
    const receipt = JSON.parse(await this.invokeNativeAccount(request)) as NativeUserReceipt;
    return receipt.user_ref;
  }

  /** Retains native platform error codes on host-only authentication requests. */
  private async invokeNativeAccount(request: NativeAccountRequest): Promise<string> {
    try {
      return await this.inner.nativeAccountInvoke(JSON.stringify(request));
    } catch (error) {
      throw toBridgeError(error as Object);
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
