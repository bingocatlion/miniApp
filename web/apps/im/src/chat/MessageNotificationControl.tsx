import { useEffectEvent, useLayoutEffect, useRef, useState } from 'react';
import type { ConfirmedImScope } from '../session/scope';
import type { IncomingMessageNotice, PrivateMessagingPort } from './contracts';
import { BrowserPushPermissionDenied, type BrowserMessagePush, type PreparedBrowserPush } from '../session/browserMessagePush';

interface Props {
  scope: ConfirmedImScope;
  connected: boolean;
  subscribe: NonNullable<PrivateMessagingPort['subscribeIncoming']>;
  onOpen(notice: IncomingMessageNotice): void;
  background?: BrowserMessagePush;
}

interface NotificationPreference { enabledAt: number; pageOnly: boolean }
type StoredPreference = '1' | 'page-only' | 'closing' | 'off';

/** Keeps origin-wide notification permission separate from each confirmed account's setting. */
function preferenceKey(scope: ConfirmedImScope): string {
  return `mp-im-desktop-notices:${JSON.stringify([scope.appId, scope.userId, scope.deviceRef])}`;
}

/** Returns browser permission only when the current context can display page notifications. */
function notificationPermission(): NotificationPermission | 'unavailable' {
  return globalThis.isSecureContext && typeof Notification === 'function' ? Notification.permission : 'unavailable';
}

/** Reads the saved preference without requiring browser storage to be available. */
function readStoredPreference(key: string): string | null {
  try { return localStorage.getItem(key); }
  catch { return null; }
}

/** Persists the scoped preference for reloads and other tabs. */
function writeStoredPreference(key: string, value: StoredPreference): boolean {
  try { localStorage.setItem(key, value); return true; }
  catch { console.debug('im_notification_preference_unavailable'); return false; }
}

/** Recognizes intentional opt-out before the background subscription has settled. */
function optedOut(value: string | null): boolean {
  return value === 'closing' || value === 'off';
}

/** Starts a fresh notification window when this account previously opted in. */
function readPreference(value: string | null): NotificationPreference | null {
  return value === '1' || value === 'page-only' ? { enabledAt: Date.now(), pageOnly: value === 'page-only' } : null;
}

