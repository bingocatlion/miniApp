import { useState } from 'react';
import { Button } from '@astryxdesign/core';
import { getOrCreateBrowserDeviceKeys } from './storedDeviceKeys';
import type { AuthenticatedDeviceSession, AuthDeviceSessionHost, BrowserDeviceIdentity, NativeEmailOtpRequired, NativeLoginInput } from './identityHost';
import { loginWithNativeAccount } from './identityHost';
import { EmailOtpScreen, type LoginOtpActions, type RegistrationActions } from './EmailOtpScreen';
import { AuthHostError } from './httpAuthDeviceSessionHost';

export interface LoginScreenProps {
  host: AuthDeviceSessionHost;
  onAuthenticated(session: AuthenticatedDeviceSession): void;
  authenticate?(identity: BrowserDeviceIdentity, input: NativeLoginInput): Promise<AuthenticatedDeviceSession | NativeEmailOtpRequired>;
  registration?: RegistrationActions;
  otpLogin?: LoginOtpActions;
}

/** Signs in through the same-origin Auth host without retaining the password. */
export function LoginScreen({ host, onAuthenticated, authenticate, registration, otpLogin }: LoginScreenProps) {
  const [loginId, setLoginId] = useState('');
  const [password, setPassword] = useState('');
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [error, setError] = useState('');
  const [view, setView] = useState<'password' | 'register' | 'email-login'>('password');
  const [requiredOtp, setRequiredOtp] = useState<NativeEmailOtpRequired | null>(null);
  const email = loginId.includes('@') ? loginId.trim() : '';

  const submit = async (event: React.FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    setIsSubmitting(true);
    setError('');
    try {
      const keys = await getOrCreateBrowserDeviceKeys();
      const login = authenticate ?? ((identity: BrowserDeviceIdentity, input: NativeLoginInput) => loginWithNativeAccount(host, identity, input));
      const session = await login(keys, {
        loginId,
        password,
        device: { id: keys.deviceId, platform: 'web', sdkVersion: '0.1.0' },
      });
      setPassword('');
      if ('kind' in session && otpLogin) {
        setRequiredOtp(session);
        setView('email-login');
        return;
      }
      if ('kind' in session) throw new Error('当前登录入口需要邮箱验证码。');
      onAuthenticated(session);
    } catch (cause) {
      setPassword('');
      if (otpLogin && email && cause instanceof AuthHostError && cause.status === 401 && cause.code === 1104) {
        setView('email-login');
      } else {
        setError(cause instanceof Error ? cause.message : '登录失败，请重试。');
      }
    } finally {
      setIsSubmitting(false);
    }
  };

  if (registration && view === 'register') {
    return <EmailOtpScreen mode="register" actions={registration} onAuthenticated={onAuthenticated} onBack={() => setView('password')} />;
  }
  if (otpLogin && view === 'email-login') {
    return <EmailOtpScreen mode="login" initialEmail={email} required={requiredOtp} actions={otpLogin} onAuthenticated={onAuthenticated}
      onBack={() => { setRequiredOtp(null); setView('password'); }} />;
  }

  return (
    <section className="login-panel" aria-labelledby="login-heading">
      <p className="eyebrow">SECURE DEVICE SIGN-IN</p>
      <h2 id="login-heading">登录消息</h2>
      <p>设备密钥保存在当前浏览器中；登录凭据只发送到本机配置的身份宿主。</p>
      <form className="login-form" onSubmit={submit}>
        <label>
          账号
          <input
            autoComplete="username"
            name="username"
            onChange={(event) => setLoginId(event.currentTarget.value)}
            required
            value={loginId}
          />
        </label>
        <label>
          密码
          <input
            autoComplete="current-password"
            name="password"
            onChange={(event) => setPassword(event.currentTarget.value)}
            required
            type="password"
            value={password}
          />
        </label>
        {error && <p className="login-error" role="alert">{error}</p>}
        <Button
          label={isSubmitting ? '正在登录…' : '登录'}
          type="submit"
          variant="primary"
          isDisabled={isSubmitting}
        />
        {otpLogin && <Button label="使用邮箱验证码" type="button" variant="secondary" isDisabled={isSubmitting}
          onClick={() => { setPassword(''); setError(''); setView('email-login'); }} />}
        {registration && <Button label="注册账号" type="button" variant="secondary" isDisabled={isSubmitting}
          onClick={() => { setPassword(''); setError(''); setView('register'); }} />}
      </form>
    </section>
  );
}
