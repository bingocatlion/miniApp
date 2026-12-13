import { useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { CurrentDeviceSession, DeviceManagement } from '../session/scope';
import type { PrivatePeer } from './contracts';
import { ManagedDeviceList } from './ManagedDeviceList';

interface Props {
  open: boolean;
  self: PrivatePeer | null;
  readCurrentDevice(): Promise<CurrentDeviceSession | null>;
  deviceManagement?: DeviceManagement;
  onClose(): void;
}

type DeviceCheck = { state: 'pending' | 'failed' | 'expired' }
  | { state: 'verified'; device: CurrentDeviceSession };

/** Shows the signed-in account and the authorization of this browser's device. */
export function AccountDeviceDialog({ open, self, readCurrentDevice, deviceManagement, onClose }: Props) {
  const title = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const close = useRef<HTMLButtonElement>(null);
  const [attempt, setAttempt] = useState(0);
  const [check, setCheck] = useState<DeviceCheck>({ state: 'pending' });

  useLayoutEffect(() => {
    if (!open) return;
    const element = dialog.current;
    const opener = document.activeElement;
    element?.showModal();
    close.current?.focus();
    return () => {
      element?.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, [open]);

  useEffect(() => {
    if (!open) return;
    let current = true;
    setCheck({ state: 'pending' });
    void readCurrentDevice().then((device) => {
      if (current) setCheck(device ? { state: 'verified', device } : { state: 'expired' });
    }).catch(() => {
      if (current) setCheck({ state: 'failed' });
    });
    return () => { current = false; };
  }, [attempt, open, readCurrentDevice]);

  /** Hides the verified view before closing so reopening begins with a fresh check. */
  function dismiss() {
    setCheck({ state: 'pending' });
    onClose();
  }

  return <dialog ref={dialog} className="contact-dialog account-device-dialog" aria-labelledby={title}
    onCancel={(event) => { event.preventDefault(); dismiss(); }}>
    <h2 id={title}>账号与设备</h2>
    <dl>
      <dt>昵称</dt><dd>{self?.displayName ?? '暂不可用'}</dd>
      <dt>用户名</dt><dd>{self?.username ?? '暂不可用'}</dd>
      <dt>当前设备</dt><dd>此浏览器</dd>
      {check.state === 'verified' && <><dt>有效期至</dt><dd>
        <time dateTime={check.device.expiresAt}>{new Date(check.device.expiresAt).toLocaleString('zh-CN', { timeZoneName: 'short' })}</time>
      </dd></>}
    </dl>
    {check.state === 'pending' && <p role="status">正在核验此设备…</p>}
    {check.state === 'verified' && <p role="status">授权有效</p>}
    {check.state === 'failed' && <p className="login-error" role="alert">暂时无法核验此设备，请重试。</p>}
    {check.state === 'expired' && <p className="login-error" role="alert">此设备的授权已失效。</p>}
    {deviceManagement && check.state !== 'expired' && <ManagedDeviceList
      management={deviceManagement} suspended={!open || check.state !== 'verified'} />}
    <div className="dialog-actions">
      <button type="button" disabled={check.state === 'pending'} onClick={() => {
        setCheck({ state: 'pending' });
        setAttempt((value) => value + 1);
      }}>重新核验</button>
      <button ref={close} type="button" onClick={dismiss}>关闭</button>
    </div>
  </dialog>;
}