/** Only the authenticated, opted-in page can display or act on a desktop message notification. */
export function MessageNotificationControl({ scope, connected, subscribe, onOpen, background }: Props) {
  const key = preferenceKey(scope);
  const [preference, setPreference] = useState(() => readPreference(readStoredPreference(key)));
  const [pendingDisable, setPendingDisable] = useState(() => readStoredPreference(key) === 'closing');
  const enabledAt = preference?.enabledAt ?? null;
  const [permission, setPermission] = useState(notificationPermission);
  const [requesting, setRequesting] = useState(false);
  const [prepared, setPrepared] = useState<PreparedBrowserPush | undefined>();
  const [preparing, setPreparing] = useState(!!background);
  const [settingsError, setSettingsError] = useState('');
  const [storageRevision, setStorageRevision] = useState(0);
  const latestStorageRevision = useRef(0);
  const mounted = useRef(false);
  const latest = useRef<Notification | null>(null);
  const seen = useRef(new Map<string, bigint>());
  const open = useEffectEvent(onOpen);

  useLayoutEffect(() => {
    if (!background) return;
    let active = true;
    setPreparing(true);
    setPrepared(undefined);
    void background.prepare().then((value) => {
      if (!active || latestStorageRevision.current !== storageRevision) return;
      setPrepared(value);
      setPreference((previous) => {
        const stored = readStoredPreference(key);
        if (optedOut(stored) || (storageRevision !== 0 && !readPreference(stored))) return null;
        if (previous?.pageOnly) return previous;
        return value.enabled ? { enabledAt: Date.now(), pageOnly: false } : null;
      });
      setPreparing(false);
    }, () => {
      if (!active || latestStorageRevision.current !== storageRevision) return;
      setSettingsError('暂时无法准备关闭页面后的消息通知。');
      setPreparing(false);
    });
    return () => { active = false; };
  }, [background, key, storageRevision]);

  /** Closes the account's latest notification and disarms any late click. */
  const dismiss = () => {
    const notification = latest.current;
    latest.current = null;
    notification?.close();
  };

  useLayoutEffect(() => {
    /** Applies the persisted choice for this device and refreshes its push status before arming it. */
    const updatePreference = (event: StorageEvent) => {
      if (event.storageArea !== localStorage || (event.key !== null && event.key !== key)) return;
      const value = readStoredPreference(key);
      const stored = readPreference(value);
      dismiss();
      setSettingsError('');
      setPendingDisable(value === 'closing');
      setPreference(background && !stored?.pageOnly ? null : stored);
      if (background) setStorageRevision(++latestStorageRevision.current);
    };
    window.addEventListener('storage', updatePreference);
    return () => window.removeEventListener('storage', updatePreference);
  }, [background, key]);

  useLayoutEffect(() => {
    mounted.current = true;
    /** Refreshes permissions changed in browser settings before another notification is shown. */
    const update = () => {
      const value = notificationPermission();
      setPermission(value);
      if (value !== 'granted') dismiss();
    };
    window.addEventListener('focus', update);
    document.addEventListener('visibilitychange', update);
    return () => {
      mounted.current = false;
      dismiss();
      window.removeEventListener('focus', update);
      document.removeEventListener('visibilitychange', update);
    };
  }, []);

  useLayoutEffect(() => {
    if (enabledAt === null || permission !== 'granted' || !connected) return;
    let active = true;
    const unsubscribe = subscribe((notice) => {
      const now = Date.now();
      if (!active || optedOut(readStoredPreference(key)) || notice.appId !== scope.appId || notice.authorId === scope.userId
        || notice.sentAt < Math.max(enabledAt - 999, now - 60_000) || notice.sentAt > now + 60_000) return;
      const conversation = `${notice.kind}:${notice.id}`;
      const position = BigInt(notice.sequence);
      const observed = seen.current;
      if (position <= (observed.get(conversation) ?? 0n)) return;
      observed.delete(conversation);
      observed.set(conversation, position);
      if (observed.size > 128) observed.delete(observed.keys().next().value!);
      if (document.visibilityState !== 'hidden' || notificationPermission() !== 'granted') return;
      dismiss();
      try {
        const notification = new Notification('你有一条新消息');
        latest.current = notification;
        notification.addEventListener('click', (event) => {
          event.preventDefault();
          if (!active || latest.current !== notification || optedOut(readStoredPreference(key))
            || notificationPermission() !== 'granted') return;
          dismiss();
          window.focus();
          open(notice);
        });
        notification.addEventListener('close', () => { if (latest.current === notification) latest.current = null; });
        notification.addEventListener('error', () => {
          if (active && latest.current === notification) { dismiss(); setPermission('unavailable'); }
        });
      } catch {
        setPermission('unavailable');
      }
    });
    return () => { active = false; unsubscribe(); dismiss(); };
  }, [connected, enabledAt, key, permission, scope.appId, scope.userId, subscribe]);

  /** Silences this device's pages before sending or retrying the background opt-out. */
  const disableNotifications = async () => {
    if (preparing || requesting) return;
    setSettingsError('');
    dismiss();
    setPreference(null);
    if (!background || preference?.pageOnly) {
      setPendingDisable(false);
      writeStoredPreference(key, 'off');
      return;
    }
    setRequesting(true);
    setPendingDisable(true);
    const revision = latestStorageRevision.current;
    const persisted = writeStoredPreference(key, 'closing');
    /** Ensures a late receipt only updates this attempt's still-current choice. */
    const stillPending = () => mounted.current && revision === latestStorageRevision.current
      && (!persisted || readStoredPreference(key) === 'closing');
    try {
      const remote = prepared ?? await background.prepare();
      await remote.disable();
      if (!stillPending()) return;
      setPendingDisable(false);
      writeStoredPreference(key, 'off');
    } catch {
      if (stillPending()) setSettingsError('后台通知关闭还未确认，请重试。');
    } finally {
      if (mounted.current) setRequesting(false);
    }
  };

  /** Requests browser permission inside the explicit user gesture and persists only the local preference. */
  const toggle = async () => {
    if (preparing || requesting) return;
    if (enabledAt !== null) {
      await disableNotifications();
      return;
    }
    setSettingsError('');
    setRequesting(true);
    try {
      const current = notificationPermission();
      let pageOnly = false;
      if (prepared) {
        try { await prepared.enable(); }
        catch (error) {
          if (!(error instanceof BrowserPushPermissionDenied) || notificationPermission() !== 'granted') throw error;
          pageOnly = true;
        }
      }
      const result = !prepared && current === 'default' ? await Notification.requestPermission() : notificationPermission();
      if (!mounted.current) return;
      setPermission(result);
      if (result === 'granted') {
        setPreference({ enabledAt: Date.now(), pageOnly });
        setPendingDisable(false);
        writeStoredPreference(key, pageOnly ? 'page-only' : '1');
      }
    } catch {
      if (mounted.current) {
        if (prepared) { setPermission(notificationPermission()); setSettingsError('消息通知设置失败，请重试。'); }
        else setPermission('unavailable');
      }
    } finally {
      if (mounted.current) setRequesting(false);
    }
  };

  const note = permission === 'unavailable' ? '此浏览器无法显示消息通知'
    : permission === 'denied' ? '请在浏览器设置中允许消息通知' : null;
  return <>
    {note && <span className="message-notification-note">{note}</span>}
    {!note && preference?.pageOnly && <span className="message-notification-note" role="status">仅在聊天页打开时接收通知。</span>}
    {settingsError && <span className="message-notification-note" role="status">{settingsError}</span>}
    {pendingDisable && background && <button className="message-notification-toggle" type="button"
      disabled={requesting || preparing} onClick={() => { void disableNotifications(); }}>重试关闭后台通知</button>}
    {(!note || enabledAt !== null) && <button className="message-notification-toggle" type="button" disabled={requesting || preparing}
      onClick={() => { void toggle(); }}>{enabledAt !== null ? '关闭消息通知' : '开启消息通知'}</button>}
  </>;
}
