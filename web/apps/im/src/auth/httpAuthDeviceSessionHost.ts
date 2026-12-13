import type {
  BrowserDeviceMetadata,
  IssuedBrowserDeviceSession,
  NativeOtpLoginHost,
  NativeRegistrationHost,
} from './identityHost';
import { AuthHostError, AuthLoginReceiptInterrupted } from './identityHost';
import type { ManagedDevice } from '../session/scope';
import { createImDiagnostics } from '../diagnostics';

export { AuthHostError } from './identityHost';

interface DeviceKeyResponse {
  deviceKeyRef: string;
}

interface DeviceChallengeResponse {
  challenge: string;
  issuer: string;
}

interface NativeLoginResponse {
  userRef: string;
}

/** Public identity returned by the existing device-session authority. */
export interface NativeSessionInspection { deviceKeyRef: string; userRef?: string; expiresAt: string }

export type BrowserPushRequest = { action: 'status' }
  | { action: 'enable'; endpoint: string; p256dh: string; auth: string; previous: string | null; version: string }
  | { action: 'disable'; version: string };
export interface BrowserPushState { publicKey: string; version: string | null; enabled: boolean }

const authRequestTimeoutMs = 10_000;

/** Calls the same-origin identity host that keeps Auth Host Key material server-side. */
export class HttpAuthDeviceSessionHost implements NativeRegistrationHost, NativeOtpLoginHost {
  private readonly basePath: string;

  /** Creates a same-origin adapter rooted at the configured identity host path. */
  constructor(basePath = '/api/im-auth', private readonly observe = createImDiagnostics()) {
    if (!basePath.startsWith('/') || basePath.startsWith('//') || /[\\?#\u0000-\u001f\u007f]/.test(basePath)) {
      throw new Error('identity host must use a same-origin path');
    }
    this.basePath = basePath.replace(/\/$/, '');
  }

  /** Reads the public IM configuration before opening a device connection. */
  getImConfiguration(): Promise<unknown> {
    return this.post('/config', {});
  }

  /** Registers the browser public key without sending its private signing key. */
  async registerDevice(
    publicKey: Uint8Array,
    metadata: BrowserDeviceMetadata,
  ): Promise<DeviceKeyResponse> {
    return this.post('/devices', {
      publicKey: encodeBase64Url(publicKey),
      device: metadata,
    });
  }

  /** Requests a short-lived signed Auth challenge for the registered device. */
  async requestChallenge(deviceKeyRef: string): Promise<DeviceChallengeResponse> {
    return this.post(`/devices/${encodeURIComponent(deviceKeyRef)}/challenge`, {});
  }

  /** Submits the browser's Ed25519 proof for server-side Auth device-session issuance. */
  async issueDeviceSession(input: {
    deviceKeyRef: string;
    challenge: string;
    signature: Uint8Array;
  }): Promise<IssuedBrowserDeviceSession> {
    return this.post('/sessions', {
      deviceKeyRef: input.deviceKeyRef,
      challenge: input.challenge,
      signature: encodeBase64Url(input.signature),
    });
  }

  /** Binds the issued device session to the native account through Auth. */
  async loginNative(input: {
    deviceSession: string;
    loginId: string;
    password: string;
  }): Promise<NativeLoginResponse> {
    return this.observe('login', async () => {
      const receipt = await this.post<NativeLoginResponse>('/sessions/native-login', input);
      if (typeof receipt?.userRef !== 'string' || !receipt.userRef.trim()) {
        throw new AuthLoginReceiptInterrupted(false);
      }
      return receipt;
    });
  }

  /** Queues an OTP for the account identified by the registration email. */
  async requestNativeRegistrationOtp(input: { deviceSession: string; loginId: string }) {
    return this.post<{ queued: boolean; expiresIn: number }>('/sessions/native-otp', { ...input, purpose: 'register' });
  }

  /** Requests a sign-in OTP on the same device credential that will confirm it. */
  async requestNativeLoginOtp(input: { deviceSession: string; loginId: string }) {
    return this.post<{ queued: boolean; expiresIn: number }>('/sessions/native-otp', { ...input, purpose: 'login' });
  }

  /** Sends a one-time code in place of a password on the native login route. */
  async loginNativeWithOtp(input: Parameters<NativeOtpLoginHost['loginNativeWithOtp']>[0]) {
    return this.observe('login', () => this.post<NativeLoginResponse>('/sessions/native-login', input));
  }

  /** Submits the OTP and password through the same-origin device-session host. */
  async registerNative(input: Parameters<NativeRegistrationHost['registerNative']>[0]) {
    return this.post<{ userRef: string; username: string }>('/sessions/native-register', input);
  }

  /** Revokes this browser session and resolves an uncertain response through the same authority. */
  async logoutNative(deviceSession: string): Promise<void> {
    try {
      await this.post('/sessions/logout', { deviceSession });
    } catch (error) {
      const current = await this.inspectNativeSession(deviceSession).catch(() => undefined);
      if (current !== null) throw error;
    }
  }

  /** Checks live Auth authority without issuing or renewing a credential. */
  async inspectNativeSession(deviceSession: string): Promise<NativeSessionInspection | null> {
    try {
      const value = await this.post<NativeSessionInspection>('/sessions/inspect', { deviceSession });
      if (!value || typeof value.deviceKeyRef !== 'string' || !value.deviceKeyRef.trim()
        || (value.userRef !== undefined && (typeof value.userRef !== 'string' || !value.userRef.trim()))
        || typeof value.expiresAt !== 'string' || !Number.isFinite(Date.parse(value.expiresAt))) {
        throw new Error('Auth session inspection is invalid');
      }
      return value;
    }
    catch (error) {
      if (error instanceof AuthHostError && error.status === 401) return null;
      throw error;
    }
  }

  /** Reads account device bindings through Auth and checks the one marked as current. */
  async listNativeDevices(deviceSession: string, currentKey: string): Promise<ManagedDevice[]> {
    const value = await this.post<{ devices: ManagedDevice[] }>('/sessions/devices', { deviceSession });
    if (!Array.isArray(value?.devices) || !value.devices.every(validManagedDevice)
      || new Set(value.devices.map((device) => device.deviceKeyRef)).size !== value.devices.length
      || value.devices.filter((device) => device.isCurrent).length !== 1
      || !value.devices.some((device) => device.isCurrent && device.deviceKeyRef === currentKey)) {
      throw new Error('Auth device list is invalid');
    }
    return value.devices;
  }

  /** Ends the selected revision of another device without passing the target's credentials. */
  async logoutNativeDevice(deviceSession: string, device: ManagedDevice): Promise<void> {
    await this.post('/sessions/remove-device', { deviceSession, deviceKeyRef: device.deviceKeyRef, revision: device.revision });
  }

  /** Operates only the current authenticated device's browser subscription through the identity host. */
  async browserPush(deviceSession: string, operation: BrowserPushRequest): Promise<BrowserPushState> {
    const value = await this.post<BrowserPushState>('/web-push/subscription', { ...operation, deviceSession });
    if (!value || typeof value.publicKey !== 'string' || !/^B[\w-]{86}$/.test(value.publicKey)
      || typeof value.enabled !== 'boolean' || (value.enabled && value.version === null)
      || (value.version !== null && (typeof value.version !== 'string' || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value.version)))) {
      throw new Error('Invalid browser push receipt');
    }
    return value;
  }

