import { useLayoutEffect, useRef, useState } from 'react';

interface Props {
  original: string;
  initialText: string;
  onSave(text: string): Promise<void>;
  onClose(): void;
}

/** Edits a committed text in place while leaving the regular compose field untouched. */
export function TextEditComposer({ original, initialText, onSave, onClose }: Props) {
  const [text, setText] = useState(initialText);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const field = useRef<HTMLTextAreaElement>(null);
  const composing = useRef(false);
  const pending = useRef(false);
  const active = useRef(false);
  const tooLong = Array.from(text).length > 4096;
  const saveAllowed = !!text.trim() && !tooLong && text !== original;

  useLayoutEffect(() => {
    active.current = true;
    const input = field.current;
    input?.focus({ preventScroll: true });
    input?.setSelectionRange(input.value.length, input.value.length);
    return () => { active.current = false; };
  }, []);

  /** Starts one local submission and keeps the typed revision available on failure. */
  const save = async () => {
    if (pending.current || !saveAllowed) return;
    pending.current = true;
    setSaving(true);
    setError('');
    try {
      await onSave(text);
      if (active.current) onClose();
    } catch (cause) {
      if (active.current) setError(cause instanceof Error ? cause.message : '编辑未加入发件箱，请重试。');
    } finally {
      pending.current = false;
      if (active.current) setSaving(false);
    }
  };

  return <form className="message-composer" aria-label="编辑消息" onSubmit={(event) => {
    event.preventDefault(); void save();
  }}>
    <div className="composer-field">
      <div className="composer-reply">
        <div><strong>编辑消息</strong><span>{original}</span></div>
        <button type="button" aria-label="取消编辑" disabled={saving} onClick={onClose}>×</button>
      </div>
      <textarea id="message-edit-draft" ref={field} rows={2} value={text} aria-label="编辑消息正文"
        aria-describedby="message-edit-shortcuts" readOnly={saving} aria-invalid={tooLong}
        onChange={(event) => setText(event.currentTarget.value)}
        onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing || composing.current || event.keyCode === 229) return;
          if (event.key === 'Escape' && !pending.current) {
            event.preventDefault(); event.stopPropagation(); onClose();
          } else if (event.key === 'Enter' && !event.shiftKey) {
            event.preventDefault(); void save();
          }
        }} />
      <span id="message-edit-shortcuts" className="composer-hint">Enter 保存 · Shift + Enter 换行 · Esc 取消</span>
      {error && <p className="edit-status is-rejected" role="alert">{error}</p>}
      {tooLong && <p className="edit-status is-rejected" role="alert">编辑正文最多 4096 个字符。</p>}
    </div>
    <button className="send-button" type="submit" aria-label="保存修改" title="保存修改" disabled={saving || !saveAllowed}>
      <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12 4 4 10-10" /></svg>
    </button>
  </form>;
}
