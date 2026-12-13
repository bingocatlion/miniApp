import { useEffect, useId, useRef, useState } from 'react';
import type { DeviceManagement, ManagedDevice } from '../session/scope';

const platformLabels: Readonly<Record<string, string>> = { web: '浏览器', android: 'Android', ios: 'iOS', desktop: '桌面客户端', harmony: 'HarmonyOS' };

/** Labels otherwise identical devices with the suffix of their public reference. */
function label(device: ManagedDevice): string {
  const platform = device.platform && Object.hasOwn(platformLabels, device.platform) ? platformLabels[device.platform] : '设备';
  return `${platform} ${device.deviceKeyRef.slice(-6)}`;
}

/** Explains the current list without assuming an interrupted request caused its contents. */
function logoutObservation(target: ManagedDevice, devices: ManagedDevice[]): string {
  const current = devices.find(({ deviceKeyRef }) => deviceKeyRef === target.deviceKeyRef);
  if (!current) return '所选设备已不在当前列表中。';
  if (current.revision !== target.revision) return '所选设备的登记已更新，请选择当前记录后重新确认退出。';
  return '所选设备仍在当前列表中，如需退出请重新确认。';
}

/** Lists other devices and confirms a logout against the displayed binding revision. */
export function ManagedDeviceList({ management, suspended }: { management: DeviceManagement; suspended: boolean }) {
  const title = useId();
  const submitting = useRef(false);
  const refreshButton = useRef<HTMLButtonElement>(null);
  const selectedButton = useRef<HTMLButtonElement | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [devices, setDevices] = useState<ManagedDevice[] | null>(null);
  const [loadFailed, setLoadFailed] = useState(false);
  const [selected, setSelected] = useState<ManagedDevice>();
  const [busy, setBusy] = useState(false);
  const [unconfirmedLogout, setUnconfirmedLogout] = useState<ManagedDevice>();

  useEffect(() => {
    setDevices(null);
    setLoadFailed(false);
    setSelected(undefined);
    if (suspended) return;
    let current = true;
    void management.list().then((items) => {
      if (current) setDevices(items.filter((device) => !device.isCurrent));
    }).catch(() => {
      if (current) setLoadFailed(true);
    });
    return () => { current = false; };
  }, [attempt, management, suspended]);

  useEffect(() => {
    if (attempt > 0) refreshButton.current?.focus();
  }, [attempt]);

  /** Clears the previous list immediately so actions and feedback use the next Auth read. */
  function refresh() {
    setDevices(null);
    setLoadFailed(false);
    setSelected(undefined);
    setAttempt((value) => value + 1);
  }

  /** Refreshes authoritative bindings after either a confirmed or an uncertain result. */
  async function logout() {
    if (suspended || !selected || submitting.current) return;
    submitting.current = true;
    setBusy(true);
    setUnconfirmedLogout(undefined);
    try {
      await management.logout(selected);
    } catch {
      setUnconfirmedLogout(selected);
    } finally {
      submitting.current = false;
      setBusy(false);
      refresh();
    }
  }

  return <section className="managed-devices" aria-labelledby={title} hidden={suspended}>
    <h3 id={title}>其他设备</h3>
    {loadFailed && <p role="alert">{unconfirmedLogout ? '暂时无法读取其他设备，无法核对退出结果。' : '暂时无法读取其他设备。'}</p>}
    {!loadFailed && devices === null && <p role="status">{unconfirmedLogout ? '正在核对设备退出结果…' : '正在读取设备…'}</p>}
    {unconfirmedLogout && devices && <p role="status">{logoutObservation(unconfirmedLogout, devices)}</p>}
    {devices?.length === 0 && <p>没有其他设备</p>}
    {!!devices?.length && <ul>{devices.map((device) => <li key={device.deviceKeyRef}>
      <span>{label(device)}</span>
      {device.lastRegisteredAt && <time dateTime={device.lastRegisteredAt}>{new Date(device.lastRegisteredAt).toLocaleString('zh-CN')}</time>}
      <button type="button" aria-label={`退出 ${label(device)}`} disabled={busy} onClick={(event) => {
        selectedButton.current = event.currentTarget;
        setSelected(device);
      }}>退出设备</button>
    </li>)}</ul>}
    {selected && <div className="dialog-actions">
      <p role="status">退出 {label(selected)} 后，该设备需要重新登录。</p>
      <button type="button" disabled={busy} onClick={() => { setSelected(undefined); selectedButton.current?.focus(); }}>取消</button>
      <button type="button" autoFocus disabled={busy} onClick={() => void logout()}>确认退出设备</button>
    </div>}
    <button type="button" ref={refreshButton} disabled={busy} onClick={refresh}>刷新设备</button>
  </section>;
}
