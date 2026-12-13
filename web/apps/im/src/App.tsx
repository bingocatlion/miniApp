import { useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { Button } from '@astryxdesign/core';
import { LoginScreen } from './auth/LoginScreen';
import { HttpAuthDeviceSessionHost } from './auth/httpAuthDeviceSessionHost';
import {
  attemptNativePasswordLogin, beginNativeOtpLogin, beginNativeRegistration, completeNativeOtpLogin, completeNativeRegistration,
  logoutNativeAccount, NativeLoginCleanupPending, sendNativeLoginOtp, sendNativeRegistrationOtp,
} from './auth/identityHost';
import type { AuthenticatedDeviceSession, BrowserDeviceIdentity, NativeLoginInput } from './auth/identityHost';
import type { LoginOtpActions, RegistrationActions } from './auth/EmailOtpScreen';
import { BrowserSessionOwner } from './session/BrowserSessionOwner';
import { ImSessionService } from './session/ImSessionService';
import { createBrowserImRuntime } from './sdk/browserImRuntime';
import type { BrowserCallCipher, BrowserCallCipherFactory } from './sdk/browserRelayCall';
import { PrivateChatWorkspace } from './chat/PrivateChatWorkspace';
import { conversationListPath, readConversationLink, readConversationMessage } from './chat/conversationLocation';
import { disarmBrowserPush, handleCurrentPush } from './session/browserMessagePush';
import { createImDiagnostics } from './diagnostics';

/** Drops the account's active conversation address when its authenticated session ends. */
function forgetConversationLocation(): void {
  if (readConversationLink(location.pathname)) history.replaceState(null, '', conversationListPath);
}

/** Connects the existing Auth session to IM and the host's optional device encryption. */
export default function App({ callCipher }: { callCipher?: BrowserCallCipher | BrowserCallCipherFactory } = {}) {
  const [session, setSession] = useState<AuthenticatedDeviceSession | null>(null);
  const [loginCleanup, setLoginCleanup] = useState<NativeLoginCleanupPending | null>(null);
  const [logoutState, setLogoutState] = useState<'idle' | 'pending' | 'retry'>('idle');
  const [logoutError, setLogoutError] = useState('');
  const [signInNotice, setSignInNotice] = useState('');
  const [observe] = useState(createImDiagnostics);
  const [identityHost] = useState(() => new HttpAuthDeviceSessionHost(import.meta.env.VITE_IM_AUTH_HOST_PATH ?? '/api/im-auth', observe));
  const [imService] = useState(() => new ImSessionService((session) => createBrowserImRuntime(session, callCipher, observe)));
  const [owner] = useState(() => new BrowserSessionOwner());
  const im = useSyncExternalStore(imService.subscribe, imService.getSnapshot);
  const conversationList = useRef<HTMLElement>(null);

  useEffect(() => () => {
    void imService.close().then(() => owner.release()).catch(() => console.warn('im_session_cleanup_failed'));
  }, [imService, owner]);

  useEffect(() => {
    let active = true;
    /** Gives the existing app window the same authorized route used after opening a new page. */
    async function openPushAddress(event: MessageEvent): Promise<void> {
      if (!event.source || !('scriptURL' in event.source)
        || event.source.scriptURL !== new URL('/im-push-worker.js', location.origin).href
        || event.data?.type !== 'mp-im-push-open' || typeof event.data.path !== 'string'
        || typeof event.data.version !== 'string') return;
      let address: URL;
      try { address = new URL(event.data.path, location.origin); } catch { return; }
      if (address.origin !== location.origin || address.search || !readConversationLink(address.pathname)
        || !readConversationMessage(address.hash)) return;
      const delivered = await handleCurrentPush(event.data.version, () => {
        if (!active) return false;
        if (address.href !== location.href) {
          history.pushState(null, '', address.pathname + address.hash);
          window.dispatchEvent(new PopStateEvent('popstate'));
        }
        return true;
      });
      const reply = event.ports[0];
      reply?.postMessage(delivered ? 'mp-im-push-open-received' : 'mp-im-push-open-declined');
      reply?.close();
    }
    navigator.serviceWorker?.addEventListener('message', openPushAddress);
    return () => {
      active = false;
      navigator.serviceWorker?.removeEventListener('message', openPushAddress);
    };
  }, []);

  /** Coordinates the entire persistent device before Auth can bind or mutate its session. */
  const authenticateAccount = async (identity: BrowserDeviceIdentity, input: NativeLoginInput) => {
    setSignInNotice('');
    const result = await owner.authenticate(identity.deviceId, async () => {
      try { return await attemptNativePasswordLogin(identityHost, identity, input); }
      catch (cause) {
        if (cause instanceof NativeLoginCleanupPending) return cause;
        throw cause;
      }
    });
    if (result instanceof NativeLoginCleanupPending) {
      setLoginCleanup(result);
      throw result;
    }
    return result;
  };

  /** Ends the unconfirmed login before making this browser's device available for another attempt. */
  const retryLoginCleanup = async () => {
    if (!loginCleanup || logoutState === 'pending') return;
    setLogoutState('pending');
    try {
      await loginCleanup.retry();
      await owner.release();
      setLoginCleanup(null);
      setSignInNotice('上一次登录已结束，请重新登录。');
      setLogoutState('idle');
    } catch {
      setLogoutState('retry');
    }
  };

  const registration: RegistrationActions = {
    begin(identity, email) {
      setSignInNotice('');
      return owner.authenticate(identity.deviceId, () => beginNativeRegistration(identityHost, identity, {
        loginId: email, device: { id: identity.deviceId, platform: 'web', sdkVersion: '0.1.0' },
      }));
    },
    complete(pending, input) {
      return owner.continueAuthentication(() => completeNativeRegistration(identityHost, pending, input));
    },
    resend(pending) {
      return owner.continueAuthentication(() => sendNativeRegistrationOtp(identityHost, pending));
    },
    cancel: () => owner.release(),
  };

  const otpLogin: LoginOtpActions = {
    begin(identity, email) {
      setSignInNotice('');
      return owner.authenticate(identity.deviceId, () => beginNativeOtpLogin(identityHost, identity, {
        loginId: email, device: { id: identity.deviceId, platform: 'web', sdkVersion: '0.1.0' },
      }));
    },
    resume(required) {
      return owner.continueAuthentication(() => sendNativeLoginOtp(identityHost, required));
    },
    complete(pending, input) {
      return owner.continueAuthentication(() => completeNativeOtpLogin(identityHost, pending, input));
    },
    resend(pending) {
      return owner.continueAuthentication(() => sendNativeLoginOtp(identityHost, pending));
    },
    cancel: () => owner.release(),
  };

  useEffect(() => {
    if (im.phase !== 'expired' || !session) return;
    const expired = session;
    setSignInNotice(im.message);
    expired.noisePrivateKey.fill(0);
    expired.deviceSession = '';
    /** Finishes SDK teardown before releasing the browser device to another login. */
    const finish = async () => {
      try {
        await imService.close();
        await disarmBrowserPush().catch(() => console.debug('im_push_disarm_failed'));
        await owner.release();
        forgetConversationLocation();
        setSession((current) => current === expired ? null : current);
        setLogoutError('');
      } catch { setLogoutError('会话清理失败，请刷新页面后重新登录。'); }
    };
    void finish();
  }, [im, session, imService, owner]);

  /** Opens IM only after the native account and device have been bound. */
  const authenticated = (value: AuthenticatedDeviceSession) => {
    setSession(value);
    void imService.connect(value).catch(() => setLogoutError('连接清理失败，请重试。'));
  };

  /** Closes IM before confirming revocation and releasing this browser's device lease. */
  const logout = async () => {
    if (!session || logoutState === 'pending') return;
    setLogoutState('pending');
    setLogoutError('');
    try {
      await imService.close();
      await disarmBrowserPush().catch(() => console.debug('im_push_disarm_failed'));
      if (session.deviceSession) await logoutNativeAccount(identityHost, session.deviceSession);
      session.noisePrivateKey.fill(0);
      session.deviceSession = '';
      await owner.release();
      forgetConversationLocation();
      setSession(null);
      setLogoutState('idle');
    } catch {
      console.debug('im_logout_unconfirmed');
      setLogoutError('暂时无法确认已退出，请重试。');
      setLogoutState('retry');
    }
  };

  const runtime = imService.getRuntime();
  const privateMessaging = runtime?.privateMessaging;
  if (session && logoutState === 'idle' && im.phase === 'ready' && privateMessaging) {
    return <PrivateChatWorkspace key={`${im.scope.appId}/${im.scope.userId}/${im.scope.deviceRef}`} scope={im.scope} port={privateMessaging} syncLocation
      subscribeConnectivity={runtime?.subscribeConnectivity} readCurrentDevice={runtime?.readCurrentDevice}
      deviceManagement={runtime?.deviceManagement} browserPush={runtime?.browserPush} calls={runtime?.calls} onLogout={logout} />;
  }

  return (
    <>
      <a className="skip-link" href="#conversation-list" tabIndex={0} onClick={(event) => {
        event.preventDefault();
        conversationList.current?.focus();
      }}>
        跳转到会话列表
      </a>
      <div className="im-shell">
        <aside className="im-sidebar" aria-label="消息导航">
          <header className="sidebar-header">
            <div>
              <p className="eyebrow">INDEPENDENT IM</p>
              <h1>消息</h1>
            </div>
            <Button label="新建会话" variant="primary" isDisabled />
          </header>
          <nav id="conversation-list" ref={conversationList} aria-label="会话列表" tabIndex={-1}>
            <h2 className="section-title">会话</h2>
            <p className="empty-list">登录并连接后，会话会显示在这里。</p>
          </nav>
          <footer className="sidebar-footer">
            <span className="connection-dot" aria-hidden="true" />
            <span role="status">{im.phase === 'ready' ? '已连接' : im.phase === 'connecting' ? '正在连接…' : '尚未连接'}</span>
          </footer>
        </aside>
        <main className="im-content" aria-labelledby={session || loginCleanup ? 'session-heading' : 'login-heading'}>
          {loginCleanup ? <section className="login-panel" aria-labelledby="session-heading">
            <h2 id="session-heading">结束未完成登录</h2>
            {logoutState === 'pending' ? <p role="status">正在结束上一次登录…</p> : <>
              <p className="login-error" role="alert">{loginCleanup.message}</p>
              <Button label="重试结束登录" onClick={retryLoginCleanup} variant="secondary" />
            </>}
          </section> : session && logoutState !== 'idle' ? <section className="login-panel" aria-labelledby="session-heading">
            <h2 id="session-heading">退出登录</h2>
            {logoutState === 'pending' ? <p role="status">正在结束此浏览器的会话…</p> : <>
              <p className="login-error" role="alert">{logoutError}</p>
              <Button label="重试退出" onClick={logout} variant="secondary" />
            </>}
          </section> : session && signInNotice ? <section className="login-panel" aria-labelledby="session-heading">
            <h2 id="session-heading">会话已结束</h2><p className="login-error" role="alert">{signInNotice}</p>
            <p role="status">正在结束失效会话…</p>{logoutError && <p role="alert">{logoutError}</p>}
          </section> : session ? (
            <section className="login-panel" aria-labelledby="session-heading">
              <p className="eyebrow">AUTHENTICATED DEVICE</p>
              <h2 id="session-heading">账号已验证</h2>
              <p>用户：{session.userRef}</p>
              <p>{im.phase === 'ready' ? '连接已建立，可以开始聊天。' : '正在准备消息连接。'}</p>
              {im.phase === 'failed' && <>
                <p className="login-error" role="alert">{im.message}</p>
                <Button label="重新连接" onClick={() => { void imService.connect(session); }} variant="secondary" />
              </>}
              {logoutError && <p className="login-error" role="alert">{logoutError}</p>}
              <Button label="退出登录" onClick={logout} variant="secondary" />
            </section>
          ) : (
            <>{signInNotice && <p className="login-error" role="alert">{signInNotice}</p>}
              <LoginScreen host={identityHost} onAuthenticated={authenticated} authenticate={authenticateAccount} registration={registration} otpLogin={otpLogin} /></>
          )}
        </main>
      </div>
    </>
  );
}
