export interface BrowserDeviceMetadata {
  id: string;
  platform: 'web';
  sdkVersion: string;
}

export interface BrowserDeviceSigner {
  publicKey: Uint8Array;
  sign(input: Uint8Array): Promise<Uint8Array>;
}

export interface BrowserDeviceIdentity {
  deviceId: string;
  signer: BrowserDeviceSigner;
  noisePrivateKey: Uint8Array;
}

export interface IssuedBrowserDeviceSession {
  deviceSession: string;
  expiresIn: number;
  boundToUser?: boolean;
}

export interface AuthDeviceSessionHost {
  registerDevice(
    publicKey: Uint8Array,
    metadata: BrowserDeviceMetadata,
  ): Promise<{ deviceKeyRef: string }>;
  requestChallenge(deviceKeyRef: string): Promise<{ challenge: string; issuer: string }>;
  issueDeviceSession(input: {
    deviceKeyRef: string;
    challenge: string;
    signature: Uint8Array;
  }): Promise<IssuedBrowserDeviceSession>;
  loginNative(input: {
    deviceSession: string;
    loginId: string;
    password: string;
  }): Promise<{ userRef: string }>;
  logoutNative(deviceSession: string): Promise<void>;
}

export interface NativeRegistrationHost extends AuthDeviceSessionHost {
  requestNativeRegistrationOtp(input: { deviceSession: string; loginId: string }): Promise<{ queued: boolean; expiresIn: number }>;
  registerNative(input: {
    deviceSession: string;
    loginId: string;
    loginIdKind: 'email';
    password: string;
    otp: string;
  }): Promise<{ userRef: string; username: string }>;
}

export interface NativeOtpLoginHost extends AuthDeviceSessionHost {
  requestNativeLoginOtp(input: { deviceSession: string; loginId: string }): Promise<{ queued: boolean; expiresIn: number }>;
  loginNativeWithOtp(input: { deviceSession: string; loginId: string; otp: string }): Promise<{ userRef: string }>;
}

export interface NativeLoginInput {
  loginId: string;
  password: string;
  device: BrowserDeviceMetadata;
}

export interface ProvenDeviceSession extends BrowserDeviceIdentity, IssuedBrowserDeviceSession {
  deviceKeyRef: string;
}

export interface AuthenticatedDeviceSession extends ProvenDeviceSession {
  userRef: string;
}

export interface PendingEmailOtp {
  device: ProvenDeviceSession;
  loginId: string;
  otpExpiresIn: number;
}

export type PendingNativeRegistration = PendingEmailOtp;

export interface NativeEmailOtpRequired extends Pick<PendingEmailOtp, 'device' | 'loginId'> {
  kind: 'email-otp';
}

/** Carries only public Auth status and code, leaving credentials out of the error metadata. */
export class AuthHostError extends Error {
  /** Records the public Auth error outcome. */
  constructor(message: string, readonly status: number, readonly code?: number) { super(message); this.name = 'AuthHostError'; }
}

/** Signals that Auth confirmed the login but the browser could not read its receipt. */
export class AuthLoginReceiptInterrupted extends Error {
  /** Preserves the public timeout message, and records no credentials or account details. */
  constructor(timedOut: boolean) {
    super(timedOut ? '身份服务响应超时，请重试。' : '身份服务响应中断，请重试。');
    this.name = timedOut ? 'TimeoutError' : 'AuthLoginReceiptInterrupted';
  }
}

/** Keeps the retry for an unconfirmed retirement in memory until the browser can release its device. */
export class NativeLoginCleanupPending extends Error {
  /** Retries retirement of the original session without replaying account credentials. */
  constructor(readonly retry: () => Promise<void>) {
    super('暂时无法确认已结束刚才的登录，请重试。');
    this.name = 'NativeLoginCleanupPending';
  }
}

/** Runs Auth device registration, challenge proof and native account binding in order. */
export async function loginWithNativeAccount(
  host: AuthDeviceSessionHost,
  deviceIdentity: BrowserDeviceIdentity,
  input: NativeLoginInput,
): Promise<AuthenticatedDeviceSession> {
  const session = await provePasswordDevice(host, deviceIdentity, input);
  return bindNativeWithPassword(host, session, input);
}

