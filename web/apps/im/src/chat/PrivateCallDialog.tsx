import { useId, useLayoutEffect, useRef, useState } from 'react';
import type { usePrivateCalls } from './usePrivateCalls';

/** Displays eligible devices and restores keyboard focus when closed. */
export function PrivateCallDialog({ picker, call, onStart, onAnswer, onCancel }: {
  picker: ReturnType<typeof usePrivateCalls>['picker'];
  call: ReturnType<typeof usePrivateCalls>['call'];
  onStart(deviceId: string, video: boolean): void;
  onAnswer(video: boolean): void;
  onCancel(): void;
}) {
  const title = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const [chosenDevice, setChosenDevice] = useState<string>();
  const selectedDevice = chosenDevice ?? picker?.devices[0]?.deviceId;
  const incoming = call?.status === 'incoming' || call?.status === 'declining';
  const declining = call?.status === 'declining';
  const heading = incoming ? '来电' : call ? '通话' : '发起通话';
  useLayoutEffect(() => {
    const element = dialog.current;
    const opener = document.activeElement;
    element?.showModal();
    return () => {
      element?.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  }, []);
  useLayoutEffect(() => { cancel.current?.focus(); }, [heading]);

  return <dialog ref={dialog} className="contact-dialog private-call-dialog" aria-labelledby={title}
    onCancel={(event) => { event.preventDefault(); onCancel(); }}>
    <h2 id={title}>{heading}</h2>
    <p><bdi>{(picker ?? call)?.peer.label}</bdi></p>
    {call?.captureError && <p role="alert">{call.captureError}</p>}
    {declining && <p role="status">正在拒接…</p>}
    {call && !incoming && <p role="status">{call.status === 'active' ? '通话中' : '正在连接…'}</p>}
    {call?.media && <RemoteCallMedia stream={call.media} />}
    {picker?.status === 'loading' && <p role="status">正在查找可通话设备…</p>}
    {picker?.status === 'error' && <p role="alert">暂时无法读取通话设备。</p>}
    {picker?.status === 'ready' && (picker.devices.length ? <fieldset>
      <legend>选择设备</legend>
      {picker.devices.map((device) => <label key={device.deviceId}>
        <input type="radio" name={title} checked={device.deviceId === selectedDevice} value={device.deviceId}
          onChange={() => setChosenDevice(device.deviceId)} />
        <bdi>{device.deviceName || '浏览器'}</bdi>
      </label>)}
    </fieldset> : <p role="status">对方暂无可通话设备。</p>)}
    <div className="dialog-actions">
      {picker && selectedDevice && <>
        <button type="button" onClick={() => onStart(selectedDevice, false)}>语音通话</button>
        <button type="button" onClick={() => onStart(selectedDevice, true)}>视频通话</button>
      </>}
      {incoming && !declining && <>
        <button type="button" onClick={() => onAnswer(false)}>接听</button>
        <button type="button" onClick={() => onAnswer(true)}>视频接听</button>
      </>}
      <button ref={cancel} type="button" data-terminal={call ? '' : undefined} disabled={declining}
        onClick={onCancel}>{incoming ? '拒接' : call ? '挂断' : '取消'}</button>
    </div>
  </dialog>;
}

/** Attaches the remote stream only for the lifetime of the call dialog. */
function RemoteCallMedia({ stream }: { stream: MediaStream }) {
  const media = useRef<HTMLMediaElement>(null);
  const video = stream.getVideoTracks().length > 0;
  useLayoutEffect(() => {
    const element = media.current;
    if (!element) return;
    element.srcObject = stream;
    return () => { element.srcObject = null; };
  }, [stream]);
  return video ? <video ref={(element) => { media.current = element; }} autoPlay playsInline controls aria-label="远端视频" />
    : <audio ref={(element) => { media.current = element; }} autoPlay controls aria-label="远端音频" />;
}
