import { useLayoutEffect, useRef, useState } from 'react';
import { Button } from '@astryxdesign/core';
import type { ForwardOptions } from './contracts';
import type { PrivateConversationView } from './PrivateChatService';

interface Props {
  preview: string;
  hasCaption: boolean;
  conversations: PrivateConversationView[];
  hasMore: boolean;
  onLoadMore(): Promise<void>;
  onForward(destination: string, options: ForwardOptions): Promise<void>;
  onClose(): void;
}

/** Picks the destination and privacy options without changing the active conversation. */
export function ForwardDialog({ preview, hasCaption, conversations, hasMore, onLoadMore, onForward, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const active = useRef(false);
  const [query, setQuery] = useState('');
  const [dropAuthor, setDropAuthor] = useState(false);
  const [dropCaption, setDropCaption] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const search = query.trim().toLocaleLowerCase();
  const matches = conversations.filter(({ label, username }) =>
    label.toLocaleLowerCase().includes(search) || username?.includes(search.replace(/^@/, '')));

  useLayoutEffect(() => {
    active.current = true;
    const element = dialog.current;
    element?.showModal();
    return () => { active.current = false; element?.close(); };
  }, []);

  /** Requests one queue operation or one continuation while keeping options stable. */
  const submit = async (destination?: string) => {
    if (busy) return;
    setBusy(true);
    setError('');
    try {
      if (destination) {
        await onForward(destination, { dropAuthor, dropCaption });
        if (active.current) onClose();
      } else {
        await onLoadMore();
      }
    } catch {
      if (active.current) setError(destination ? '无法将消息加入发件箱，请重试。' : '会话加载失败，请重试。');
    } finally {
      if (active.current) setBusy(false);
    }
  };

  return <dialog ref={dialog} className="contact-dialog forward-dialog" aria-labelledby="forward-title"
    onCancel={(event) => { event.preventDefault(); if (!busy) onClose(); }}>
    <h2 id="forward-title">转发消息</h2>
    <p className="forward-preview">{preview}</p>
    <div className="contact-search-form">
      <input type="search" autoFocus aria-label="筛选转发目标" placeholder="搜索会话" value={query}
        onChange={(event) => setQuery(event.currentTarget.value)} disabled={busy} />
    </div>
    <div className="forward-options">
      <label><input type="checkbox" checked={dropAuthor} onChange={(event) => setDropAuthor(event.currentTarget.checked)} disabled={busy} />隐藏原作者</label>
      {hasCaption && <label><input type="checkbox" checked={dropCaption} onChange={(event) => setDropCaption(event.currentTarget.checked)} disabled={busy} />移除附件说明</label>}
    </div>
    {error && <p role="alert" className="login-error">{error}</p>}
    <ul className="contact-results" aria-label="转发目标">
      {matches.map(({ id, label, username, kind }) => <li key={id}>
        <button type="button" className="contact-result" aria-label={`转发到 ${label}${username ? `，@${username}` : ''}`} disabled={busy} onClick={() => void submit(id)}>
          <span className="contact-avatar" aria-hidden="true">{label.slice(0, 1)}</span>
          <span><strong>{label}</strong>{username ? <small>@{username}</small> : kind === 'group' && <small>群聊</small>}</span>
        </button>
      </li>)}
    </ul>
    {matches.length === 0 && !hasMore && <p role="status">没有匹配的会话。</p>}
    <div className="dialog-actions">
      {hasMore && <Button label="加载更多会话" type="button" variant="secondary" isDisabled={busy} onClick={() => void submit()} />}
      <Button label="取消" type="button" variant="secondary" onClick={onClose} isDisabled={busy} />
    </div>
  </dialog>;
}
