import { useState, type FormEvent } from 'react';
import { Button } from '@astryxdesign/core';
import { AuthHostError } from './httpAuthDeviceSessionHost';
import type { AuthenticatedDeviceSession, BrowserDeviceIdentity, NativeEmailOtpRequired, PendingEmailOtp } from './identityHost';
import { getOrCreateBrowserDeviceKeys } from './storedDeviceKeys';

interface EmailOtpActions {
  begin(identity: BrowserDeviceIdentity, email: string): Promise<PendingEmailOtp>;
  resend(pending: PendingEmailOtp): Promise<PendingEmailOtp>;
  cancel(): Promise<void>;
}

export interface RegistrationActions extends EmailOtpActions {
  complete(pending: PendingEmailOtp, input: { otp: string; password: string }): Promise<AuthenticatedDeviceSession>;
}

export interface LoginOtpActions extends EmailOtpActions {
  resume(required: NativeEmailOtpRequired): Promise<PendingEmailOtp>;
  complete(pending: PendingEmailOtp, input: { otp: string }): Promise<AuthenticatedDeviceSession>;
}

type OtpOperation = 'request' | 'verify' | 'resend' | 'back';

type Props = ({ mode: 'register'; actions: RegistrationActions } |
  { mode: 'login'; actions: LoginOtpActions; initialEmail: string; required?: NativeEmailOtpRequired | null }) & {
  onAuthenticated(session: AuthenticatedDeviceSession): void;
  onBack(): void;
};

/** Collects email and verifies the purpose-specific code on the same browser device. */
export function EmailOtpScreen(props: Props) {
  const { actions, onAuthenticated, onBack, mode } = props;
  const registration = mode === 'register';
  const required = props.mode === 'login' ? props.required : null;
  const [email, setEmail] = useState(props.mode === 'login' ? props.required?.loginId ?? props.initialEmail : '');
  const [otp, setOtp] = useState('');
  const [password, setPassword] = useState('');
  const [pending, setPending] = useState<PendingEmailOtp | null>(null);
  const [working, setWorking] = useState<OtpOperation | null>(null);
  const [error, setError] = useState('');
  const busy = working !== null;

  /** Keeps the email steps and the return action mutually exclusive in this view. */
  const run = async (kind: OtpOperation, operation: () => Promise<void>) => {
    if (busy) return;
    setWorking(kind);
    setError('');
    try { await operation(); }
    catch (cause) { setError(otpError(cause, kind)); }
    finally { setWorking(null); }
  };

  /** Requests the code before accepting verification input. */
  const requestOtp = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    void run('request', async () => {
      if (props.mode === 'login' && props.required) {
        setPending(await props.actions.resume(props.required));
        return;
      }
      const identity = await getOrCreateBrowserDeviceKeys();
      setPending(await actions.begin(identity, email.trim()));
    });
  };

  /** Clears the verification form on submit and opens IM only after a successful binding. */
  const confirm = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!pending) return;
    void run('verify', async () => {
      setOtp('');
      setPassword('');
      const session = props.mode === 'register'
        ? await props.actions.complete(pending, { otp, password })
        : await props.actions.complete(pending, { otp });
      onAuthenticated(session);
    });
  };

  /** Requests a replacement code without issuing a second device session. */
  const resend = () => {
    if (!pending) return;
    void run('resend', async () => {
      setPending(await actions.resend(pending));
      setOtp('');
    });
  };

  /** Discards the pending credential and releases device ownership before returning to login. */
  const back = () => {
    void run('back', async () => {
      const device = (pending ?? required)?.device;
      if (device) {
        await actions.cancel();
        device.noisePrivateKey.fill(0);
        device.deviceSession = '';
      }
      onBack();
    });
  };

  const confirmationLabel = registration
    ? (working === 'verify' ? '正在注册…' : '完成注册')
    : (working === 'verify' ? '正在验证…' : '验证并登录');
  return <section className="login-panel" aria-labelledby="login-heading">
    <h2 id="login-heading">{registration ? '注册账号' : '验证码登录'}</h2>
    {pending && <p role="status">已为 {pending.loginId} 请求验证码，请查收邮件。</p>}
    <form className="login-form" key={pending ? 'verify' : 'email'} onSubmit={pending ? confirm : requestOtp}>
      {pending ? <>
        <label>验证码<input autoFocus autoComplete="one-time-code" name="otp" inputMode="numeric" pattern="[0-9]{6}"
          maxLength={6} required value={otp} disabled={busy} onChange={(event) => setOtp(event.currentTarget.value)} /></label>
        {registration && <label>设置密码<input autoComplete="new-password" name="password" type="password" minLength={8} maxLength={1024}
          required value={password} disabled={busy} onChange={(event) => setPassword(event.currentTarget.value)} /></label>}
      </> : <label>邮箱<input autoFocus autoComplete="email" name="email" type="email" maxLength={254}
        required value={email} disabled={busy} readOnly={!!required} onChange={(event) => setEmail(event.currentTarget.value)} /></label>}
      {error && <p className="login-error" role="alert">{error}</p>}
      <Button label={pending ? confirmationLabel : (working === 'request' ? '正在请求…' : '获取验证码')}
        type="submit" variant="primary" isDisabled={busy} />
      {pending && <Button label={working === 'resend' ? '正在请求…' : '重新获取验证码'} type="button" variant="secondary" isDisabled={busy} onClick={resend} />}
      <Button label="返回登录" type="button" variant="secondary" isDisabled={busy} onClick={back} />
    </form>
  </section>;
}

/** Gives users a direct recovery action for common OTP rejections. */
function otpError(cause: unknown, kind: OtpOperation): string {
  if (cause instanceof AuthHostError) {
    if (cause.status === 401) return kind === 'verify'
      ? '验证码无效或已过期，请检查验证码或重新获取。' : '设备授权已失效，请返回登录后重试。';
    if (cause.status === 409) return '该邮箱已有账号，请返回登录。';
    if (cause.status === 429) return kind === 'verify' ? '验证次数过多，请稍后重试。' : '验证码请求过于频繁，请稍后重试。';
  }
  return cause instanceof Error ? cause.message : '操作失败，请重试。';
}
