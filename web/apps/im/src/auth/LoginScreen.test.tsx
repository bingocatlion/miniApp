import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { LoginScreen } from './LoginScreen';
import { AuthHostError } from './httpAuthDeviceSessionHost';

const { createKeys } = vi.hoisted(() => ({ createKeys: vi.fn() }));
vi.mock('./storedDeviceKeys', () => ({ getOrCreateBrowserDeviceKeys: createKeys }));

describe('LoginScreen', () => {
  it('should_open_the_same_origin_email_otp_flow_after_auth_requires_a_code', async () => {
    const keys = { deviceId: 'otp-device', signer: { publicKey: new Uint8Array(32), sign: vi.fn() }, noisePrivateKey: new Uint8Array(32) };
    createKeys.mockResolvedValue(keys);
    const loginId = 'alice@example.test';
    const pending = { device: { ...keys, deviceKeyRef: 'device-ref', deviceSession: 'mpdv_recovery', expiresIn: 3600 }, loginId, otpExpiresIn: 600 };
    const recovered = { ...pending.device, userRef: 'mp_usr_recovered' };
    const authenticate = vi.fn(async () => { throw new AuthHostError('OTP required', 401, 1104); });
    const otpLogin = { begin: vi.fn(async () => pending), resume: vi.fn(), resend: vi.fn(), complete: vi.fn(async () => recovered), cancel: vi.fn() };
    const host = { registerDevice: vi.fn(), requestChallenge: vi.fn(), issueDeviceSession: vi.fn(), loginNative: vi.fn(), logoutNative: vi.fn() };
    const onAuthenticated = vi.fn();
    render(<LoginScreen host={host} onAuthenticated={onAuthenticated} authenticate={authenticate} otpLogin={otpLogin} />);

    fireEvent.change(screen.getByLabelText('账号'), { target: { value: loginId } });
    fireEvent.change(screen.getByLabelText('密码'), { target: { value: 'fixture-only' } });
    fireEvent.click(screen.getByRole('button', { name: /^登录$/ }));
    await screen.findByRole('heading', { name: '验证码登录' });
    expect(screen.getByLabelText('邮箱')).toHaveValue(loginId);
    expect(otpLogin.begin).not.toHaveBeenCalled();
    expect(onAuthenticated).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: '获取验证码' }));
    fireEvent.change(await screen.findByLabelText('验证码'), { target: { value: '012345' } });
    expect(screen.queryByLabelText('设置密码')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: '验证并登录' }));
    await waitFor(() => expect(onAuthenticated).toHaveBeenCalledWith(recovered));
    expect(otpLogin.begin).toHaveBeenCalledWith(keys, loginId);
    expect(otpLogin.complete).toHaveBeenCalledWith(pending, { otp: '012345' });
  });

  it('should_release_the_proven_device_when_the_user_leaves_required_otp_before_requesting_a_code', async () => {
    const keys = { deviceId: 'waiting-device', signer: { publicKey: new Uint8Array(32), sign: vi.fn() }, noisePrivateKey: new Uint8Array(32).fill(7) };
    createKeys.mockResolvedValue(keys);
    const required = { kind: 'email-otp' as const, loginId: 'alice@example.test', device: { ...keys, deviceKeyRef: 'device-ref', deviceSession: 'mpdv_waiting', expiresIn: 3600 } };
    const otpLogin = { begin: vi.fn(), resume: vi.fn(), resend: vi.fn(), complete: vi.fn(), cancel: vi.fn(async () => undefined) };
    const host = { registerDevice: vi.fn(), requestChallenge: vi.fn(), issueDeviceSession: vi.fn(), loginNative: vi.fn(), logoutNative: vi.fn() };
    render(<LoginScreen host={host} authenticate={async () => required} onAuthenticated={vi.fn()} otpLogin={otpLogin} />);
    fireEvent.change(screen.getByLabelText('账号'), { target: { value: required.loginId } });
    fireEvent.change(screen.getByLabelText('密码'), { target: { value: 'local_password' } });
    fireEvent.click(screen.getByRole('button', { name: /^登录$/ }));
    await screen.findByRole('heading', { name: '验证码登录' });
    expect(screen.getByLabelText('邮箱')).toHaveAttribute('readonly');
    fireEvent.click(screen.getByRole('button', { name: '返回登录' }));
    await screen.findByRole('heading', { name: '登录消息' });
    expect(otpLogin.resume).not.toHaveBeenCalled();
    expect(otpLogin.cancel).toHaveBeenCalledOnce();
    expect(required.device.deviceSession).toBe('');
    expect(required.device.noisePrivateKey.every((byte) => byte === 0)).toBe(true);
  });

  it('should_request_a_replacement_code_on_the_same_device_and_release_the_pending_registration_on_return', async () => {
    const keys = { deviceId: 'browser-device', signer: { publicKey: new Uint8Array(32), sign: vi.fn() }, noisePrivateKey: new Uint8Array(32).fill(7) };
    createKeys.mockResolvedValue(keys);
    const pending = { device: { ...keys, deviceKeyRef: 'device-ref', deviceSession: 'mpdv_registration', expiresIn: 86_400 }, loginId: 'new@example.test', otpExpiresIn: 600 };
    const registration = {
      begin: vi.fn(async () => pending),
      resend: vi.fn(async () => pending),
      complete: vi.fn(),
      cancel: vi.fn(async () => undefined),
    };
    const host = { registerDevice: vi.fn(), requestChallenge: vi.fn(), issueDeviceSession: vi.fn(), loginNative: vi.fn(), logoutNative: vi.fn() };
    render(<LoginScreen host={host} onAuthenticated={vi.fn()} registration={registration} />);

    fireEvent.click(screen.getByRole('button', { name: '注册账号' }));
    fireEvent.change(screen.getByLabelText('邮箱'), { target: { value: pending.loginId } });
    fireEvent.click(screen.getByRole('button', { name: '获取验证码' }));
    const code = await screen.findByLabelText('验证码');
    fireEvent.change(code, { target: { value: '012345' } });
    fireEvent.click(screen.getByRole('button', { name: '重新获取验证码' }));

    await waitFor(() => expect(code).toHaveValue(''));
    expect(registration.resend).toHaveBeenCalledWith(pending);
    expect(registration.begin).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole('button', { name: '返回登录' }));
    await screen.findByRole('heading', { name: '登录消息' });
    expect(registration.cancel).toHaveBeenCalledOnce();
    expect(pending.device.deviceSession).toBe('');
    expect(pending.device.noisePrivateKey.every((byte) => byte === 0)).toBe(true);
  });

  it('should_delegate_authentication_to_the_page_session_owner_before_publishing_the_session', async () => {
    const keys = { deviceId:'device', signer:{publicKey:new Uint8Array(32),sign:vi.fn()}, noisePrivateKey:new Uint8Array(32) };
    createKeys.mockResolvedValue(keys);
    const session = {...keys,deviceKeyRef:'device-ref',deviceSession:'mpdv_test',expiresIn:60,userRef:'mp_usr_test'};
    const authenticate = vi.fn(async () => session);
    const onAuthenticated = vi.fn();
    const host = {registerDevice:vi.fn(),requestChallenge:vi.fn(),issueDeviceSession:vi.fn(),loginNative:vi.fn(),logoutNative:vi.fn()};
    const props = {host,onAuthenticated,authenticate};
    render(<LoginScreen {...props} />);
    fireEvent.change(screen.getByLabelText('账号'),{target:{value:'alice'}});
    fireEvent.change(screen.getByLabelText('密码'),{target:{value:'secret'}});
    fireEvent.click(screen.getByRole('button',{name:'登录'}));
    await waitFor(() => expect(authenticate).toHaveBeenCalledWith(keys,{loginId:'alice',password:'secret',device:{id:'device',platform:'web',sdkVersion:'0.1.0'}}));
    expect(onAuthenticated).toHaveBeenCalledWith(session);
    expect(host.registerDevice).not.toHaveBeenCalled();
    expect(screen.getByLabelText('密码')).toHaveValue('');
  });
  it('should_complete_auth_and_clear_the_password_from_the_form', async () => {
    const onAuthenticated = vi.fn();
    const host = {
      registerDevice: vi.fn(async () => ({ deviceKeyRef: 'device-ref' })),
      requestChallenge: vi.fn(async () => ({
        challenge: btoa(String.fromCharCode(...new Uint8Array(32).fill(1))).replace(/=/g, ''),
        issuer: 'https://auth.example.test',
      })),
      issueDeviceSession: vi.fn(async () => ({ deviceSession: 'mpdv_test', expiresIn: 86_400 })),
      loginNative: vi.fn(async () => ({ userRef: 'mp_usr_test' })),
      logoutNative: vi.fn(async () => undefined),
    };
    const keys = {
      deviceId: 'browser-device',
      signer: { publicKey: new Uint8Array(32), sign: vi.fn(async () => new Uint8Array(64)) },
      noisePrivateKey: new Uint8Array(32),
    };
    createKeys.mockResolvedValue(keys);
    render(<LoginScreen host={host} onAuthenticated={onAuthenticated} />);
    fireEvent.change(screen.getByLabelText('账号'), { target: { value: 'alice' } });
    fireEvent.change(screen.getByLabelText('密码'), { target: { value: 'secret' } });

    fireEvent.click(screen.getByRole('button', { name: '登录' }));

    await waitFor(() => expect(onAuthenticated).toHaveBeenCalledWith(expect.objectContaining({
      ...keys,
      deviceSession: 'mpdv_test',
      expiresIn: 86_400,
      userRef: 'mp_usr_test',
    })));
    expect(host.loginNative).toHaveBeenCalledWith({
      deviceSession: 'mpdv_test', loginId: 'alice', password: 'secret',
    });
    expect(screen.getByLabelText('密码')).toHaveValue('');
  });

  it('should_show_auth_failures_and_clear_the_password', async () => {
    const host = {
      registerDevice: vi.fn(async () => { throw new Error('invalid credentials'); }),
      requestChallenge: vi.fn(),
      issueDeviceSession: vi.fn(),
      loginNative: vi.fn(),
      logoutNative: vi.fn(),
    };
    createKeys.mockResolvedValue({
      deviceId: 'browser-device',
      signer: { publicKey: new Uint8Array(32), sign: vi.fn() },
      noisePrivateKey: new Uint8Array(32),
    });
    render(<LoginScreen host={host} onAuthenticated={vi.fn()} />);
    fireEvent.change(screen.getByLabelText('账号'), { target: { value: 'alice' } });
    fireEvent.change(screen.getByLabelText('密码'), { target: { value: 'secret' } });

    fireEvent.click(screen.getByRole('button', { name: '登录' }));

    expect(await screen.findByRole('alert')).toHaveTextContent('invalid credentials');
    expect(screen.getByLabelText('密码')).toHaveValue('');
  });
});