  /** Sends a bounded same-origin JSON request, including the response body read. */
  private async post<T>(path: string, body: unknown): Promise<T> {
    const request = new AbortController();
    const timer = setTimeout(() => request.abort(new DOMException('身份服务响应超时，请重试。', 'TimeoutError')),
      authRequestTimeoutMs);
    try {
      const response = await fetch(`${this.basePath}${path}`, {
        method: 'POST',
        mode: 'same-origin',
        credentials: 'same-origin',
        cache: 'no-store',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify(body),
        signal: request.signal,
      });
      // Auth's session status is authoritative even if its error body cannot be read.
      if (path === '/sessions/inspect' && response.status === 401) {
        void response.body?.cancel().catch(() => console.debug('im_auth_inspection_body_cleanup_failed'));
        throw new AuthHostError('Auth session inspection is unauthorized', response.status);
      }
      const result = await response.json().catch(() => {
        if (path === '/sessions/native-login' && response.ok) {
          throw new AuthLoginReceiptInterrupted(request.signal.aborted);
        }
        return {};
      }) as T & { error?: string; message?: string; code?: number };
      request.signal.throwIfAborted();
      if (!response.ok) {
        throw new AuthHostError(result?.error ?? result?.message ?? `identity host request failed (${response.status})`, response.status, result?.code);
      }
      return result;
    } finally {
      clearTimeout(timer);
    }
  }
}

/** Checks the scoped device projection while keeping the revision string lossless. */
function validManagedDevice(device: ManagedDevice): boolean {
  return !!device && typeof device.deviceKeyRef === 'string' && device.deviceKeyRef.startsWith('mp_dk_')
    && typeof device.isCurrent === 'boolean' && typeof device.revision === 'string' && Number.isFinite(Date.parse(device.revision))
    && (device.platform === undefined || typeof device.platform === 'string')
    && (device.lastRegisteredAt === undefined || (typeof device.lastRegisteredAt === 'string' && Number.isFinite(Date.parse(device.lastRegisteredAt))));
}

/** Encodes public proof material as unpadded base64url for the JSON host contract. */
function encodeBase64Url(bytes: Uint8Array): string {
  let binary = '';
  for (const byte of bytes) binary += String.fromCharCode(byte);
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=/g, '');
}
