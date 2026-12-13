import { useEffect, useEffectEvent, useId, useLayoutEffect, useRef, useState } from 'react';
import { Button } from '@astryxdesign/core';
import { PrivatePeerUnavailableError, type PrivateMessagingPort, type PrivatePeer } from './contracts';
import { contactSearchQuery } from './contactSearch';
import { useSearchKeyboard } from './useSearchKeyboard';

interface Props {
  port: PrivateMessagingPort;
  selfId: string;
  initialQuery?: string;
  onClose(): void;
  onOpen(userId: string, signal: AbortSignal): Promise<boolean>;
  onError(cause: unknown): void;
}

/** Searches public users through the authenticated SDK and keeps stale responses out of the modal. */
export function ContactDialog({ port, selfId, initialQuery = '', onClose, onOpen, onError }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const generation = useRef(0);
  const pendingSearch = useRef<number | null>(null);
  const selection = useRef<AbortController | null>(null);
  const descriptions = useId();
  const [query, setQuery] = useState(initialQuery);
  const [results, setResults] = useState<PrivatePeer[]>([]);
  const [busy, setBusy] = useState<'search' | 'open' | null>(null);
  const [searched, setSearched] = useState(false);
  const [error, setError] = useState('');
  const keyboard = useSearchKeyboard(busy !== null);
  const queryInput = keyboard.inputProps.ref;
  const resumeQuery = useRef(false);

  // The input is disabled until the selected account's verification settles.
  useLayoutEffect(() => {
    if (busy || !resumeQuery.current) return;
    resumeQuery.current = false;
    queryInput.current?.focus({ preventScroll: true });
  }, [busy, error, queryInput]);

  /** Uses a bounded submitted query; typing invalidates an earlier response without exposing identifiers. */
  const search = async (input: string) => {
    const text = contactSearchQuery(input);
    if (!text || keyboard.composing.current || selection.current || pendingSearch.current !== null) return;
    const version = ++generation.current;
    pendingSearch.current = version;
    queryInput.current?.focus({ preventScroll: true });
    setBusy('search'); setError(''); setResults([]); setSearched(false);
    try {
      const users = await port.searchUsers(text);
      if (generation.current === version) { setResults(users.filter((user) => user.userId !== selfId)); setSearched(true); }
    } catch (cause) {
      if (generation.current === version) { onError(cause); setError('搜索失败，请稍后重试。'); }
    } finally {
      if (pendingSearch.current === version) pendingSearch.current = null;
      if (generation.current === version) setBusy(null);
    }
  };

  /** Runs the query supplied by the sidebar once the dialog is mounted. */
  const searchOnOpen = useEffectEvent(() => { if (initialQuery) void search(initialQuery); });
  useEffect(() => {
    const element = dialog.current;
    element?.showModal();
    let active = true;
    queueMicrotask(() => { if (active) searchOnOpen(); });
    return () => {
      active = false;
      ++generation.current;
      selection.current?.abort();
      element?.close?.();
    };
  }, []);

  /** Verifies the selected user again before opening a conversation. */
  const open = async (userId: string) => {
    if (busy || selection.current) return;
    const request = new AbortController();
    selection.current = request;
    const version = ++generation.current;
    setBusy('open'); setError('');
    try { if (await onOpen(userId, request.signal) && generation.current === version) onClose(); }
    catch (cause) {
      if (generation.current !== version) return;
      resumeQuery.current = true;
      if (cause instanceof PrivatePeerUnavailableError) {
        setResults((users) => users.filter((user) => user.userId !== userId));
        setError('当前联系人已不可访问。');
      } else {
        onError(cause);
        setError('无法打开会话，请重试。');
      }
    }
    finally {
      if (selection.current === request) selection.current = null;
      if (generation.current === version) setBusy(null);
    }
  };

  /** Invalidates the pending selection before dismissing the browser dialog and restoring its opener. */
  const cancel = () => {
    ++generation.current;
    selection.current?.abort();
    dialog.current?.close?.();
    onClose();
  };

  const noResults = searched && !results.length && !error;
  const status = busy === 'open' ? '正在核验联系人…' : busy === 'search' ? '正在搜索联系人…'
    : noResults ? '没有找到用户，请检查用户名或昵称。' : searched && !error ? `找到 ${results.length} 位联系人。` : '';

  return <dialog ref={dialog} className="contact-dialog" aria-labelledby="contact-title" onKeyDown={keyboard.onResultsKeyDown} onCancel={(event) => {
    event.preventDefault(); if (!keyboard.composing.current) cancel();
  }}>
    <h2 id="contact-title">新建会话</h2><p>通过用户名或昵称搜索联系人。</p>
    <form className="contact-search-form" onSubmit={(event) => { event.preventDefault(); void search(query); }}>
      <input {...keyboard.inputProps} autoFocus type="search" aria-label="搜索用户" placeholder="输入用户名或昵称（3–64 个字符）" value={query}
        onChange={(event) => {
          ++generation.current;
          pendingSearch.current = null;
          setQuery(event.currentTarget.value);
          setResults([]); setSearched(false); setError('');
          if (busy === 'search') setBusy(null);
        }} disabled={busy === 'open'} />
      <Button label={busy === 'search' ? '搜索中…' : '搜索'} type="submit" variant="primary" isDisabled={!!busy || !contactSearchQuery(query)} />
    </form>
    <p role="status" aria-label="联系人搜索状态" className={busy === 'open' || noResults ? undefined : 'visually-hidden'}>{status}</p>
    {error && <p role="alert" className="login-error">{error}</p>}
    <ul ref={keyboard.results} className="contact-results" aria-label="用户搜索结果" aria-busy={busy === 'search'}>
      {results.map((user, index) => <li key={user.userId}><button type="button" className="contact-result" aria-label={`与 ${user.displayName} 聊天`}
        aria-describedby={user.username ? `${descriptions}-${index}` : undefined} disabled={!!busy} onClick={() => { void open(user.userId); }}>
        <span className="contact-avatar" aria-hidden="true">{user.displayName.slice(0, 1).toUpperCase()}</span>
        <span><strong>{user.displayName}</strong>{user.username && <small id={`${descriptions}-${index}`}>@{user.username}</small>}</span>
      </button></li>)}
    </ul>
    <div className="dialog-actions"><Button label="取消" type="button" variant="secondary" onClick={cancel} /></div>
  </dialog>;
}
