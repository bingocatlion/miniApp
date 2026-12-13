import { useLayoutEffect, useRef, useState } from 'react';

interface Props {
  onConfirm(): Promise<void>;
  onClose(): void;
}

/** Confirms withdrawal for everyone before queuing the operation. */
export function RetractionDialog({ onConfirm, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const active = useRef(false);
  const pending = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useLayoutEffect(() => {
    active.current = true;
    const element = dialog.current;
    element?.showModal();
    cancel.current?.focus();
    return () => { active.current = false; element?.close(); };
  }, []);

  /** Preserves the confirmation when local storage is unavailable. */
  const submit = async () => {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    setError('');
    try {
      await onConfirm();
      if (active.current) onClose();
    } catch (cause) {
      if (active.current) setError(cause instanceof Error ? cause.message : '无法提交撤回，请重试。');
    } finally {
      pending.current = false;
      if (active.current) setBusy(false);
    }
  };

  return <dialog ref={dialog} className="contact-dialog" aria-labelledby="retraction-title"
    aria-describedby="retraction-description" onCancel={(event) => {
      event.preventDefault();
      if (!pending.current) onClose();
    }}>
    <h2 id="retraction-title">撤回消息</h2>
    <p id="retraction-description">撤回后，会话中将显示「消息已撤回」。</p>
    <form onSubmit={(event) => { event.preventDefault(); void submit(); }}>
      {error && <p role="alert" className="login-error">{error}</p>}
      <div className="dialog-actions">
        <button ref={cancel} type="button" className="retraction-cancel" disabled={busy} onClick={onClose}>取消</button>
        <button type="submit" className="retraction-confirm" disabled={busy}>确认撤回</button>
      </div>
    </form>
  </dialog>;
}
