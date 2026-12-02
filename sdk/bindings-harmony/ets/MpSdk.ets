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
      throw toBridgeError(e as Object);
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
