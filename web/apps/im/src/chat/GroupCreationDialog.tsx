import { useEffect, useId, useRef, useState } from 'react';
import { Button } from '@astryxdesign/core';
import type { ConfirmedImScope } from '../session/scope';
import type { PrivateMessagingPort, PrivatePeer } from './contracts';
import { contactSearchQuery } from './contactSearch';
import { clearGroupCreation, isGroupCreationRejection, readGroupCreation, saveGroupCreation, type GroupCreationCheckpoint } from './groupCreation';
import { useSearchKeyboard } from './useSearchKeyboard';

interface Props {
  scope: ConfirmedImScope;
  port: PrivateMessagingPort;
  pending: GroupCreationCheckpoint | null;
  onPending(value: GroupCreationCheckpoint | null): void;
  onOpen(groupId: string): Promise<boolean>;
  onClose(): void;
}

/** Searches public users, collects the initial roster, and presents the durable group outcome. */
export function GroupCreationDialog({ scope, port, pending, onPending, onOpen, onClose }: Props) {
  const name = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const lookup = useRef(0);
  const active = useRef(false);
  const sending = useRef(false);
  const [title, setTitle] = useState(pending?.title ?? '');
  const [query, setQuery] = useState('');
  const [results, setResults] = useState<PrivatePeer[]>([]);
  const [members, setMembers] = useState<PrivatePeer[]>([]);
  const [looking, setLooking] = useState(false);
  const [searched, setSearched] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState('');
  const validTitle = !!title.trim() && Array.from(title.trim()).length <= 255 && !title.includes('\0');
  const rejected = pending?.rejectedCode !== undefined;
  const keyboard = useSearchKeyboard(looking || submitting);

  useEffect(() => {
    active.current = true;
    dialog.current?.showModal();
    return () => { active.current = false; ++lookup.current; };
  }, []);

  /** Drops an earlier search after typing, closing or starting a different lookup. */
  async function search() {
    const text = contactSearchQuery(query);
    if (!text || keyboard.composing.current || looking || sending.current) return;
    const version = ++lookup.current;
    setError(''); setResults([]); setSearched(false); setLooking(true);
    try {
      const users = await port.searchUsers(text);
      if (lookup.current !== version) return;
      setResults([...new Map(users.filter((user) => user.userId !== scope.userId).map((user) => [user.userId, user])).values()]);
      setSearched(true);
    } catch {
      if (lookup.current === version) setError('搜索失败，请稍后重试。');
    } finally {
      if (lookup.current === version) setLooking(false);
    }
  }

  /** Rechecks the exact selected account before adding it to the draft roster. */
  async function add(userId: string) {
    const version = lookup.current;
    try {
      const user = await port.verifyPeer(userId);
      if (user.userId !== userId || userId === scope.userId) throw new Error('用户资料已变化。');
      if (lookup.current === version) setMembers((current) => current.some((row) => row.userId === userId) || current.length >= 199
        ? current : [...current, user]);
    } catch {
      if (lookup.current === version) setError('无法确认该用户，请重新搜索。');
    }
  }

  /** Writes the checkpoint first and retries a committed group by opening it without another RPC. */
  async function submit() {
    const create = port.createGroup;
    if (!create || rejected || sending.current || (!pending && (!validTitle || !members.length))) return;
    sending.current = true;
    ++lookup.current;
    setSubmitting(true); setLooking(false); setError('');
    try {
      const saved = readGroupCreation(scope);
      if (saved?.rejectedCode !== undefined) { onPending(saved); return; }
      let operation: GroupCreationCheckpoint = saved ?? {
        id: port.createClientMessageId(), title: title.trim(), memberIds: members.map((member) => member.userId).sort(),
      };
      saveGroupCreation(scope, operation);
      if (active.current) onPending(operation);
      let groupId = operation.groupId;
      if (!groupId) {
        try {
          groupId = await create.call(port, operation.id, operation.title, operation.memberIds);
          operation = { ...operation, groupId };
          saveGroupCreation(scope, operation);
          if (active.current) onPending(operation);
        } catch (cause) {
          const code = cause && typeof cause === 'object' && 'code' in cause ? cause.code : undefined;
          if (isGroupCreationRejection(code)) {
            if (saved || code === 409) {
              const outcome = { ...operation, rejectedCode: code };
              saveGroupCreation(scope, outcome);
              if (active.current) onPending(outcome);
            } else {
              clearGroupCreation(scope, operation.id);
              if (active.current) { onPending(null); setError('网关拒绝创建群聊，请核对成员和群名称。'); }
            }
          } else {
            console.debug('im_group_create_unconfirmed', cause instanceof Error ? cause.message : 'unknown');
            if (active.current) setError('暂未确认群聊是否已创建。请重试原请求。');
          }
          return;
        }
      }
      if (!active.current) return;
      try {
        if (!await onOpen(groupId)) throw new Error('群聊视图已变化。');
        clearGroupCreation(scope, operation.id);
        if (active.current) { onPending(null); onClose(); }
      } catch {
        if (active.current) setError('群聊已创建，当前无法打开。请稍后重试。');
      }
    } catch {
      if (active.current) setError('无法保存群聊创建记录。请重试。');
    } finally {
      sending.current = false;
      if (active.current) setSubmitting(false);
    }
  }

  /** Removes only the stopped local request after the user explicitly clears it. */
  function dismissRejected() {
    if (!pending || !rejected) return;
    try {
      clearGroupCreation(scope, pending.id);
      onPending(null);
      setError('');
    } catch { setError('无法清除本地记录，请重试。'); }
  }

  return <dialog ref={dialog} className="contact-dialog group-creation-dialog" aria-labelledby={name} onKeyDown={keyboard.onResultsKeyDown}
    onCancel={(event) => { event.preventDefault(); if (!sending.current && !keyboard.composing.current) onClose(); }}>
    <h2 id={name}>新建群聊</h2>
    <label className="group-creation-name">群名称<input autoFocus={!pending} value={pending?.title ?? title}
      onChange={(event) => setTitle(event.currentTarget.value)} disabled={!!pending || submitting} /></label>
    {rejected ? <p role="alert">网关拒绝继续处理原请求。已创建且仍可访问的群聊会出现在会话列表中。</p>
      : pending ? <p role="status">{pending.groupId ? '群聊已创建。' : `已保存包含 ${pending.memberIds.length} 位成员的创建请求。`}</p> : <>
      <form className="contact-search-form" onSubmit={(event) => { event.preventDefault(); void search(); }}>
        <input {...keyboard.inputProps} type="search" aria-label="搜索群成员" placeholder="按用户名或昵称搜索" value={query}
          onChange={(event) => { ++lookup.current; setQuery(event.currentTarget.value); setResults([]); setSearched(false); setLooking(false); }} />
        <Button label={looking ? '搜索中…' : '搜索'} type="submit" variant="secondary" isDisabled={looking || !contactSearchQuery(query)} />
      </form>
      {searched && !results.length && <p role="status">没有找到用户。</p>}
      <ul ref={keyboard.results} className="contact-results" aria-label="群成员搜索结果">
        {results.map((user, index) => <li key={user.userId}><button type="button" className="contact-result" aria-label={`添加 ${user.displayName}`}
          aria-describedby={user.username ? `${name}-result-${index}` : undefined}
          disabled={members.length >= 199 || members.some((member) => member.userId === user.userId)} onClick={() => { void add(user.userId); }}>
          <span><strong>{user.displayName}</strong>{user.username && <small id={`${name}-result-${index}`}>@{user.username}</small>}</span></button></li>)}
      </ul>
      {!!members.length && <ul className="group-creation-members" aria-label="已选群成员">
        {members.map((user, index) => <li key={user.userId}><span>{user.displayName}</span>
          {user.username && <small id={`${name}-selected-${index}`}>@{user.username}</small>}
          <button type="button" aria-label={`移除 ${user.displayName}`} aria-describedby={user.username ? `${name}-selected-${index}` : undefined}
            onClick={() => setMembers((list) => list.filter((member) => member.userId !== user.userId))}>×</button></li>)}
      </ul>}
    </>}
    {error && <p className="login-error" role="alert">{error}</p>}
    <div className="dialog-actions">
      <Button label="关闭" variant="secondary" onClick={onClose} isDisabled={submitting} />
      {rejected ? <Button label="清除本地记录" variant="primary" onClick={dismissRejected} isDisabled={submitting} />
        : <Button label={submitting ? '正在确认…' : pending?.groupId ? '打开群聊' : pending ? '重试创建' : '创建群聊'}
          variant="primary" onClick={() => { void submit(); }} isDisabled={submitting || (!pending && (!validTitle || !members.length))} />}
    </div>
  </dialog>;
}