/** Keeps the proven session available for the email OTP continuation when Auth requires it. */
export async function attemptNativePasswordLogin(
  host: AuthDeviceSessionHost,
  deviceIdentity: BrowserDeviceIdentity,
  input: NativeLoginInput,
): Promise<AuthenticatedDeviceSession | NativeEmailOtpRequired> {
  const device = await provePasswordDevice(host, deviceIdentity, input);
  try {
    return await bindNativeWithPassword(host, device, input);
  } catch (cause) {
    if (cause instanceof AuthHostError && cause.status === 401 && cause.code === 1104 && input.loginId.includes('@')) {
      return { kind: 'email-otp', device, loginId: input.loginId.trim() };
    }
    if (cause instanceof AuthLoginReceiptInterrupted && device.boundToUser === false) {
      const { deviceSession } = device;
      const retire = () => host.logoutNative(deviceSession);
      try { await retire(); }
      catch {
        console.debug('im_unconfirmed_login_cleanup');
        throw new NativeLoginCleanupPending(retire);
      }
    }
    throw cause;
  }
}

/** Rejects empty credentials before requesting device proof. */
async function provePasswordDevice(
  host: AuthDeviceSessionHost, identity: BrowserDeviceIdentity, input: NativeLoginInput,
): Promise<ProvenDeviceSession> {
  if (!input.loginId.trim() || !input.password) {
    throw new Error('login ID and password are required');
  }
  return proveDeviceSession(host, identity, input.device);
}

/** Attempts password binding on an already proven browser device. */
async function bindNativeWithPassword(
  host: AuthDeviceSessionHost, session: ProvenDeviceSession, input: NativeLoginInput,
): Promise<AuthenticatedDeviceSession> {
  const { userRef } = await host.loginNative({
    deviceSession: session.deviceSession,
    loginId: input.loginId.trim(),
    password: input.password,
  });
  if (!userRef) throw new Error('Auth did not bind the device to a user');
  return { ...session, userRef };
}

/** Requests a registration code after proving the browser's device identity. */
export async function beginNativeRegistration(
  host: NativeRegistrationHost,
  identity: BrowserDeviceIdentity,
  input: { loginId: string; device: BrowserDeviceMetadata },
): Promise<PendingNativeRegistration> {
  const loginId = input.loginId.trim();
  if (!loginId) throw new Error('email is required');
  const device = await proveDeviceSession(host, identity, input.device);
  return sendNativeRegistrationOtp(host, { device, loginId });
}

/** Queues a new code on the existing device session and returns the current expiry. */
export async function sendNativeRegistrationOtp(
  host: NativeRegistrationHost,
  target: Pick<PendingNativeRegistration, 'device' | 'loginId'>,
): Promise<PendingNativeRegistration> {
  const receipt = await host.requestNativeRegistrationOtp({ deviceSession: target.device.deviceSession, loginId: target.loginId });
  return pendingEmailOtp(target, receipt);
}

/** Starts a verified device session and requests a code for the native email account. */
export async function beginNativeOtpLogin(
  host: NativeOtpLoginHost,
  identity: BrowserDeviceIdentity,
  input: { loginId: string; device: BrowserDeviceMetadata },
): Promise<PendingEmailOtp> {
  const loginId = input.loginId.trim();
  if (!loginId) throw new Error('email is required');
  const device = await proveDeviceSession(host, identity, input.device);
  return sendNativeLoginOtp(host, { device, loginId });
}

/** Requests a replacement sign-in code on the proven device session. */
export async function sendNativeLoginOtp(
  host: NativeOtpLoginHost,
  target: Pick<PendingEmailOtp, 'device' | 'loginId'>,
): Promise<PendingEmailOtp> {
  const receipt = await host.requestNativeLoginOtp({ deviceSession: target.device.deviceSession, loginId: target.loginId });
  return pendingEmailOtp(target, receipt);
}

/** Checks the public code request receipt before advancing to code entry. */
function pendingEmailOtp(
  target: Pick<PendingEmailOtp, 'device' | 'loginId'>,
  receipt: { queued: boolean; expiresIn: number },
): PendingEmailOtp {
  if (receipt.queued !== true || !Number.isSafeInteger(receipt.expiresIn) || receipt.expiresIn <= 0) {
    throw new Error('Auth returned an invalid OTP receipt');
  }
  return { device: target.device, loginId: target.loginId, otpExpiresIn: receipt.expiresIn };
}

