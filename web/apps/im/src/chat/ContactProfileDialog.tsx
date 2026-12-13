import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { PrivateChatService } from './PrivateChatService';
import type { PrivatePeer, PrivatePeerPresence } from './contracts';

interface Props {
  service: PrivateChatService;
  reference: string;
  connected: boolean;
  onClose(): void;
}

type ProfileCheck = { state: 'pending' | 'failed' | 'unavailable' }
  | { state: 'verified'; profile: Pick<PrivatePeer, 'displayName' | 'username'> };

const PRESENCE_REFRESH_MS = 30_000;

/** Opens the current private peer's public profile and restores focus on dismissal. */
export function ContactProfileDialog({ service, reference, connected, onClose }: Props) {
  const title = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const [attempt, setAttempt] = useState(0);
  const [check, setCheck] = useState<ProfileCheck>({ state: 'pending' });
  const [presence, setPresence] = useState<PrivatePeerPresence>();

  useLayoutEffect(() => {
    const element = dialog.current;
    const opener = document.activeElement;
    element?.showModal();
    close.current?.focus();
    return () => {
      element?.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, []);

  useEffect(() => {
    setPresence(undefined);
    if (!connected) return;
    let visible = !document.hidden;
    let observation: AbortController | undefined;
    let refresh: ReturnType<typeof setTimeout> | undefined;
    /** Refreshes an observed state while the dialog is open and the authenticated link is available. */
    const read = async (initial: boolean) => {
      observation?.abort();
      const request = new AbortController();
      observation = request;
      let delay = PRESENCE_REFRESH_MS;
      try {
        const profile = await service.readSelectedPeerProfile(reference, request.signal);
        if (request.signal.aborted) return;
        if (!profile) {
          setCheck({ state: 'unavailable' });
          return;
        }
        const { displayName, username, presence } = profile;
        setCheck({ state: 'verified', profile: { displayName, username } });
        const remaining = presence?.state === 'online' ? presence.expiresAt - Date.now() : PRESENCE_REFRESH_MS;
        if (presence && remaining > 0) {
          setPresence(presence);
          delay = Math.min(PRESENCE_REFRESH_MS, remaining);
        }
      } catch {
        if (request.signal.aborted) return;
        console.debug('im_contact_profile_unavailable');
        if (initial) {
          setCheck({ state: 'failed' });
          return;
        }
      }
      refresh = setTimeout(() => {
        setPresence(undefined);
        void read(false);
      }, delay);
    };
    /** Drops the background observation and starts a fresh read when this tab is visible again. */
    const onVisibilityChange = () => {
      const next = !document.hidden;
      if (visible === next) return;
      visible = next;
      observation?.abort();
      clearTimeout(refresh);
      setPresence(undefined);
      if (visible) {
        setCheck({ state: 'pending' });
        void read(true);
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);
    setCheck({ state: 'pending' });
    if (visible) void read(true);
    return () => {
      observation?.abort();
      clearTimeout(refresh);
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [attempt, connected, reference, service]);

  return <dialog ref={dialog} className="contact-dialog contact-profile-dialog" aria-labelledby={title}
    onCancel={(event) => { event.preventDefault(); onClose(); }}>
    <h2 id={title}>联系人资料</h2>
    {check.state === 'verified' && <dl>
      <dt>昵称</dt><dd><bdi>{check.profile.displayName}</bdi></dd>
      <dt>用户名</dt><dd><bdi>{check.profile.username ?? '暂不可用'}</bdi></dd>
      {connected && presence && <><dt>状态</dt><dd>{presence.state === 'online' ? '在线' : '离线'}</dd></>}
    </dl>}
    {check.state === 'pending' && <p role="status">{connected ? '正在读取联系人资料…' : '消息连接正在重连。'}</p>}
    {check.state === 'unavailable' && <p role="status">当前会话已不可用。</p>}
    {check.state === 'failed' && <p className="login-error" role="alert">暂时无法读取联系人资料，请重试。</p>}
    <div className="dialog-actions">
      {check.state === 'failed' && connected && <button type="button" onClick={() => {
        close.current?.focus();
        setAttempt((value) => value + 1);
      }}>重试</button>}
      <button ref={close} type="button" onClick={onClose}>关闭</button>
    </div>
  </dialog>;
}
