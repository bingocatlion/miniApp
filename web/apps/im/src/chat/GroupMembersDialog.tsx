import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';
import type { ConfirmedImScope } from '../session/scope';
import type { GroupInfoField, GroupMembershipAction, GroupRoster, PrivateMessagingPort, PrivatePeer } from './contracts';
import type { PrivateChatService } from './PrivateChatService';
import { contactSearchQuery } from './contactSearch';
import { isGroupCreationRejection } from './groupCreation';
import { canChangeMembership, clearMembership, readMembership, saveMembership, type GroupMembershipCheckpoint } from './groupMembership';
import { useSearchKeyboard } from './useSearchKeyboard';

interface Props {
  scope: ConfirmedImScope;
  service: PrivateChatService;
  port: PrivateMessagingPort;
  reference: string;
  onClose(): void;
}

const pageSize = 25;
const roles = { creator: '群主', admin: '管理员', member: '成员' };
const labels = { invite: '邀请', remove: '移除', promote: '设为管理员', demote: '取消管理员' };
const infoLabels = { title: '群名称', about: '群简介' };

/** Displays a live, authorized roster and looks up public names for the visible page. */
export function GroupMembersDialog({ scope, service, port, reference, onClose }: Props) {
  const titleId = useId();
  const dialog = useRef<HTMLDialogElement>(null);
  const closeButton = useRef<HTMLButtonElement>(null);
  const confirmationCancel = useRef<HTMLButtonElement>(null);
  const confirmationFocus = useRef<{ opener: HTMLButtonElement; restore: boolean } | null>(null);
  const generation = useRef(0);
  const displayedMemberRevision = useRef('0');
  const active = useRef(false);
  const sending = useRef(false);
  const searchGeneration = useRef(0);
  const infoEditGeneration = useRef(0);
  const [view, setView] = useState<GroupRoster | null>(null);
  const [pending, setPending] = useState(true);
  const [error, setError] = useState('');
  const [page, setPage] = useState(0);
  const [profiles, setProfiles] = useState<Record<string, PrivatePeer>>({});
  const [operation, setOperation] = useState<GroupMembershipCheckpoint | null>(null);
  const [confirmation, setConfirmation] = useState<{ userId: string; action: GroupMembershipAction } | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [writeError, setWriteError] = useState('');
  const [inviteOpen, setInviteOpen] = useState(false);
  const [inviteQuery, setInviteQuery] = useState('');
  const [inviteResults, setInviteResults] = useState<PrivatePeer[]>([]);
  const [inviteSearching, setInviteSearching] = useState(false);
  const [infoEdit, setInfoEdit] = useState<{ field: GroupInfoField; original: string; value: string } | null>(null);
  const [infoSaving, setInfoSaving] = useState(false);
  const [infoError, setInfoError] = useState('');
  const canSend = !!port.changeGroupMembership && !!view && !pending && !submitting && !infoSaving;
  const inviteKeyboard = useSearchKeyboard(!canSend || inviteSearching);
  const inviteInput = inviteKeyboard.inputProps.ref;
  const canEditInfo = !!port.editGroupInfo && view?.canEditInfo === true;
  const canStartInfoEdit = canEditInfo && !pending && !submitting && !infoSaving;
  const confirmedProfile = confirmation && (profiles[confirmation.userId] ?? inviteResults.find(({ userId }) => userId === confirmation.userId));
  const infoLabel = infoEdit ? infoLabels[infoEdit.field] : '';
  const start = Math.min(page * pageSize, Math.max(0, Math.floor(((view?.members.length ?? 1) - 1) / pageSize) * pageSize));
  const members = view?.members.slice(start, start + pageSize) ?? [];
  const visibleProfileIds = members.map(({ userId }) => userId).join(',');

  useEffect(() => {
    displayedMemberRevision.current = '0';
  }, [reference]);

  /** Loads a new roster on demand and makes stale reads ineligible to update this dialog. */
  const refresh = useCallback(async () => {
    const current = ++generation.current;
    setPending(true); setError('');
    try {
      let roster: GroupRoster | null = null;
      for (let attempt = 0; attempt < 3; attempt++) {
        if (attempt > 0) await new Promise((resolve) => setTimeout(resolve, 250));
        roster = await service.readGroupRoster(reference);
        if (!roster || BigInt(roster.memberRevision) > BigInt(displayedMemberRevision.current) || attempt === 2) break;
      }
      if (generation.current === current && roster) {
        setView((previous) => previous && (BigInt(previous.memberRevision) > BigInt(roster.memberRevision)
          || BigInt(previous.infoRevision ?? '0') > BigInt(roster.infoRevision ?? '0')) ? previous : roster);
        if (!displayedMemberRevision.current || BigInt(roster.memberRevision) > BigInt(displayedMemberRevision.current)) {
          displayedMemberRevision.current = roster.memberRevision;
        }
      }
      return generation.current === current ? roster : null;
    } catch {
      if (generation.current === current) { setView(null); setError('暂时无法读取群成员，请重试。'); }
      return null;
    } finally {
      if (generation.current === current) setPending(false);
    }
  }, [reference, service]);

  useEffect(() => {
    active.current = true;
    dialog.current?.showModal();
    const unsubscribe = service.subscribeGroupRoster(reference, () => { void refresh(); });
    void refresh();
    return () => {
      unsubscribe?.();
      active.current = false;
      ++generation.current;
      ++searchGeneration.current;
    };
  }, [reference, refresh, service]);

  const groupId = view?.groupId;

  useEffect(() => {
    if (!groupId) return;
    try { setOperation(readMembership(scope, groupId)); }
    catch { setWriteError('本地群成员操作记录不可用。'); }
  }, [scope, groupId]);

  useEffect(() => {
    if (!view || operation?.memberRevision === undefined || BigInt(view.memberRevision) < BigInt(operation.memberRevision)) return;
    try { clearMembership(scope, view.groupId, operation.id); setOperation(null); }
    catch { setWriteError('无法清除已确认的本地操作。'); }
  }, [operation, scope, view]);

  // An action the user has not submitted must be chosen again if the confirmed roster invalidates it.
  useLayoutEffect(() => {
    if (!view) return;
    const inviteRevoked = inviteOpen && !view.canInvite;
    const confirmationRevoked = confirmation && !canChangeMembership(view, confirmation.userId, confirmation.action);
    if (!inviteRevoked && !confirmationRevoked) return;
    if (confirmationRevoked) {
      confirmationFocus.current = null;
      setConfirmation(null);
    }
    if (inviteRevoked) {
      ++searchGeneration.current;
      setInviteOpen(false);
      setInviteResults([]);
      setInviteSearching(false);
    }
    setWriteError('群成员或权限已变化，请重新选择。');
    closeButton.current?.focus({ preventScroll: true });
  }, [confirmation, inviteOpen, view]);

  // The initiating list action can be disabled or unmounted while confirmation is open.
  useLayoutEffect(() => {
    if (confirmation && confirmationFocus.current) {
      confirmationCancel.current?.focus({ preventScroll: true });
    } else if (confirmationFocus.current?.restore) {
      const { opener } = confirmationFocus.current;
      confirmationFocus.current = null;
      const target = opener.isConnected && !opener.disabled ? opener : inviteInput.current ?? closeButton.current;
      target?.focus({ preventScroll: true });
    }
  }, [confirmation, inviteInput]);

  // An unreadable roster is temporary. Only a confirmed revocation retires the editor.
  useLayoutEffect(() => {
    if (!infoEdit || view?.canEditInfo !== false) return;
    ++infoEditGeneration.current;
    setInfoEdit(null);
    setInfoError('群资料编辑权限已变化。');
    if (!dialog.current?.contains(document.activeElement)) closeButton.current?.focus({ preventScroll: true });
  }, [infoEdit, view?.canEditInfo]);

  useEffect(() => {
    if (!visibleProfileIds) return;
    let listening = true;
    for (const userId of visibleProfileIds.split(',')) {
      void port.verifyPeer(userId).then((profile) => {
        if (listening && profile.userId === userId) setProfiles((previous) => ({ ...previous, [userId]: profile }));
      }).catch(() => { if (listening) console.debug('im_group_member_public_profile_unavailable'); });
    }
    return () => { listening = false; };
  }, [port, visibleProfileIds]);

  /** Searches for users outside the current roster while the caller can still invite. */
  async function searchInvite() {
    const query = contactSearchQuery(inviteQuery);
    if (!query || inviteKeyboard.composing.current || !canSend || !view?.canInvite || inviteSearching) return;
    const current = ++searchGeneration.current;
    setInviteSearching(true); setWriteError(''); setInviteResults([]);
    try {
      const found = await port.searchUsers(query);
      if (active.current && searchGeneration.current === current) {
        const candidates = new Map(found.filter((user) => user.userId !== scope.userId).map((user) => [user.userId, user]));
        setInviteResults([...candidates.values()]);
      }
    } catch {
      if (active.current && searchGeneration.current === current) setWriteError('搜索失败，请稍后重试。');
    } finally {
      if (active.current && searchGeneration.current === current) setInviteSearching(false);
    }
  }

  /** Uses the displayed member identity as a confirmation, without changing the roster locally. */
  function choose(userId: string, action: GroupMembershipAction, opener: HTMLButtonElement) {
    if (!canSend || operation || !view || !canChangeMembership(view, userId, action)) return;
    confirmationFocus.current = { opener, restore: false };
    setWriteError(''); setConfirmation({ userId, action });
  }

  /** Dismisses an unsubmitted change and returns to the member action or invitation query. */
  function cancelConfirmation() {
    if (confirmationFocus.current) confirmationFocus.current.restore = true;
    setConfirmation(null);
  }

  /** Persists an explicit operation before RPC and waits for a corresponding current roster. */
  async function submit() {
    const change = port.changeGroupMembership;
    if (!change || !view || !canSend || sending.current) return;
    const group = view.groupId;
    sending.current = true; setSubmitting(true); setWriteError('');
    try {
      const saved = readMembership(scope, group);
      const next: GroupMembershipCheckpoint | null = saved ?? (confirmation && canChangeMembership(view, confirmation.userId, confirmation.action)
        ? { id: port.createClientMessageId(), ...confirmation } : null);
      if (!next || next.rejectedCode !== undefined) return;
      saveMembership(scope, group, next);
      if (active.current) {
        if (confirmation) closeButton.current?.focus({ preventScroll: true });
        confirmationFocus.current = null;
        setOperation(next); setConfirmation(null); setInviteOpen(false); setInviteResults([]); ++searchGeneration.current;
      }
      if (next.memberRevision === undefined) {
        try {
          const receipt = await change.call(port, next.id, group, next.userId, next.action);
          if (receipt.groupId !== group) throw new Error('群成员回执无效。');
          const confirmed = { ...next, memberRevision: receipt.memberRevision };
          saveMembership(scope, group, confirmed);
          if (active.current) setOperation(confirmed);
        } catch (cause) {
          const code = cause && typeof cause === 'object' && 'code' in cause ? cause.code : undefined;
          if (isGroupCreationRejection(code)) {
            const rejected = { ...next, rejectedCode: code };
            saveMembership(scope, group, rejected);
            if (active.current) { setOperation(rejected); await refresh(); }
          } else if (active.current) setWriteError('群成员操作尚未确认，请重试原操作。');
          return;
        }
      }
      if (active.current) await refresh();
    } catch {
      if (active.current) setWriteError('无法保存群成员操作，请重试。');
    } finally {
      sending.current = false;
      if (active.current) setSubmitting(false);
    }
  }

  /** Stops showing a terminal rejected checkpoint after explicit user action. */
  function dismissRejection() {
    if (!view || operation?.rejectedCode === undefined) return;
    try { clearMembership(scope, view.groupId, operation.id); setOperation(null); }
    catch { setWriteError('无法清除本地记录，请重试。'); }
  }

  /** Opens one field using the confirmed profile as its editing baseline. */
  function startInfoEdit(field: GroupInfoField) {
    if (!view || !canStartInfoEdit) return;
    ++infoEditGeneration.current;
    setInfoError('');
    setInfoEdit({ field, original: view[field], value: view[field] });
  }

  /** Saves one field and waits for the authorized profile to be read back before showing it. */
  async function saveInfo() {
    if (!infoEdit || !view || !canEditInfo || pending || infoSaving || submitting || sending.current) return;
    if (view[infoEdit.field] !== infoEdit.original) {
      setInfoError('其他设备已更新此字段。请重新打开编辑。');
      return;
    }
    const value = infoEdit.value.trim();
    const size = Array.from(value).length;
    if (value.includes('\0') || (infoEdit.field === 'title' ? size < 1 || size > 255 : size > 512)) {
      setInfoError(infoEdit.field === 'title' ? '群名称须为 1 到 255 个字符。' : '群简介最多 512 个字符。');
      return;
    }
    if (value === infoEdit.original) { setInfoEdit(null); return; }
    const editingGeneration = infoEditGeneration.current;
    sending.current = true;
    setInfoSaving(true);
    setInfoError('');
    try {
      await service.editGroupInfo(reference, infoEdit.field, value);
      if (!active.current) return;
      const updated = await refresh();
      if (!active.current || infoEditGeneration.current !== editingGeneration) return;
      if (updated?.[infoEdit.field] === value) setInfoEdit(null);
      else setInfoError('保存已确认，当前资料有待核对。');
    } catch {
      if (active.current) {
        await refresh();
        if (active.current && infoEditGeneration.current === editingGeneration) setInfoError('暂未确认保存结果，请核对当前群资料。');
      }
    } finally {
      sending.current = false;
      if (active.current) setInfoSaving(false);
    }
  }

  return <dialog ref={dialog} className="contact-dialog group-members-dialog" aria-labelledby={titleId} onKeyDown={inviteKeyboard.onResultsKeyDown}
    onCancel={(event) => {
      event.preventDefault();
      if (inviteKeyboard.composing.current) return;
      if (confirmation) cancelConfirmation();
      else onClose();
    }}>
    <h2 id={titleId}>群成员</h2>
    {view && <><p>{view.title} · {view.members.length} 人</p>{view.about && <p>{view.about}</p>}</>}
    {canEditInfo && !infoEdit && <div className="dialog-actions">
      <button type="button" disabled={!canStartInfoEdit} onClick={() => startInfoEdit('title')}>编辑群名称</button>
      <button type="button" disabled={!canStartInfoEdit} onClick={() => startInfoEdit('about')}>编辑群简介</button>
    </div>}
    {canEditInfo && infoEdit && <form className="group-members-operation" onSubmit={(event) => { event.preventDefault(); void saveInfo(); }}>
      {infoEdit.field === 'title'
        ? <input autoFocus aria-label={infoLabel} value={infoEdit.value} disabled={infoSaving} onChange={(event) => setInfoEdit({ ...infoEdit, value: event.currentTarget.value })} />
        : <textarea autoFocus aria-label={infoLabel} value={infoEdit.value} disabled={infoSaving} onChange={(event) => setInfoEdit({ ...infoEdit, value: event.currentTarget.value })} />}
      <div className="dialog-actions">
        <button type="button" disabled={infoSaving} onClick={() => { setInfoEdit(null); setInfoError(''); }}>取消编辑</button>
        <button type="submit" disabled={infoSaving || pending || submitting}>保存{infoLabel}</button>
      </div>
    </form>}
    {infoError && <p className="login-error" role="alert">{infoError}</p>}
    {pending && !view && <p role="status">正在读取群成员…</p>}
    {error && <p className="login-error" role="alert">{error}</p>}
    {writeError && <p className="login-error" role="alert">{writeError}</p>}
    {operation?.rejectedCode !== undefined && <div className="group-members-operation">
      <p role="alert">{operation.rejectedCode === 403 ? '没有权限执行此群成员操作。' : '网关拒绝了此群成员操作。'}</p>
      <button type="button" disabled={!view || submitting} onClick={dismissRejection}>清除本地记录</button>
    </div>}
    {operation?.memberRevision !== undefined && <p role="status">正在核对服务端群成员名单。</p>}
    {operation && operation.memberRevision === undefined && operation.rejectedCode === undefined && <div className="group-members-operation">
      <p role="status">{submitting ? '正在提交群成员操作…' : '已保存待确认的群成员操作。'}</p>
      {!submitting && <button type="button" disabled={!canSend} onClick={() => { void submit(); }}>重试原操作</button>}
    </div>}
    {confirmation && !operation && <div className="group-members-operation" role="group" aria-label="确认群成员操作">
      <p id={`${titleId}-confirmation-details`}>{labels[confirmation.action]} {confirmedProfile?.displayName ?? confirmation.userId}
        {confirmedProfile?.username && <> <small>@{confirmedProfile.username}</small></>}</p>
      <button ref={confirmationCancel} type="button" tabIndex={0} aria-describedby={`${titleId}-confirmation-details`} onClick={cancelConfirmation}>取消</button>
      <button type="button" tabIndex={0} aria-describedby={`${titleId}-confirmation-details`}
        disabled={!canSend || !view || !canChangeMembership(view, confirmation.userId, confirmation.action)}
        onClick={() => { void submit(); }}>确认操作</button>
    </div>}
    {view?.canInvite && !!port.changeGroupMembership && !operation && !confirmation && <div className="group-members-operation">
      <button type="button" disabled={!canSend || view.members.length >= 200} onClick={() => setInviteOpen(!inviteOpen)}>邀请成员</button>
      {inviteOpen && <>
        <form className="contact-search-form" onSubmit={(event) => { event.preventDefault(); void searchInvite(); }}>
          <input {...inviteKeyboard.inputProps} type="search" aria-label="搜索要邀请的用户" placeholder="按用户名或昵称搜索" value={inviteQuery}
            onChange={(event) => { ++searchGeneration.current; setInviteQuery(event.currentTarget.value); setInviteResults([]); setInviteSearching(false); }} />
          <button type="submit" disabled={!canSend || inviteSearching || !contactSearchQuery(inviteQuery)}>搜索</button>
        </form>
        <ul ref={inviteKeyboard.results} className="contact-results" aria-label="邀请搜索结果">
          {inviteResults.filter((user) => canChangeMembership(view, user.userId, 'invite')).map((user, index) => <li key={user.userId}>
            <button type="button" className="contact-result" aria-label={`邀请 ${user.displayName}`} aria-describedby={user.username ? `${titleId}-result-${index}` : undefined}
              disabled={!canSend} onClick={(event) => choose(user.userId, 'invite', event.currentTarget)}>
              <span><strong>{user.displayName}</strong>{user.username && <small id={`${titleId}-result-${index}`}>@{user.username}</small>}</span></button>
          </li>)}
        </ul>
      </>}
    </div>}
    {view && <ul className="group-members-list" aria-label="当前群成员">
      {members.map((member) => {
        const display = profiles[member.userId]?.displayName ?? `用户 ${member.userId}`;
        return <li key={member.userId}>
        <div><strong>{display}{member.userId === scope.userId ? '（你）' : ''}</strong>
          {profiles[member.userId]?.username && <small>@{profiles[member.userId].username}</small>}</div>
        <span>{roles[member.role]}</span>
        {port.changeGroupMembership && (['promote', 'demote', 'remove'] as const).filter((action) => canChangeMembership(view, member.userId, action)).map((action) =>
          <button key={action} type="button" aria-label={`${labels[action]} ${display}`}
            disabled={!canSend || !!operation || !!confirmation} onClick={(event) => choose(member.userId, action, event.currentTarget)}>{labels[action]}</button>)}
      </li>;
      })}
    </ul>}
    {view && view.members.length > pageSize && <nav aria-label="群成员分页" className="dialog-actions">
      <button type="button" disabled={start === 0} onClick={() => setPage(start / pageSize - 1)}>上一页</button>
      <button type="button" disabled={start + pageSize >= view.members.length} onClick={() => setPage(start / pageSize + 1)}>下一页</button>
    </nav>}
    <div className="dialog-actions"><button type="button" disabled={pending || submitting} onClick={() => { void refresh(); }}>刷新名单</button>
      <button ref={closeButton} type="button" onClick={onClose}>关闭</button></div>
  </dialog>;
}