/** Signs into the existing account using the code and the same device session that requested it. */
export async function completeNativeOtpLogin(
  host: NativeOtpLoginHost,
  pending: PendingEmailOtp,
  input: { otp: string },
): Promise<AuthenticatedDeviceSession> {
  if (!/^\d{6}$/.test(input.otp)) throw new Error('code is required');
  const { userRef } = await host.loginNativeWithOtp({
    deviceSession: pending.device.deviceSession,
    loginId: pending.loginId,
    otp: input.otp,
  });
  if (!userRef) throw new Error('Auth did not bind the device to a user');
  return { ...pending.device, userRef };
}

/** Binds the device to the registered account and returns the assigned public username. */
export async function completeNativeRegistration(
  host: NativeRegistrationHost,
  pending: PendingNativeRegistration,
  input: { otp: string; password: string },
): Promise<AuthenticatedDeviceSession & { username: string }> {
  if (!/^\d{6}$/.test(input.otp) || !input.password) throw new Error('code and password are required');
  const { userRef, username } = await host.registerNative({
    deviceSession: pending.device.deviceSession,
    loginId: pending.loginId,
    loginIdKind: 'email',
    password: input.password,
    otp: input.otp,
  });
  if (!userRef || !/^(?=.*[a-z])(?=.*[0-9])[a-z0-9]{16}$/.test(username)) {
    throw new Error('Auth did not return a valid registered identity');
  }
  return { ...pending.device, userRef, username };
}

/** Shares device registration, Ed25519 proof and short-lived session issuance across account flows. */
async function proveDeviceSession(
  host: AuthDeviceSessionHost,
  deviceIdentity: BrowserDeviceIdentity,
  metadata: BrowserDeviceMetadata,
): Promise<ProvenDeviceSession> {
  const { signer: deviceSigner } = deviceIdentity;
  if (deviceSigner.publicKey.length !== 32) {
    throw new Error('Ed25519 device public key must be 32 bytes');
  }

  const { deviceKeyRef } = await host.registerDevice(deviceSigner.publicKey, metadata);
  if (!deviceKeyRef) throw new Error('Auth did not return a device key reference');

  const challenge = await host.requestChallenge(deviceKeyRef);
  const challengeBytes = decodeBase64Url(challenge.challenge);
  let issuer: URL;
  try {
    issuer = new URL(challenge.issuer);
  } catch {
    throw new Error('Auth challenge is malformed');
  }
  const localHttp = issuer.protocol === 'http:' && ['localhost', '127.0.0.1', '[::1]'].includes(issuer.hostname);
  if (challengeBytes.length !== 32 || (issuer.protocol !== 'https:' && !localHttp)) {
    throw new Error('Auth challenge is malformed');
  }

  const issuerBytes = new TextEncoder().encode(challenge.issuer);
  const signingInput = new Uint8Array(challengeBytes.length + issuerBytes.length);
  signingInput.set(challengeBytes);
  signingInput.set(issuerBytes, challengeBytes.length);
  const signature = await deviceSigner.sign(signingInput);
  if (signature.length !== 64) throw new Error('device proof must be 64 bytes');

  const session = await host.issueDeviceSession({
    deviceKeyRef,
    challenge: challenge.challenge,
    signature,
  });
  if (!session.deviceSession || session.expiresIn <= 0) {
    throw new Error('Auth returned an invalid device session');
  }

  return { ...deviceIdentity, deviceKeyRef, deviceSession: session.deviceSession, expiresIn: session.expiresIn,
    ...(typeof session.boundToUser === 'boolean' && { boundToUser: session.boundToUser }) };
}

/** Revokes the native account's current device session through Auth. */
export async function logoutNativeAccount(
  host: AuthDeviceSessionHost,
  deviceSession: string,
): Promise<void> {
  if (!deviceSession) throw new Error('device session is required');
  await host.logoutNative(deviceSession);
}

/** Decodes the unpadded base64url values returned by Auth. */
function decodeBase64Url(value: string): Uint8Array {
  if (!/^[A-Za-z0-9_-]+$/.test(value)) throw new Error('Auth challenge is malformed');
  const base64 = value.replace(/-/g, '+').replace(/_/g, '/');
  const binary = atob(base64.padEnd(Math.ceil(base64.length / 4) * 4, '='));
  return Uint8Array.from(binary, (character) => character.charCodeAt(0));
}
