import { useLayoutEffect, useRef, useState } from 'react';
import { Button } from '@astryxdesign/core';
import type { ConversationSearchPage, ConversationSearchReveal } from './contracts';
import { useSearchKeyboard } from './useSearchKeyboard';

interface Props {
  onSearch(query: string, before?: string): Promise<ConversationSearchPage | null>;
  onReveal(sequence: string): Promise<ConversationSearchReveal>;
  onClose(): void;
}

/** Searches the selected conversation and keeps obsolete responses out of the results list. */
export function ConversationSearchDialog({ onSearch, onReveal, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const continuation = useRef<HTMLButtonElement>(null);
  const generation = useRef(0);
  const [query, setQuery] = useState('');
  const [page, setPage] = useState<ConversationSearchPage | null>(null);
  const [busy, setBusy] = useState<'search' | 'reveal' | null>(null);
  const [error, setError] = useState('');
  const [lastPageFocus, setLastPageFocus] = useState<{ sequence?: string } | null>(null);
  const keyboard = useSearchKeyboard(busy !== null);
  const keyword = query.trim();
  const valid = keyword.length > 0 && Array.from(keyword).length <= 64;

  useLayoutEffect(() => {
    const element = dialog.current;
    element?.showModal();
    return () => { ++generation.current; element?.close(); };
  }, []);

  // Move focus before removing the exhausted continuation, unless the user already moved it.
  useLayoutEffect(() => {
    if (!lastPageFocus) return;
    if (document.activeElement === continuation.current) {
      const match = lastPageFocus.sequence && keyboard.results.current?.querySelector<HTMLButtonElement>(
        `[data-search-sequence="${CSS.escape(lastPageFocus.sequence)}"]`,
      );
      (match || keyboard.inputProps.ref.current)?.focus();
    }
    setLastPageFocus(null);
  }, [lastPageFocus, keyboard.results, keyboard.inputProps.ref]);

  /** Scans the first range or continues from the last inspected sequence. */
  const search = async (before?: string) => {
    if (!valid || busy || keyboard.composing.current) return;
    const version = ++generation.current;
    setBusy('search');
    setError('');
    try {
      const result = await onSearch(keyword, before);
      if (generation.current === version && result) {
        if (before && !result.nextBefore && document.activeElement === continuation.current) {
          setLastPageFocus({ sequence: result.messages[0]?.sequence });
        }
        setPage((previous) => before && previous
          ? { ...result, messages: [...previous.messages, ...result.messages] } : result);
      }
    } catch {
      if (generation.current === version) setError('消息搜索失败，请重试。');
    } finally {
      if (generation.current === version) setBusy(null);
    }
  };

  /** Requests authoritative history before leaving the results. */
  const reveal = async (sequence: string) => {
    if (busy) return;
    const version = ++generation.current;
    setBusy('reveal');
    setError('');
    try {
      const result = await onReveal(sequence);
      if (generation.current === version && result === 'unavailable') {
        setPage((current) => current && { ...current, messages: current.messages.filter((message) => message.sequence !== sequence) });
        setError('这条消息已不可用。');
        keyboard.inputProps.ref.current?.focus({ preventScroll: true });
      }
    } catch { if (generation.current === version) setError('无法定位这条消息，请重新搜索。'); }
    finally { if (generation.current === version) setBusy(null); }
  };

  return <dialog ref={dialog} className="contact-dialog conversation-search-dialog" aria-labelledby="conversation-search-title"
    onKeyDown={keyboard.onResultsKeyDown}
    onCancel={(event) => { event.preventDefault(); if (busy !== 'reveal' && !keyboard.composing.current) onClose(); }}>
    <h2 id="conversation-search-title">搜索消息</h2>
    <form role="search" className="contact-search-form" onSubmit={(event) => { event.preventDefault(); void search(); }}>
      <input {...keyboard.inputProps} autoFocus type="search" aria-label="搜索此会话" placeholder="输入关键词" value={query} maxLength={128}
        readOnly={busy === 'reveal'} onChange={(event) => {
          ++generation.current;
          setQuery(event.currentTarget.value); setPage(null); setBusy(null); setError('');
        }} />
      <Button label={busy === 'search' ? '搜索中…' : '搜索'} type="submit" variant="primary" isDisabled={!!busy || !valid} />
    </form>
    {error && <p role="alert" className="login-error">{error}</p>}
    {page && !page.messages.length && <p role="status">{page.nextBefore ? '这段记录没有匹配消息。' : '没有找到匹配消息。'}</p>}
    <ul ref={keyboard.results} className="contact-results" aria-label="消息搜索结果">
      {page?.messages.map((message) => <li key={message.sequence}>
        <button type="button" className="contact-result" data-search-sequence={message.sequence} disabled={!!busy}
          onClick={() => { void reveal(message.sequence); }}>
          <span><strong>{message.text}</strong><small>{new Date(message.timestampMs).toLocaleString()}</small></span>
        </button>
      </li>)}
    </ul>
    <div className="dialog-actions">
      {(page?.nextBefore || lastPageFocus) && <Button ref={continuation} label="继续查找" type="button" variant="secondary"
        aria-disabled={!!busy || !page?.nextBefore} onClick={() => { if (page?.nextBefore) void search(page.nextBefore); }} />}
      <Button label="关闭" type="button" variant="secondary" isDisabled={busy === 'reveal'} onClick={onClose} />
    </div>
  </dialog>;
}
