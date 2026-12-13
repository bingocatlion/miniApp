import { describe, expect, it, vi } from 'vitest';
import * as identity from './identityHost';
import { HttpAuthDeviceSessionHost } from './httpAuthDeviceSessionHost';

const { loginWithNativeAccount } = identity;

const challengeBytes = Uint8Array.from({ length: 32 }, (_, index) => index + 1);
const challenge = btoa(String.fromCharCode(...challengeBytes)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=/g, '');

it('should_keep_the_proven_device_session_when_password_login_requires_email_confirmation', async () => {
  const responses = [
    Response.json({ deviceKeyRef: 'key' }),
    Response.json({ challenge, issuer: 'https://auth.example.test' }),
    Response.json({ deviceSession: 'mpdv_proven', expiresIn: 3600 }),
    Response.json({ error: 'OTP is required', code: 1104 }, { status: 401 }),
    Response.json({ queued: true, expiresIn: 600 }),
    Response.json({ userRef: 'mp_usr_recovered' }),
  ];
  const fetchMock = vi.fn(async (_path: string, _input: RequestInit) => responses.shift()!);
  vi.stubGlobal('fetch', fetchMock);
  try {
    const host = new HttpAuthDeviceSessionHost();
    const signer = { publicKey: new Uint8Array(32), sign: vi.fn(async () => new Uint8Array(64)) };
    const loginId = 'alice@example.test';
    const deviceIdentity = { deviceId: 'otp-device', signer, noisePrivateKey: new Uint8Array(32) };
    const required = await identity.attemptNativePasswordLogin(host, deviceIdentity, {
      loginId, password: 'test_password', device: { id: deviceIdentity.deviceId, platform: 'web', sdkVersion: '0.1.0' },
    });
    if (!('kind' in required)) throw new Error('Auth should require email OTP');
    expect(required.kind).toBe('email-otp');
    expect(required.device.deviceSession).toBe('mpdv_proven');
    expect(required).not.toHaveProperty('password');
    const pending = await identity.sendNativeLoginOtp(host, required);
    const restored = await identity.completeNativeOtpLogin(host, pending, { otp: '012345' });
    expect(restored.userRef).toBe('mp_usr_recovered');
    expect(signer.sign).toHaveBeenCalledOnce();
    expect(fetchMock.mock.calls.slice(3).map(([path, request]) => ({ path, body: JSON.parse(String(request.body)) }))).toEqual([
      { path: '/api/im-auth/sessions/native-login', body: { deviceSession: 'mpdv_proven', loginId, password: 'test_password' } },
      { path: '/api/im-auth/sessions/native-otp', body: { deviceSession: 'mpdv_proven', loginId, purpose: 'login' } },
      { path: '/api/im-auth/sessions/native-login', body: { deviceSession: 'mpdv_proven', loginId, otp: '012345' } },
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});

it.each([true, undefined])('should preserve an existing or unknown binding after an interrupted login receipt (%s)', async (boundToUser) => {
  const deviceSession = 'mpdv_proven';
  const responses = [
    Response.json({ deviceKeyRef: 'key' }),
    Response.json({ challenge, issuer: 'https://auth.example.test' }),
    Response.json({ deviceSession, expiresIn: 3600, boundToUser }),
    new Response('{"userRef":', { status: 200 }),
  ];
  const fetchMock = vi.fn(async (_path: string, _input: RequestInit) => responses.shift()!);
  vi.stubGlobal('fetch', fetchMock);
  try {
    const deviceIdentity = { deviceId: 'existing-device',
      signer: { publicKey: new Uint8Array(32), sign: async () => new Uint8Array(64) }, noisePrivateKey: new Uint8Array(32) };
    await expect(identity.attemptNativePasswordLogin(new HttpAuthDeviceSessionHost(), deviceIdentity, {
      loginId: 'alice@example.test', password: 'test_password',
      device: { id: deviceIdentity.deviceId, platform: 'web', sdkVersion: '0.1.0' },
    })).rejects.toThrow('身份服务响应中断，请重试。');
    expect(fetchMock.mock.calls.map(([path]) => path)).toEqual([
      '/api/im-auth/devices', '/api/im-auth/devices/key/challenge', '/api/im-auth/sessions', '/api/im-auth/sessions/native-login',
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});

it('should_request_and_complete_registration_under_the_same_proven_device_session', async () => {
  const responses = [
    { deviceKeyRef: 'device-ref' },
    { challenge, issuer: 'https://auth.example.test' },
    { deviceSession: 'mpdv_registration', expiresIn: 86_400 },
    { queued: true, expiresIn: 600 },
    { userRef: 'mp_usr_registered', username: 'r51ea720246d1e44' },
  ];
  const fetchMock = vi.fn(async (_path: string, _input: RequestInit) => Response.json(responses.shift()));
  vi.stubGlobal('fetch', fetchMock);
  try {
    const host = new HttpAuthDeviceSessionHost();
    const sign = vi.fn(async () => new Uint8Array(64));
    const deviceIdentity = { deviceId: 'signup-device', signer: { publicKey: new Uint8Array(32), sign }, noisePrivateKey: new Uint8Array(32) };
    const pending = await identity.beginNativeRegistration(host, deviceIdentity, {
      loginId: ' new@example.test ',
      device: { id: deviceIdentity.deviceId, platform: 'web', sdkVersion: '0.1.0' },
    });
    expect(pending.otpExpiresIn).toBe(600);
    expect(sign).toHaveBeenCalledTimes(1);
    const session = await identity.completeNativeRegistration(host, pending, { otp: '012345', password: 'test_password' });
    expect(session).toMatchObject({ deviceId: 'signup-device', deviceSession: 'mpdv_registration',
      userRef: 'mp_usr_registered', username: 'r51ea720246d1e44' });
    expect(session).not.toHaveProperty('password');
    expect(session).not.toHaveProperty('otp');
    const requests = fetchMock.mock.calls.slice(3).map(([path, request]) => ({ path, body: JSON.parse(String(request.body)) }));
    expect(requests).toEqual([
      { path: '/api/im-auth/sessions/native-otp', body: { deviceSession: 'mpdv_registration', loginId: 'new@example.test', purpose: 'register' } },
      { path: '/api/im-auth/sessions/native-register', body: { deviceSession: 'mpdv_registration', loginId: 'new@example.test', loginIdKind: 'email', password: 'test_password', otp: '012345' } },
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});

describe('loginWithNativeAccount', () => {
  it('should_register_sign_and_bind_the_browser_device_before_returning_a_session', async () => {
    const calls: string[] = [];
    const sign = vi.fn(async (input: Uint8Array) => {
      calls.push(`sign:${Array.from(input).join(',')}`);
      return new Uint8Array(64).fill(9);
    });
    const deviceIdentity = {
      deviceId: 'browser-device',
      signer: { publicKey: new Uint8Array(32).fill(4), sign },
      noisePrivateKey: new Uint8Array(32).fill(5),
    };
    const host = {
      registerDevice: vi.fn(async () => {
        calls.push('register');
        return { deviceKeyRef: 'device-ref' };
      }),
      requestChallenge: vi.fn(async () => {
        calls.push('challenge');
        return { challenge, issuer: 'http://127.0.0.1:8080' };
      }),
      issueDeviceSession: vi.fn(async () => {
        calls.push('session');
        return { deviceSession: 'mpdv_short-lived', expiresIn: 86_400 };
      }),
      loginNative: vi.fn(async () => {
        calls.push('login');
        return { userRef: 'mp_usr_test' };
      }),
      logoutNative: vi.fn(async () => undefined),
    };

    const result = await loginWithNativeAccount(host, deviceIdentity, {
      loginId: 'alice@example.test',
      password: 'test-secret',
      device: { id: 'browser-device', platform: 'web', sdkVersion: '0.1.0' },
    });

    expect(Array.from(sign.mock.calls[0][0])).toEqual([
      ...challengeBytes, ...new TextEncoder().encode('http://127.0.0.1:8080'),
    ]);
    expect(calls).toEqual(['register', 'challenge', expect.stringMatching(/^sign:/), 'session', 'login']);
    expect(result).toEqual({
      ...deviceIdentity,
      deviceKeyRef: 'device-ref',
      deviceSession: 'mpdv_short-lived',
      expiresIn: 86_400,
      userRef: 'mp_usr_test',
    });
    expect(JSON.stringify(result)).not.toContain('test-secret');
  });

  it('should_stop_before_issuing_a_session_when_auth_rejects_the_device_proof', async () => {
    const sign = vi.fn(async () => new Uint8Array([1]));
    const host = {
      registerDevice: vi.fn(async () => ({ deviceKeyRef: 'device-ref' })),
      requestChallenge: vi.fn(async () => ({ challenge, issuer: 'https://auth.example.test' })),
      issueDeviceSession: vi.fn(async () => ({ deviceSession: 'mpdv_test', expiresIn: 1 })),
      loginNative: vi.fn(async () => ({ userRef: 'mp_usr_test' })),
      logoutNative: vi.fn(async () => undefined),
    };

    await expect(loginWithNativeAccount(host, {
      deviceId: 'browser-device',
      signer: { publicKey: new Uint8Array(32), sign },
      noisePrivateKey: new Uint8Array(32),
    }, {
      loginId: 'alice',
      password: 'secret',
      device: { id: 'browser-device', platform: 'web', sdkVersion: '0.1.0' },
    })).rejects.toThrow('device proof must be 64 bytes');
    expect(host.issueDeviceSession).not.toHaveBeenCalled();
    expect(host.loginNative).not.toHaveBeenCalled();
  });

  it('should_reject_malformed_auth_challenges_without_signing', async () => {
    const sign = vi.fn();
    const host = {
      registerDevice: vi.fn(async () => ({ deviceKeyRef: 'device-ref' })),
      requestChallenge: vi.fn(async () => ({ challenge: '***', issuer: 'https://auth.example.test' })),
      issueDeviceSession: vi.fn(),
      loginNative: vi.fn(),
      logoutNative: vi.fn(),
    };

    await expect(loginWithNativeAccount(host, {
      deviceId: 'browser-device',
      signer: { publicKey: new Uint8Array(32), sign },
      noisePrivateKey: new Uint8Array(32),
    }, {
      loginId: 'alice',
      password: 'secret',
      device: { id: 'browser-device', platform: 'web', sdkVersion: '0.1.0' },
    })).rejects.toThrow('Auth challenge is malformed');
    expect(sign).not.toHaveBeenCalled();
  });
});
