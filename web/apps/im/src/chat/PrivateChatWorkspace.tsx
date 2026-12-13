import { Fragment, useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from 'react';
import type { MouseEvent } from 'react';
import { Button } from '@astryxdesign/core';
import type { ConfirmedImScope, CurrentDeviceSession, DeviceManagement } from '../session/scope';
import type { GroupInvalidation, IncomingMessageNotice, MessageReactionEmoji, MessageTarget, PrivateMessage, PrivateMessagingPort, PrivatePeer, PrivateReply } from './contracts';
import { MessageAttachmentCard } from '../components/MessageAttachmentCard';
import { AttachmentDropZone } from '../components/AttachmentDropZone';
import { useFileDropTarget } from '../components/useFileDropTarget';
import { PrivateChatService } from './PrivateChatService';
import type { PrivateConversationView, PrivateReplyDraft } from './PrivateChatService';
import { isGroupUnavailable } from './privateConversation';
import { ContactDialog } from './ContactDialog';
import { contactSearchQuery } from './contactSearch';
import { isImeKey } from './useSearchKeyboard';
import { ContactProfileDialog } from './ContactProfileDialog';
import { GroupCreationDialog } from './GroupCreationDialog';
import { GroupMembersDialog } from './GroupMembersDialog';
import { readGroupCreation } from './groupCreation';
import { ConversationSearchDialog } from './ConversationSearchDialog';
import { ForwardDialog } from './ForwardDialog';
import { TextEditComposer } from './TextEditComposer';
import { RetractionDialog } from './RetractionDialog';
import { MessageReactions } from './MessageReactions';
import { MessageNotificationControl } from './MessageNotificationControl';
import { AccountDeviceDialog } from './AccountDeviceDialog';
import { useChatViewport } from './useChatViewport';
import { useConversationTyping } from './useConversationTyping';
import { useGroupMessageAuthors } from './useGroupMessageAuthors';
import { conversationListPath, readConversationLink, readConversationMessage } from './conversationLocation';
import type { BrowserMessagePush } from '../session/browserMessagePush';
import type { BrowserCallAccess } from '../sdk/browserCallAccess';
import { PrivateCallDialog } from './PrivateCallDialog';
import { usePrivateCalls } from './usePrivateCalls';

interface Props {
  scope: ConfirmedImScope;
  port: PrivateMessagingPort;
  subscribeConnectivity?(scope: ConfirmedImScope, listener: (connected: boolean) => void): () => void;
  readCurrentDevice?(): Promise<CurrentDeviceSession | null>;
  deviceManagement?: DeviceManagement;
  browserPush?: BrowserMessagePush;
  calls?: BrowserCallAccess;
  syncLocation?: boolean;
  onLogout(): Promise<void>;
}

interface ComposerDraft {
  text: string;
  reply?: PrivateReplyDraft;
}

interface DialogPageFocus {
  trigger: HTMLButtonElement;
  visibleRows: Set<HTMLButtonElement>;
  loaded: boolean;
}

/** Treats fractional scroll offsets near the physical bottom as live-follow mode. */
function timelineAtEnd(element: HTMLElement): boolean {
  return element.clientHeight > 0 && element.scrollTop + element.clientHeight >= element.scrollHeight - 8;
}

/** Creates account resources in an effect so StrictMode replay never reuses a disposed model. */
export function PrivateChatWorkspace({ scope, port, subscribeConnectivity, readCurrentDevice, deviceManagement, browserPush, calls, syncLocation, onLogout }: Props) {
  const [service, setService] = useState<PrivateChatService | null>(null);
  useEffect(() => {
    const model = new PrivateChatService(scope, port, () => `conv_${crypto.randomUUID()}`);
    setService(model);
    return () => model.dispose();
  }, [scope, port]);
  return service ? <PrivateChatView service={service} scope={scope} port={port} subscribeConnectivity={subscribeConnectivity}
    readCurrentDevice={readCurrentDevice} deviceManagement={deviceManagement} browserPush={browserPush} calls={calls}
    syncLocation={syncLocation} onLogout={onLogout} /> : <p role="status">正在准备会话…</p>;
}

/** Renders private application state and invokes the service without handling wire identifiers. */
function PrivateChatView({ service, scope, port, subscribeConnectivity, readCurrentDevice, deviceManagement, browserPush, calls, syncLocation, onLogout }: Props & { service: PrivateChatService }) {
  const timeline = useRef<HTMLDivElement>(null);
  const followTail = useRef(true);
  const historyAnchor = useRef<ReturnType<typeof firstVisibleMessageAnchor>>(null);
  const concealedReading = useRef<{ id: string; anchor: NonNullable<ReturnType<typeof firstVisibleMessageAnchor>> } | null>(null);
  /** Samples scrolling before a model update can replace the currently rendered history. */
  const subscribe = useCallback((notify: () => void) => service.subscribe(() => {
    const element = timeline.current;
    const anchor = historyAnchor.current;
    if (element?.clientHeight && (anchor || service.isLoadingOlder()) && element.scrollTop !== anchor?.scrollTop) {
      followTail.current = timelineAtEnd(element);
      historyAnchor.current = firstVisibleMessageAnchor(element);
    }
    notify();
  }), [service]);
  const snapshot = useSyncExternalStore(subscribe, service.getSnapshot);
  const [connected, setConnected] = useState(true);
  useEffect(() => subscribeConnectivity?.(scope, setConnected), [scope, subscribeConnectivity]);
  const call = usePrivateCalls(calls, scope, connected, port);
  const [contactQuery, setContactQuery] = useState<string | null>(null);
  const [contactProfileReference, setContactProfileReference] = useState<string | null>(null);
  const [accountOpen, setAccountOpen] = useState(false);
  const [groupCreationOpen, setGroupCreationOpen] = useState(false);
  const [groupMembersReference, setGroupMembersReference] = useState<string | null>(null);
  const [groupCreation, setGroupCreation] = useState(() => {
    if (!port.createGroup) return null;
    try { return readGroupCreation(scope); }
    catch { console.debug('im_group_creation_storage_unavailable'); return null; }
  });
  const [searchReference, setSearchReference] = useState<string | null>(null);
  const [forwardSelection, setForwardSelection] = useState<{ id: string; message: PrivateMessage } | null>(null);
  const [editSelection, setEditSelection] = useState<{ id: string; message: PrivateMessage; text: string } | null>(null);
  const [retractSelection, setRetractSelection] = useState<{ id: string; target: MessageTarget } | null>(null);
  const [historyJump, setHistoryJump] = useState<{ id: string; sequence: string } | null>(null);
  const [replyLookup, setReplyLookup] = useState<'pending' | 'unavailable' | 'failed' | null>(null);
  const [self, setSelf] = useState<PrivatePeer | null>(null);
  const [profileFailed, setProfileFailed] = useState(false);
  useEffect(() => {
    let active = true;
    void port.verifyPeer(scope.userId).then((peer) => {
      if (active && peer.userId === scope.userId) setSelf(peer);
    })
      .catch(() => { if (active) setProfileFailed(true); });
    return () => { active = false; };
  }, [port, scope.userId]);
  const [error, setError] = useState('');
  const [attachmentSelectionError, setAttachmentSelectionError] = useState<{ conversationId: string; names: string[] } | null>(null);
  const [routeError, setRouteError] = useState('');
  const [listContinuationFailed, setListContinuationFailed] = useState(false);
  const [search, setSearch] = useState('');
  const composingSearch = useRef(false);
  const contactSearch = contactSearchQuery(search) ? search.trim() : null;
  const listQuery = search.trim().toLocaleLowerCase();
  const usernameQuery = search.trim().replace(/^@/, '').toLowerCase();
  const matchesUsername = (username?: string) => !!usernameQuery && !!username?.toLowerCase().includes(usernameQuery);
  const matchingConversations = snapshot.conversations.filter(({ label, username }) =>
    label.toLocaleLowerCase().includes(listQuery) || matchesUsername(username));
  const conversationNames = useMemo(() => {
    const counts = new Map<string, number>();
    for (const { label } of snapshot.conversations) counts.set(label, (counts.get(label) ?? 0) + 1);
    return counts;
  }, [snapshot.conversations]);
  const [drafts, setDrafts] = useState<Record<string, ComposerDraft>>({});
  const [detailOpen, setDetailOpen] = useState(false);
  const narrow = useNarrowLayout();
  const viewport = useChatViewport();
  const [sendingConversationId, setSendingConversationId] = useState<string | null>(null);
  const [pinning, setPinning] = useState(false);
  const [markingUnread, setMarkingUnread] = useState(false);
  const composing = useRef(false);
  const draftInput = useRef<HTMLTextAreaElement>(null);
  const conversationList = useRef<HTMLElement>(null);
  const [dialogPageFocus, setDialogPageFocus] = useState<DialogPageFocus | null>(null);
  const conversationHeading = useRef<HTMLHeadingElement>(null);
  const routeRead = useRef<AbortController | null>(null);
  const observedPath = useRef<string | null>(null);
  const [scrolledBack, setScrolledBack] = useState(false);
  const previousSelection = useRef<string | null>(null);
  const loadingOlder = service.isLoadingOlder();
  const hasMoreConversations = service.hasMoreConversations();
  const loadingConversations = service.isLoadingMoreConversations();
  const selected = snapshot.conversations.find((item) => item.id === snapshot.selectedId);
  const callPeerId = calls && selected && service.selectedPrivatePeerId(selected.id);
  const selectedId = selected?.id;
  const sending = sendingConversationId !== null;
  const hasPendingSend = selectedId !== undefined && (sendingConversationId === selectedId || service.hasPendingMessages());
  const senderLabelBase = useId();
  const groupAuthors = useGroupMessageAuthors(selected?.kind === 'group' && connected && (!narrow || detailOpen) ? selected.id : null,
    snapshot.messages, port);
  const groupDisplayNames = useMemo(() => {
    const counts = new Map<string, number>();
    for (const author of groupAuthors.values()) {
      if (author) counts.set(author.displayName, (counts.get(author.displayName) ?? 0) + 1);
    }
    return counts;
  }, [groupAuthors]);
  const hasLink = !!selectedId && service.hasPersistedDialog(selectedId);
  const mobileConversation = narrow && detailOpen ? selected?.id : undefined;
  const liveConversation = connected && port.subscribeIncoming && (!narrow || detailOpen) ? selectedId : undefined;
  const sidebarDialogOpen = contactQuery !== null || groupCreationOpen || accountOpen;
  const searchOpen = searchReference !== null && searchReference === selected?.id && (!narrow || detailOpen);
  const searchLabel = port.searchMessages ? '搜索消息' : '搜索消息（当前版本暂不可用）';
  const pinLabel = selected?.pinRank ? '取消置顶' : '置顶会话';
  const unreadLabel = selected?.unreadMark ? '取消未读标记' : '标为未读';
  const typing = useConversationTyping(service, selected && connected && (!narrow || detailOpen)
    ? selected.id : null);
  const conversationType = selected ? selected.kind === 'group' ? '群聊' : '私聊' : '选择一个会话，开始聊天';
  const typingLabel = selected?.kind === 'group' ? `${typing.count} 人正在输入…` : '正在输入…';
  const composerDraft = snapshot.selectedId ? drafts[snapshot.selectedId] : undefined;
  const draft = composerDraft?.text ?? '';
  const draftReply = composerDraft?.reply;
  const withdrawnReply = draftReply && snapshot.messages.some((message) =>
    message.retracted && message.sequence === draftReply.targetSequence) ? draftReply : undefined;
  const reply = withdrawnReply ? undefined : draftReply;
  const canReply = !!port.queueTextReply && !!selected;
  const failedMessages = service.getFailedMessages();
  const uncertainMessages = service.getUncertainTextSubmissions();
  const forwardRejection = service.forwardRejection();
  const attachments = service.getAttachments();
  const rejectedAttachmentNames = attachmentSelectionError?.conversationId === selectedId ? attachmentSelectionError?.names : undefined;
  const loadedMessages = useMemo(
    () => new Map(snapshot.messages.map((message) => [messageKey(message), message])),
    [snapshot.messages],
  );
  const editRow = editSelection?.id === selected?.id && editSelection
    ? timelineMessage(loadedMessages, editSelection.message) : undefined;
  const forwardRow = forwardSelection?.id === selected?.id && forwardSelection
    ? timelineMessage(loadedMessages, forwardSelection.message) : undefined;
  const retractRow = retractSelection?.id === selected?.id && retractSelection
    ? timelineMessage(loadedMessages, retractSelection.target) : undefined;
  const editing = editRow && !editRow.retracted ? editSelection : null;
  const retracting = retractRow && !retractRow.retracted ? retractSelection : null;

  /** Stages files for the view that accepted the drag, picker selection, or paste. */
  const stageAttachments = (files: File[]) => {
    if (!selectedId || service.getSnapshot().selectedId !== selectedId) return;
    const names = service.selectAttachments(files);
    setAttachmentSelectionError(names.length ? { conversationId: selectedId, names } : null);
  };
  const dropScope = selected && port.attachmentUploads && (!narrow || detailOpen) && !editing ? selected.id : null;
  const fileDrop = useFileDropTarget(dropScope ? stageAttachments : undefined, dropScope);

  useLayoutEffect(() => {
    if (editRow?.retracted) setEditSelection(null);
    if (forwardRow?.retracted) setForwardSelection(null);
    if (retractRow?.retracted) setRetractSelection(null);
    if (withdrawnReply) {
      const id = withdrawnReply.conversationId;
      setDrafts((current) => current[id]?.reply === withdrawnReply ? {
        ...current, [id]: { text: current[id].text },
      } : current);
    }
  }, [editRow, forwardRow, retractRow, withdrawnReply]);

  /** Opens a separate editor for the authored row and suspends composer typing notifications. */
  const startEdit = (message: PrivateMessage) => {
    if (!selected || !service.canEdit(message)) return;
    const job = service.getMessageRevision(selected.id, message);
    typing.activity.current(false);
    setEditSelection({ id: selected.id, message, text: job?.kind === 'edit' ? job.text : message.text });
  };

  /** Restores focus to the regular draft once the editor closes in its original conversation. */
  const closeEdit = (id: string) => {
    setEditSelection((current) => current?.id === id ? null : current);
    requestAnimationFrame(() => {
      if (previousSelection.current === id) draftInput.current?.focus({ preventScroll: true });
    });
  };

  /** Moves within the active timeline and gives keyboard focus to the original message. */
  const jumpToMessage = (sequence: string) => {
    const list = timeline.current;
    const target = list?.querySelector<HTMLElement>(`[data-message-sequence="${sequence}"]`);
    if (!list || !target) return;
    followTail.current = false;
    historyAnchor.current = null;
    const bounds = target.getBoundingClientRect();
    list.scrollTop += bounds.top - list.getBoundingClientRect().top - (list.clientHeight - bounds.height) / 2;
    setScrolledBack(list.clientHeight > 0 && !timelineAtEnd(list));
    target.focus({ preventScroll: true });
  };

  /** Restores keyboard focus to the selected or first available list region. */
  const focusList = () => {
    requestAnimationFrame(() => {
      const list = conversationList.current;
      (list?.querySelector<HTMLButtonElement>('.conversation-row[aria-pressed="true"]') ?? list)?.focus();
    });
  };

  /** Keeps the keyboard trigger in the list until its page has been rendered. */
  const loadMoreDialogs = (event: MouseEvent<HTMLButtonElement>) => {
    if (service.isLoadingMoreConversations() || !service.hasMoreConversations()) return;
    const trigger = event.currentTarget;
    const list = conversationList.current;
    const request = event.detail === 0 && list && document.activeElement === trigger
      ? { trigger, visibleRows: new Set(list.querySelectorAll<HTMLButtonElement>('.conversation-row')) }
      : null;
    if (request) setDialogPageFocus({ ...request, loaded: false });
    setListContinuationFailed(false);
    void service.loadMoreConversations().then(() => {
      if (request) setDialogPageFocus({ ...request, loaded: true });
    }, () => {
      if (request) setDialogPageFocus(null);
      setListContinuationFailed(true);
    });
  };

  useLayoutEffect(() => {
    if (!dialogPageFocus?.loaded) return;
    const { trigger, visibleRows } = dialogPageFocus;
    const list = conversationList.current;
    if (list && document.activeElement === trigger) {
      const next = Array.from(list.querySelectorAll<HTMLButtonElement>('.conversation-row'))
        .find((row) => !visibleRows.has(row));
      (next ?? (hasMoreConversations ? trigger : list)).focus();
    }
    setDialogPageFocus(null);
  }, [dialogPageFocus, hasMoreConversations]);

  /** Prevents an earlier link lookup from superseding explicit user navigation. */
  const cancelRouteRead = () => {
    routeRead.current?.abort();
    routeRead.current = null;
    setRouteError('');
    setReplyLookup(null);
  };

  /** Focuses a loaded quote or follows its exact key into earlier history. */
  const openReply = async (id: string, reply: PrivateReply, original?: PrivateMessage) => {
    if (replyLookup === 'pending') return;
    cancelRouteRead();
    if (original) { jumpToMessage(original.sequence); return; }

    const request = new AbortController();
    routeRead.current = request;
    setReplyLookup('pending');
    try {
      const result = await service.revealEarlierReply(id, reply, request.signal);
      if (request.signal.aborted) return;
      if (result.state === 'opened') setHistoryJump({ id, sequence: result.sequence });
      setReplyLookup(result.state === 'unavailable' ? 'unavailable' : null);
    } catch {
      if (!request.signal.aborted) setReplyLookup('failed');
    } finally {
      if (routeRead.current === request) routeRead.current = null;
    }
  };

  /** Records the current reading anchor before the browser hides the mobile timeline. */
  const rememberReadingPosition = () => {
    const element = timeline.current;
    if (!element?.clientHeight) return;
    const id = service.getSnapshot().selectedId;
    const anchor = (!timelineAtEnd(element) || service.isShowingSearchContext()) && firstVisibleMessageAnchor(element);
    concealedReading.current = id && anchor ? { id, anchor } : null;
  };

  /** Returns to the retained list and restores keyboard focus to its selected conversation. */
  const backToList = () => {
    cancelRouteRead();
    rememberReadingPosition();
    setSearchReference(null);
    setContactProfileReference(null);
    setDetailOpen(false);
    if (syncLocation && readConversationLink(location.pathname)) {
      history.pushState(null, '', conversationListPath);
      observedPath.current = conversationListPath;
    }
    focusList();
  };

  /** Refreshes the same mobile conversation without discarding the reader's loaded history window. */
  const openFromList = async (id: string) => {
    cancelRouteRead();
    setError('');
    setSearchReference(null);
    const saved = concealedReading.current;
    if (!narrow || detailOpen || saved?.id !== id || service.getSnapshot().selectedId !== id) {
      concealedReading.current = null;
      setDetailOpen(true);
      await service.selectConversation(id).catch(showError);
      return;
    }

    const attempt = new AbortController();
    routeRead.current = attempt;
    try {
      await service.refresh();
      if (attempt.signal.aborted) return;
      if (service.getSnapshot().selectedId !== id) {
        setRouteError('当前账号无法打开此会话。');
        focusList();
        return;
      }
      concealedReading.current = null;
      followTail.current = false;
      historyAnchor.current = saved.anchor;
      setDetailOpen(true);
    } catch (cause) {
      if (!attempt.signal.aborted) {
        setRouteError(isGroupUnavailable(cause) ? '当前账号无法打开此会话。' : '暂时无法打开此会话，请重试。');
        if (document.activeElement === document.body) focusList();
      }
    } finally {
      if (routeRead.current === attempt) routeRead.current = null;
    }
  };

  // Mounts only in the authenticated workspace. Browser back and forward use the same authorization path.
  useEffect(() => {
    if (!syncLocation) return;
    const readLocation = () => {
      const path = location.pathname;
      const around = readConversationMessage(location.hash);
      const locationKey = around ? path + location.hash : path;
      if (locationKey === observedPath.current) return;
      const previousPath = observedPath.current;
      observedPath.current = locationKey;
      cancelRouteRead();
      setSearchReference(null);
      setContactProfileReference(null);
      const token = readConversationLink(path);
      if (!token) {
        if (path === '/login') {
          history.replaceState(null, '', conversationListPath);
          observedPath.current = conversationListPath;
        }
        if (previousPath === null) return;
        rememberReadingPosition();
        setDetailOpen(false);
        if (globalThis.matchMedia?.('(max-width: 925px)').matches) focusList();
        else service.clearSelection();
        return;
      }
      concealedReading.current = null;
      setDetailOpen(false);
      const attempt = new AbortController();
      routeRead.current = attempt;
      void service.openConversationLinkTarget(token, attempt.signal, around).then((opened) => {
        if (attempt.signal.aborted) return;
        routeRead.current = null;
        if (opened) {
          if (opened.sequence) setHistoryJump({ id: opened.id, sequence: opened.sequence });
          else if (around && location.pathname === path && readConversationMessage(location.hash) === around) {
            history.replaceState(history.state, '', path + location.search);
            observedPath.current = path;
          }
          setDetailOpen(true);
        }
        else {
          setRouteError('当前账号无法打开此会话链接。');
          service.clearSelection();
        }
      }, (cause) => {
        if (attempt.signal.aborted) return;
        routeRead.current = null;
        setRouteError(isGroupUnavailable(cause) ? '当前账号无法打开此会话链接。' : '暂时无法打开此会话链接，请刷新页面重试。');
        service.clearSelection();
      });
    };
    readLocation();
    window.addEventListener('popstate', readLocation);
    return () => {
      window.removeEventListener('popstate', readLocation);
      routeRead.current?.abort();
      routeRead.current = null;
      observedPath.current = null;
    };
  }, [service, syncLocation]);

  // A locally opened contact receives a deep link once its dialog appears in the authenticated list.
  useEffect(() => {
    if (!syncLocation || !detailOpen || !selectedId || routeRead.current) return;
    let active = true;
    void service.getConversationLink(selectedId).then((link) => {
      if (!active || routeRead.current || service.getSnapshot().selectedId !== selectedId) return;
      const path = link ?? conversationListPath;
      if (path === location.pathname) return;
      history.pushState(null, '', path);
      observedPath.current = path;
    }).catch(() => console.debug('im_conversation_link_unavailable'));
    return () => { active = false; };
  }, [detailOpen, hasLink, selectedId, service, syncLocation]);

  // The selected list row becomes hidden when a narrow chat opens. Move focus without opening the keyboard.
  useLayoutEffect(() => {
    const heading = conversationHeading.current;
    if (mobileConversation && !sidebarDialogOpen && !heading?.closest('main')?.contains(document.activeElement)) {
      heading?.focus({ preventScroll: true });
    }
  }, [mobileConversation, sidebarDialogOpen]);

  /** Shows controlled domain messages while keeping SDK credentials and transport details out of the view. */
  const showError = (cause: unknown) => {
    const code = cause && typeof cause === 'object' && 'code' in cause && typeof cause.code === 'number' ? cause.code : 'unknown';
    const kind = cause instanceof TypeError ? 'TypeError' : cause instanceof RangeError ? 'RangeError' : cause instanceof Error ? 'Error' : 'SdkError';
    console.debug('im_private_operation_failed', kind, code);
    const sdkKinds = ['NotReady', 'InvalidInput', 'SerializationError', 'NotConnected', 'HistoryInvalidated', 'HistoryFetchFailed', 'InternalError', 'InvalidIdentity', 'ApiError'];
    if (cause && typeof cause === 'object' && 'kind' in cause && typeof cause.kind === 'string' && sdkKinds.includes(cause.kind)) console.debug('im_private_sdk_kind', cause.kind);
    const safe = ['会话标识无效。', '联系人身份不匹配。', '消息不能为空。', '消息发送失败。', '当前会话无法发送回复。', '回复发送暂不可用。', '当前会话无法置顶。', '当前会话无法标记未读。', '当前消息无法回应。'];
    setError(isGroupUnavailable(cause) ? '你已无法访问该群聊。'
      : cause instanceof Error && safe.includes(cause.message) ? cause.message : '消息操作失败，请重试。');
  };

  /** Opens the notification's exact message through the current conversation authority. */
  const openNotifiedConversation = async (notice: IncomingMessageNotice) => {
    cancelRouteRead();
    const request = new AbortController();
    routeRead.current = request;
    setSearchReference(null);
    setError('');
    try {
      const options = { signal: request.signal, around: notice.sequence };
      const opened = await (notice.kind === 'group' ? service.openCreatedGroup(notice.id, options) : service.openUser(notice.id, options));
      if (!opened || request.signal.aborted) return;
      if (opened.sequence) setHistoryJump({ id: opened.id, sequence: opened.sequence });
      setDetailOpen(true);
    } catch (cause) { if (!request.signal.aborted) showError(cause); }
    finally { if (routeRead.current === request) routeRead.current = null; }
  };

  /** Requests the selected dialog's new pin state and waits for confirmed ordering. */
  const changePin = async () => {
    if (!selected || !connected || pinning) return;
    setPinning(true);
    setError('');
    try { await service.setDialogPinned(selected.id, !selected.pinRank); }
    catch (cause) { if (previousSelection.current === selected.id) showError(cause); }
    finally { setPinning(false); }
  };

  /** Requests the selected dialog's manual mark and waits for the confirmed snapshot. */
  const changeUnread = async () => {
    if (!selected || !connected || markingUnread) return;
    setMarkingUnread(true);
    setError('');
    try { await service.setDialogUnread(selected.id, !selected.unreadMark); }
    catch (cause) { if (previousSelection.current === selected.id) showError(cause); }
    finally { setMarkingUnread(false); }
  };

  useEffect(() => {
    /** Schedules one coalesced refresh for committed SDK invalidations. */
    const changed = (event?: GroupInvalidation) => {
      if (event) service.invalidateGroup(event.groupId);
      void service.refresh().catch(showError);
    };
    const unsubscribe = port.subscribeChanges(changed);
    const timer = setInterval(() => { void service.refreshDelivery().catch(showError); }, 500);
    return () => { unsubscribe(); clearInterval(timer); };
  }, [service, port]);

  /** Refreshes the retained workspace when the SDK restores the same authenticated bearer. */
  useEffect(() => {
    if (connected) void service.refresh().catch(showError);
  }, [connected, service]);

  /** Acknowledges only messages visible at the end of the active browser's timeline. */
  const markVisible = () => {
    const element = timeline.current;
    if (connected && !searchOpen && (!narrow || detailOpen) && document.visibilityState === 'visible'
        && element && timelineAtEnd(element) && !document.querySelector('dialog[open]')) {
      void service.markSelectedRead(snapshot).catch(showError);
    }
  };

  /** Returns keyboard focus to the latest timeline, reloading only when leaving a history context. */
  const returnToLatest = () => {
    const element = timeline.current;
    if (!element || !selectedId) return;
    followTail.current = true;
    historyAnchor.current = null;
    if (service.isShowingSearchContext()) {
      element.focus({ preventScroll: true });
      void service.selectConversation(selectedId).catch(showError);
      return;
    }
    element.scrollTop = element.scrollHeight;
    setScrolledBack(false);
    element.focus({ preventScroll: true });
    markVisible();
  };

  useLayoutEffect(() => {
    if (previousSelection.current !== snapshot.selectedId) {
      const lostSelection = previousSelection.current !== null && snapshot.selectedId === null;
      followTail.current = true;
      historyAnchor.current = null;
      if (concealedReading.current?.id !== snapshot.selectedId) concealedReading.current = null;
      previousSelection.current = snapshot.selectedId;
      setContactProfileReference(null);
      if (lostSelection && !routeRead.current && !routeError) {
        if (narrow) backToList();
        else if (syncLocation && readConversationLink(location.pathname)) {
          history.replaceState(null, '', conversationListPath);
          observedPath.current = conversationListPath;
        }
      }
    }
    const element = timeline.current;
    const anchor = historyAnchor.current;
    if (element) {
      if (followTail.current) element.scrollTop = element.scrollHeight;
      else if (anchor) {
        const message = element.querySelector<HTMLElement>(`[data-message-sequence="${anchor.sequence}"]`);
        if (message) element.scrollTop += message.getBoundingClientRect().top - element.getBoundingClientRect().top - anchor.offset;
      }
      if (anchor) {
        anchor.scrollTop = element.scrollTop;
        if (!loadingOlder) historyAnchor.current = null;
      }
    }
    setScrolledBack(!!element && element.clientHeight > 0 && !timelineAtEnd(element));
    if (historyJump && !searchOpen) {
      if (historyJump.id === snapshot.selectedId) jumpToMessage(historyJump.sequence);
      setHistoryJump(null);
    }
  }, [snapshot.messages, snapshot.selectedId, failedMessages.length, uncertainMessages.length, detailOpen, narrow, loadingOlder, viewport?.height, viewport?.top, historyJump, searchOpen, routeError]);

  // Composer and other layout changes can resize the timeline without changing its message snapshot.
  useLayoutEffect(() => {
    const element = timeline.current;
    if (!element || typeof ResizeObserver !== 'function') return;
    const observer = new ResizeObserver(() => {
      if (followTail.current && element.clientHeight > 0 && !timelineAtEnd(element)) {
        element.scrollTop = element.scrollHeight;
      }
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    markVisible();
    document.addEventListener('visibilitychange', markVisible);
    document.addEventListener('close', markVisible, true);
    document.addEventListener('focusin', markVisible);
    return () => {
      document.removeEventListener('visibilitychange', markVisible);
      document.removeEventListener('close', markVisible, true);
      document.removeEventListener('focusin', markVisible);
    };
  }, [snapshot.messages, snapshot.selectedId, service, detailOpen, narrow, connected, searchOpen]);

  /** Keeps the first visible canonical message at the same viewport offset while earlier content is prepended. */
  const loadOlder = () => {
    const element = timeline.current;
    if (!element || loadingOlder) return;
    if (element.querySelector('.history-control')?.contains(document.activeElement)) element.focus({ preventScroll: true });
    followTail.current = false;
    historyAnchor.current = firstVisibleMessageAnchor(element);
    void service.loadOlder().catch(showError);
  };

  /** Clears only the exact draft that moved to the SDK outbox or a pending confirmation row. */
  const send = async () => {
    if (sending || !composerDraft?.text.trim() || !selected) return;
    draftInput.current?.focus({ preventScroll: true });
    typing.activity.current(false);
    const id = selected.id;
    setSendingConversationId(id); setError('');
    const submitted = composerDraft;
    try {
      await service.sendText(submitted.text, reply);
      setDrafts((current) => current[id] === submitted ? { ...current, [id]: { text: '' } } : current);
    }
    catch (cause) { showError(cause); }
    finally { setSendingConversationId(null); }
  };

  /** Returns keyboard focus before an attachment action removes its focused control. */
  const focusAfterAttachmentAction = (event: MouseEvent<HTMLButtonElement>) => {
    if (event.detail === 0 && event.currentTarget === document.activeElement) {
      draftInput.current?.focus({ preventScroll: true });
    }
  };

  /** Uses composer text for a new attachment and preserves it during a replacement upload. */
  const sendAttachment = async (id: string, event: MouseEvent<HTMLButtonElement>) => {
    if (!selected) return;
    const submitted = composerDraft;
    const attachment = attachments.find((file) => file.id === id);
    const restoringUpload = attachment?.reupload || (attachment?.stage === 'rejected' && attachment.rejection === 404);
    const reusesCaption = restoringUpload || attachment?.stage === 'submit-uncertain' || attachment?.stage === 'submit-failed';
    if (!reusesCaption && (reply || Array.from(draft).length > 1024)) {
      setError(reply ? '请先取消回复，再发送附件。' : '附件说明最多 1024 个字符。');
      return;
    }
    focusAfterAttachmentAction(event);
    setError('');
    typing.activity.current(false);
    const accepted = await service.sendAttachment(id, draft);
    if (!restoringUpload && accepted && accepted.caption === draft && !reply) {
      setDrafts((current) => current[selected.id] === submitted
        ? { ...current, [selected.id]: { text: '' } } : current);
    }
  };

  /** Keeps the keyboard and text paste behavior in the active composer. */
  const draftField = (id: string) => <textarea ref={draftInput} id="message-draft" value={draft} aria-describedby="message-draft-shortcuts"
    placeholder="输入消息…" rows={1} maxLength={4096}
    onChange={(event) => {
      const value = event.currentTarget.value;
      setDrafts((current) => ({ ...current, [id]: { ...current[id], text: value } }));
      typing.activity.current(!!value.trim());
    }}
    onBlur={() => typing.activity.current(false)}
    onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}
    onKeyDown={(event) => {
      if (event.key === 'Enter' && !event.shiftKey && !isImeKey(event, composing.current)) {
        event.preventDefault(); void send();
      }
    }} />;

  /** Selects a committed message in the active conversation without replacing the text. */
  const startReply = (targetSequence: string, preview: string) => {
    if (!canReply || !selected) return;
    const id = selected.id;
    setDrafts((current) => ({ ...current, [id]: {
      text: current[id]?.text ?? '', reply: { conversationId: id, targetSequence, preview },
    } }));
    draftInput.current?.focus();
  };

  /** Removes only the selected target and returns keyboard focus to the composer. */
  const cancelReply = () => {
    if (!selected) return;
    const id = selected.id;
    setDrafts((current) => ({ ...current, [id]: { text: current[id]?.text ?? '' } }));
    draftInput.current?.focus();
  };

  /** Restores a terminally rejected message without discarding another draft or sending it again. */
  const restoreFailed = (id: string) => {
    if (!selected || draft || reply || sending) return;
    const failedDraft = service.takeFailedMessage(id);
    if (failedDraft === undefined) return;
    setDrafts((current) => ({ ...current, [selected.id]: failedDraft }));
    draftInput.current?.focus();
  };

  const composerTarget = editing ? 'message-edit-draft' : 'message-draft';
  return <>
    <a className="skip-link" href="#conversation-list" tabIndex={0} onClick={(event) => {
      event.preventDefault();
      if (narrow) backToList();
      else conversationList.current?.focus();
    }}>跳转到会话列表</a>
    <UnreadMessageStatus conversations={snapshot.conversations} activeConversation={liveConversation} />
    <CurrentConversationMessageStatus service={service} reference={liveConversation} />
    <div className="im-shell chat-shell" style={viewport} data-detail-open={detailOpen} onKeyDown={(event) => {
      if (event.key === 'Escape' && !event.defaultPrevented && !isImeKey(event, composing.current)
          && narrow && detailOpen && !sidebarDialogOpen) backToList();
    }}>
      <aside className="im-sidebar chat-sidebar" aria-label="消息导航" hidden={narrow && detailOpen}>
        <header className="sidebar-header"><div className="sidebar-title"><span className="app-mark" aria-hidden="true">m</span><h1>消息</h1></div>
          <div className="sidebar-actions">
            {port.createGroup && <button type="button" className="new-group-button"
              onClick={() => setGroupCreationOpen(true)}>{groupCreation ? '继续创建群聊' : '新建群聊'}</button>}
            <button type="button" className="icon-button new-chat-button" aria-label="新建会话" title="新建会话" aria-haspopup="dialog"
              onClick={(event) => { event.currentTarget.focus(); setContactQuery(''); }}><ChatIcon /></button>
          </div>
        </header>
        <div className="conversation-search"><SearchIcon /><input type="search" aria-label="搜索会话" placeholder="搜索会话" value={search}
          onChange={(event) => setSearch(event.currentTarget.value)}
          onCompositionStart={() => { composingSearch.current = true; }} onCompositionEnd={() => { composingSearch.current = false; }}
          onKeyDown={(event) => {
            if (event.key !== 'Enter' || isImeKey(event, composingSearch.current) || !contactSearch) return;
            event.preventDefault();
            setContactQuery(contactSearch);
          }} />
          {contactSearch && <button type="button" aria-haspopup="dialog"
            onClick={(event) => { event.currentTarget.focus(); setContactQuery(contactSearch); }}>搜索用户</button>}
        </div>
        {routeError && <p className="chat-error" role="alert">{routeError}</p>}
        <nav id="conversation-list" ref={conversationList} aria-label="会话列表" aria-busy={loadingConversations} tabIndex={-1} className="chat-conversations">
          <h2 className="section-title">全部消息</h2>
          {!snapshot.conversations.length && !hasMoreConversations && <p className="empty-list">搜索用户，开启一段对话。</p>}
          {listQuery && !hasMoreConversations && !matchingConversations.length && <p className="empty-list" role="status">没有找到会话。</p>}
          {matchingConversations.map((conversation) => <button type="button" key={conversation.id}
            className={`conversation-row ${snapshot.selectedId === conversation.id ? 'is-selected' : ''}`}
            aria-pressed={snapshot.selectedId === conversation.id}
            onClick={() => { void openFromList(conversation.id); }}>
            <span className="contact-avatar" aria-hidden="true">{conversation.label.slice(0, 1).toUpperCase()}</span>
            <span className="conversation-summary"><span className="conversation-identity"><bdi className="conversation-name">{conversation.label}</bdi>
              {conversation.username && ((conversationNames.get(conversation.label) ?? 0) > 1 || matchesUsername(conversation.username))
                && <bdi className="conversation-username" dir="ltr">@{conversation.username}</bdi>}</span>
              <span className="conversation-preview">{snapshot.selectedId === conversation.id && snapshot.messages.length ? messagePreview(snapshot.messages.at(-1)!) : '点击查看消息'}</span></span>
            {!!conversation.pinRank && <span className="conversation-pin" role="img" aria-label="已置顶"><PinIcon /></span>}
            {conversation.unreadMark && <span className="unread-mark" role="img" aria-label="已标为未读" />}
            {conversation.unread > 0 && <span className="unread-badge" aria-label={`${conversation.unread} 条未读`}>{conversation.unread}</span>}
          </button>)}
          {(hasMoreConversations || loadingConversations || dialogPageFocus) && <div className="history-control conversation-more">
            {listContinuationFailed && <p role="alert">会话加载失败，请重试。</p>}
            <button type="button" aria-disabled={loadingConversations} onClick={loadMoreDialogs}>
              {loadingConversations ? '正在加载会话…' : '加载更多会话'}
            </button>
          </div>}
        </nav>
        <label className="public-username-label">我的用户名<input readOnly value={self?.username ?? ''} placeholder={profileFailed ? '暂时无法加载用户名' : '正在加载…'} onFocus={(event) => event.currentTarget.select()} /></label>
        <footer className="sidebar-footer"><span className={`connection-dot${connected ? ' is-online' : ''}`} aria-hidden="true" />
          <span role="status">{connected ? '已连接' : '正在重连…'}</span>
          {readCurrentDevice && <button type="button" className="account-device-toggle" aria-haspopup="dialog"
            onClick={(event) => { event.currentTarget.focus(); setAccountOpen(true); }}>账号与设备</button>}
          {port.subscribeIncoming && <MessageNotificationControl scope={scope} connected={connected} subscribe={port.subscribeIncoming}
            background={browserPush} onOpen={(notice) => { void openNotifiedConversation(notice); }} />}
          <Button label="退出登录" variant="secondary" onClick={() => { void onLogout(); }} /></footer>
      </aside>
      <main className="im-content chat-content" aria-label="消息会话" hidden={narrow && !detailOpen} {...fileDrop.handlers}>
        {fileDrop.isDragging && <div className="chat-file-drop-indicator" role="status">松开放入文件</div>}
        <header className="chat-header">{selected && narrow && <button type="button" className="icon-button back-button" aria-label="返回会话列表" onClick={backToList}><BackIcon /></button>}
          {selected && selected.kind !== 'group' ? <button type="button" className="contact-avatar header-avatar"
            aria-label="联系人资料" title="联系人资料" aria-haspopup="dialog"
            onClick={(event) => { event.currentTarget.focus(); setContactProfileReference(selected.id); }}>
            {selected.label.slice(0, 1).toUpperCase()}
          </button> : <span className="contact-avatar header-avatar" aria-hidden="true">{selected?.label.slice(0, 1).toUpperCase() ?? 'm'}</span>}
          <div className="chat-heading"><h2 ref={conversationHeading} tabIndex={-1}>{selected?.label ?? '你的消息'}</h2>
            {selected && <a className="skip-link" href={`#${composerTarget}`} tabIndex={0} onClick={(event) => {
              event.preventDefault();
              document.getElementById(composerTarget)?.focus({ preventScroll: true });
            }}>{editing ? '跳转到编辑输入框' : '跳转到消息输入框'}</a>}
            <p aria-live="polite">{narrow && !connected ? <span aria-hidden="true">正在重连…</span>
              : typing.count > 0 ? typingLabel : conversationType}</p></div>
          {selected && <div className="chat-actions">
            {callPeerId && callPeerId !== scope.userId &&
              <button type="button" className="icon-button" aria-label="发起通话" title="发起通话" aria-haspopup="dialog" disabled={!connected}
                onClick={(event) => {
                  event.currentTarget.focus();
                  void call.pick({ userId: callPeerId, label: selected.label });
                }}><PhoneIcon /></button>}
            {selected.kind === 'group' && port.getGroupRoster && <button type="button" className="chat-members-button"
              onClick={() => setGroupMembersReference(selected.id)}>群成员</button>}
            {(scrolledBack || service.isShowingSearchContext()) && <button type="button" className="chat-latest"
              onClick={returnToLatest}>返回最新</button>}
            <button type="button" className="icon-button" aria-label={searchLabel}
              title={port.searchMessages ? searchLabel : '当前消息组件版本暂不支持会话内搜索'}
              disabled={!connected || !port.searchMessages} onClick={() => setSearchReference(selected.id)}><SearchIcon /></button>
            {service.canPinDialog(selected.id) && <button type="button"
              className={`icon-button chat-pin${selected.pinRank ? ' is-pinned' : ''}`}
              aria-label={pinLabel} title={pinLabel} disabled={!connected || pinning}
              onClick={() => { void changePin(); }}><PinIcon /></button>}
            {service.hasPersistedDialog(selected.id) && <button type="button" className="icon-button chat-unread"
              aria-label={port.setDialogUnread ? unreadLabel : '标为未读（当前版本暂不可用）'} aria-pressed={!!selected.unreadMark}
              title={port.setDialogUnread ? unreadLabel : '当前消息组件版本暂不支持标记未读'}
              disabled={!connected || !port.setDialogUnread || markingUnread}
              onClick={() => { void changeUnread(); }}><UnreadIcon /></button>}
          </div>}
        </header>
        <span className="visually-hidden" role="status" aria-label="连接状态">
          {narrow && detailOpen ? connected ? '消息连接已建立。' : '消息连接正在重连。' : ''}
        </span>
        {error && <div className="chat-error"><p role="alert">{error}</p><Button label="重新加载" variant="secondary" onClick={() => { setError(''); void service.refresh().catch(showError); }} /></div>}
        {replyLookup && <div className="history-control">
          <span role="status">{replyLookup === 'pending' ? '正在查找原消息…' : replyLookup === 'unavailable' ? '当前历史中找不到原消息。' : '读取原消息失败，请重试。'}</span>
          {replyLookup === 'pending' && <button type="button" onClick={() => {
            cancelRouteRead(); timeline.current?.focus({ preventScroll: true });
          }}>取消查找原消息</button>}
        </div>}
        {forwardRejection !== undefined ? <div className="chat-error"><p role="alert">转发失败。{deliveryRejection(forwardRejection)}</p>
          <Button label="关闭提示" variant="secondary" onClick={() => service.dismissForwardRejection()} /></div>
          : service.hasPendingForward() && <p className="forward-status" role="status">转发消息等待发送</p>}
        <div role="log" aria-label="聊天记录" aria-live="off" aria-busy={loadingOlder} tabIndex={-1} className="message-list" ref={timeline} onScroll={() => {
          const element = timeline.current;
          if (element?.clientHeight) {
            followTail.current = timelineAtEnd(element);
            setScrolledBack(!followTail.current);
          }
          markVisible();
        }}>
          {!selected && <div className="chat-welcome"><span className="welcome-mark" aria-hidden="true"><ChatIcon /></span><h2>让对话发生</h2><p>选择左侧会话，或搜索用户开启聊天。</p><Button label="开始新对话" variant="primary" onClick={() => setContactQuery('')} /></div>}
          {selected && !snapshot.messages.length && !failedMessages.length && !uncertainMessages.length && <p className="chat-welcome">发一条消息，打个招呼。</p>}
          {selected && snapshot.messages.length > 0 && <div className="history-control">
            {service.canLoadOlder() ? <button type="button" onClick={loadOlder} disabled={loadingOlder}>{loadingOlder ? '正在加载…' : '加载更早消息'}</button>
              : <span>已到会话开头</span>}
          </div>}
          {snapshot.messages.map((message, index, messages) => {
            const quoted = message.reply;
            const original = quoted && loadedMessages.get(messageKey(quoted));
            const quote = original?.retracted ? '原消息已撤回'
              : message.reply?.quote?.text ?? (original ? messagePreview(original) : '原消息内容暂不可用');
            const date = new Date(message.timestampMs);
            const day = localHistoryDate(date);
            const previous = messages[index - 1];
            const dateHeading = (!previous || day !== localHistoryDate(new Date(previous.timestampMs))) &&
              <h3 className="message-day"><time dateTime={day}>{date.toLocaleDateString('zh-CN', { dateStyle: 'long' })}</time></h3>;
            const label = message.outgoing ? '我发送的消息' : '收到的消息';
            const senderLabelId = selected?.kind === 'group' && !message.outgoing ? `${senderLabelBase}-${message.sequence}` : undefined;
            const sender = senderLabelId ? groupAuthors.get(message.authorId) : undefined;
            const senderLabel = senderLabelId && <div className="message-author" id={senderLabelId}>
              <bdi>{sender?.displayName ?? '群成员'}</bdi>
              {sender?.username && (groupDisplayNames.get(sender.displayName) ?? 0) > 1 && <> <bdi className="message-author-username">@{sender.username}</bdi></>}
            </div>;
            if (message.retracted) return <Fragment key={messageKey(message)}>
              {dateHeading}
              <article data-message-sequence={message.sequence} tabIndex={-1} aria-label={label}
                aria-describedby={senderLabelId} className="message-bubble is-retracted">
                {senderLabel}
                <p>消息已撤回</p>
                <time className="message-meta" dateTime={date.toISOString()}>{date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</time>
              </article>
            </Fragment>;
            const editable = message.editable && message.outgoing && message.authorId === scope.userId && !message.attachment;
            const revision = selected && service.getMessageRevision(selected.id, message);
            const edit = revision?.kind === 'edit' ? revision : undefined;
            const retract = revision?.kind === 'retract' ? revision : undefined;
            const reaction = revision?.kind === 'reaction' ? revision : undefined;
            const retractFailed = retract?.stage === 'failed' || retract?.stage === 'rejected';
            const editFailed = edit?.stage === 'rejected' || edit?.stage === 'failed';
            const reactionFailed = reaction?.stage === 'failed' || reaction?.stage === 'rejected';
            const revisionPending = !!revision && revision.stage !== 'failed' && revision.stage !== 'rejected';
            const submitReaction = selected && port.queueReaction
              ? (emoji: MessageReactionEmoji, remove: boolean) => {
                void service.setMessageReaction(selected.id, message, emoji, remove).catch((failure: unknown) => {
                  if (service.getMessageRevision(selected.id, message)?.stage !== 'failed') showError(failure);
                });
              } : undefined;
            return <Fragment key={messageKey(message)}>{dateHeading}<article data-message-sequence={message.sequence} tabIndex={-1}
              aria-label={label} aria-describedby={senderLabelId} className={`message-bubble ${message.outgoing ? 'is-outgoing' : ''}`}>
              {senderLabel}
              {message.forwardedFrom && <div className="message-forward-origin">{message.forwardedFrom.authorName ? `转发自 ${message.forwardedFrom.authorName}` : '转发消息'}</div>}
              {quoted && selected && <blockquote className="message-reply" aria-label="引用消息">
                <button type="button" className="message-reply-jump" aria-label={`跳转到原消息：${quote}`}
                  aria-disabled={replyLookup === 'pending'} onClick={() => { void openReply(selected.id, quoted, original); }}>
                  <span>回复</span><span className="message-reply-preview">{quote}</span>
                </button>
              </blockquote>}
              {message.attachment && (!narrow || detailOpen) && <MessageAttachmentCard key={`${snapshot.selectedId}:${message.attachment.fileId}`}
                attachment={message.attachment} read={port.readAttachment} readRange={port.readAttachmentRange} />}
              {message.text && <p>{message.text}</p>}
              <MessageReactions key={selected?.id} reactions={message.reactions ?? []} pending={revisionPending} onSelect={submitReaction} />
              {edit && (editFailed
                ? <div className="edit-status is-rejected"><span role="alert">{editRejection(edit.rejection)}</span>
                  <button type="button" className="reply-message" disabled={!!editing} onClick={() => startEdit(message)}>继续编辑</button></div>
                : <div className="edit-status" role="status">{edit.stage === 'committed' ? '正在同步编辑后的正文' : '等待编辑确认'}</div>)}
              {retract && (retractFailed
                ? <div className="edit-status is-rejected" role="alert">{retractionRejection(retract.rejection)}</div>
                : <div className="edit-status" role="status">{retract.stage === 'committed' ? '正在同步撤回状态' : '等待撤回确认'}</div>)}
              {reaction && (reactionFailed
                ? <div className="edit-status is-rejected"><span role="alert">{reaction.rejection === undefined ? '回应未加入发件箱。'
                  : reaction.rejection === 404 ? '回应失败。原消息或会话不可用。' : `回应失败。${deliveryRejection(reaction.rejection)}`}</span>
                  <button type="button" className="reply-message" onClick={() => submitReaction?.(reaction.emoji, reaction.remove)}>重试回应</button></div>
                : <div className="edit-status" role="status">{reaction.stage === 'committed' ? '正在同步回应' : '等待回应确认'}</div>)}
              <div className="message-meta">
                {canReply && <button type="button" className="reply-message" aria-label="回复这条消息"
                  onClick={() => startReply(message.sequence, messagePreview(message))}>回复</button>}
                {port.queueForward && selected && <button type="button" className="reply-message" aria-label="转发这条消息"
                  disabled={message.noForwards} title={message.noForwards ? '此消息禁止转发' : undefined}
                  onClick={() => setForwardSelection({ id: selected.id, message })}>转发</button>}
                {editable && !editFailed && <button type="button" className="reply-message"
                  aria-label={port.queueTextEdit ? '编辑这条消息' : '编辑这条消息（当前版本暂不可用）'}
                  title={port.queueTextEdit ? undefined : '当前消息组件版本暂不支持编辑'}
                  disabled={!port.queueTextEdit || revisionPending || !!editing}
                  onClick={() => startEdit(message)}>编辑</button>}
                {selected && service.ownsMessage(message) && <button type="button" className="reply-message"
                  aria-label={port.queueRetraction ? '撤回这条消息' : '撤回这条消息（当前版本暂不可用）'}
                  title={port.queueRetraction ? undefined : '当前消息组件版本暂不支持撤回'}
                  disabled={!port.queueRetraction || revisionPending || !!editing}
                  onClick={() => setRetractSelection({ id: selected.id, target: {
                    authorId: message.authorId, randomId: message.randomId, sequence: message.sequence,
                  } })}>{retractFailed ? '重试撤回' : '撤回'}</button>}
                {message.edited && <span>已编辑</span>}
                <time dateTime={date.toISOString()}>{date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</time>
                {message.outgoing && <span>{service.isMessageRead(message.sequence) ? '已读' : '已发送'}</span>}</div>
            </article></Fragment>;
          })}
          {failedMessages.map(({ id, text, code, forward }) =>
            <article key={id} aria-label="发送失败的消息" className="message-bubble is-outgoing is-failed">
              <p>{text}</p>
              <div className="message-meta">
                <span>{deliveryRejection(code)}</span>
                {!forward && <button type="button" className="retry-message" disabled={!!draft || !!reply || sending} onClick={() => restoreFailed(id)}>编辑重发</button>}
              </div>
            </article>)}
          {uncertainMessages.map(({ id, text, reply, retrying }) =>
            <article key={id} aria-label="提交结果待确认的消息" className="message-bubble is-outgoing">
              {reply && <div className="message-reply"><span>回复消息</span></div>}
              <p>{text}</p>
              <div className="message-meta">
                <span role="status">{retrying ? '正在重试提交' : '消息提交结果待确认'}</span>
                <button type="button" className="retry-message" disabled={retrying || !connected}
                  onClick={() => { void service.retryTextSubmission(id); }}>重试发送</button>
              </div>
            </article>)}
        </div>
        {editing ? <TextEditComposer key={`${editing.id}:${editing.message.sequence}`} original={editing.message.text}
          initialText={editing.text} onSave={(text) => service.editText(editing.id, editing.message, text)}
          onClose={() => closeEdit(editing.id)} />
          : selected && <form className="message-composer" onSubmit={(event) => { event.preventDefault(); void send(); }} onKeyDown={(event) => {
          if (reply && event.key === 'Escape' && !isImeKey(event, composing.current)) {
            event.stopPropagation();
            cancelReply();
          }
        }}>
          <label className="visually-hidden" htmlFor="message-draft">消息</label>
          <div className="composer-field">
            {reply && <div className="composer-reply" role="group" aria-label="正在回复">
              <div><strong>回复</strong><span>{reply.preview}</span></div>
              <button type="button" aria-label="取消回复" onClick={cancelReply}>×</button>
            </div>}
            {attachments.length > 0 && <ul className="composer-attachments" aria-label="待发送附件">
              {attachments.map((file) => <li key={file.id}>
                <bdi>{file.name}</bdi>
                {file.stage === 'uploading' && <progress aria-label={`${file.name} 上传进度`} value={file.uploadedBytes || undefined} max={file.size} />}
                <span role="status" aria-atomic="true" className={file.stage === 'upload-failed' ? undefined : 'visually-hidden'}>
                  {file.stage === 'upload-failed' && <><bdi className="visually-hidden">{file.name}。</bdi><span>附件上传中断</span></>}
                </span>
                {file.stage === 'submit-failed' && <span role="status">附件未提交，可以重试或移除。</span>}
                {file.stage === 'submit-uncertain' && <span role="status">附件提交结果待确认</span>}
                {(file.stage === 'submitting' || file.stage === 'queued') && <span role="status">正在提交附件</span>}
                {file.stage === 'rejected' && <span role="alert">{file.rejection === 404 ? '附件不可用，可重新上传。' : '服务器拒绝发送附件'}</span>}
                {file.stage === 'rejected' && file.rejection === 404 &&
                  <button type="button" onClick={(event) => void sendAttachment(file.id, event)}>重新上传附件</button>}
                {(file.stage === 'selected' || file.stage === 'upload-failed' || file.stage === 'submit-failed' || file.stage === 'submit-uncertain') && <button type="button" onClick={(event) => void sendAttachment(file.id, event)}>
                  {file.stage === 'selected' ? '发送附件' : '重试附件'}
                </button>}
                {(file.stage === 'selected' || file.stage === 'uploading' || file.stage === 'upload-failed' || file.stage === 'submit-failed' || file.stage === 'rejected') && <button type="button" onClick={(event) => {
                  focusAfterAttachmentAction(event);
                  service.removeAttachment(file.id);
                }}>
                  {file.stage === 'uploading' ? '取消附件' : '移除附件'}
                </button>}
              </li>)}
            </ul>}
            {port.attachmentUploads ? <AttachmentDropZone key={selected.id} externalDropTarget onFiles={stageAttachments}>
              {draftField(selected.id)}
            </AttachmentDropZone> : draftField(selected.id)}
            {port.attachmentUploads && <p role="status" aria-atomic="true"
              className={rejectedAttachmentNames ? 'composer-attachment-feedback' : 'visually-hidden'}>
              {rejectedAttachmentNames && <>无法添加 <bdi>{rejectedAttachmentNames.join('、')}</bdi>。文件须大于 0 B 且不超过 32 MiB。</>}
            </p>}
            <span id="message-draft-shortcuts" className={hasPendingSend ? 'visually-hidden' : 'composer-hint'}>
              Enter 发送 · Shift + Enter 换行
            </span>
            <span role="status" aria-atomic="true" className={hasPendingSend ? 'composer-hint' : 'visually-hidden'}>
              {hasPendingSend ? '正在发送消息…' : ''}
            </span>
          </div>
          <button className="send-button" aria-label="发送" title="发送" type="submit" disabled={sending || !draft.trim()}><SendIcon /></button>
        </form>}
      </main>
    </div>
    {contactQuery !== null && <ContactDialog port={port} selfId={scope.userId} initialQuery={contactQuery} onClose={() => setContactQuery(null)} onOpen={async (userId, signal) => {
      cancelRouteRead();
      if (!await service.openUser(userId, { signal }) || signal.aborted) return false;
      if (contactQuery) setSearch('');
      setDetailOpen(true);
      return true;
    }} onError={showError} />}
    {readCurrentDevice && <AccountDeviceDialog open={accountOpen} self={self} readCurrentDevice={readCurrentDevice}
      deviceManagement={deviceManagement} onClose={() => setAccountOpen(false)} />}
    {call.notice && <p className="call-notice" role="status">{call.notice}</p>}
    {(call.picker || call.call) && <PrivateCallDialog picker={call.picker} call={call.call}
      onStart={(deviceId, video) => { void call.start(deviceId, video); }}
      onAnswer={(video) => { void call.answer('accept', video); }}
      onCancel={call.call?.status === 'incoming' || call.call?.status === 'declining' ? () => { void call.answer('reject'); }
        : call.call ? () => { void call.end(); } : call.cancel} />}
    {selected && selected.kind !== 'group' && contactProfileReference === selected.id && (!narrow || detailOpen) && <ContactProfileDialog
      key={selected.id} service={service} reference={selected.id} connected={connected} onClose={() => setContactProfileReference(null)} />}
    {groupCreationOpen && port.createGroup && <GroupCreationDialog scope={scope} port={port} pending={groupCreation}
      onPending={setGroupCreation} onClose={() => setGroupCreationOpen(false)}
      onOpen={async (groupId) => {
        cancelRouteRead();
        const opened = await service.openCreatedGroup(groupId);
        if (opened) { setSearchReference(null); setError(''); setDetailOpen(true); }
        return opened !== null;
      }} />}
    {selected?.kind === 'group' && groupMembersReference === selected.id && (!narrow || detailOpen) && <GroupMembersDialog
      key={selected.id} scope={scope} service={service} port={port} reference={selected.id} onClose={() => setGroupMembersReference(null)} />}
    {forwardSelection && forwardRow && !forwardRow.retracted && !forwardRow.noForwards && <ForwardDialog preview={messagePreview(forwardRow)}
      hasCaption={!!forwardRow.attachment && !!forwardRow.text}
      conversations={snapshot.conversations} hasMore={hasMoreConversations} onLoadMore={() => service.loadMoreConversations()}
      onForward={(destination, options) => service.forwardMessage(forwardSelection.id, forwardSelection.message.sequence, destination, options)}
      onClose={() => setForwardSelection(null)} />}
    {retracting && <RetractionDialog onConfirm={() => service.retractMessage(retracting.id, retracting.target)}
      onClose={() => setRetractSelection(null)} />}
    {searchOpen && selected && <ConversationSearchDialog key={selected.id}
      onSearch={(query, before) => service.searchConversation(selected.id, query, before)}
      onReveal={async (sequence) => {
        const result = await service.revealSearchResult(selected.id, sequence);
        if (result !== 'opened') return result;
        followTail.current = false;
        historyAnchor.current = null;
        setHistoryJump({ id: selected.id, sequence });
        setSearchReference(null);
        return result;
      }} onClose={() => setSearchReference(null)} />}
  </>;
}

/** Announces increases for known conversations without moving focus or reading historical counts. */
function UnreadMessageStatus({ conversations, activeConversation }: {
  conversations: readonly PrivateConversationView[]; activeConversation?: string;
}) {
  const previousCounts = useRef(new Map<string, number>());
  const [notice, setNotice] = useState({ revision: 0, text: '' });

  useEffect(() => {
    const previous = previousCounts.current;
    const counts = new Map(conversations.map(({ id, unread }) => [id, unread]));
    previousCounts.current = counts;
    if ([...previous].every(([id, unread]) => counts.get(id) === unread)) return;
    const increased = conversations.filter(({ id, unread }) => id !== activeConversation && unread > (previous.get(id) ?? unread));
    const text = increased.length > 3 ? `有 ${increased.length} 个会话的未读消息增加。`
      : increased.map(({ label, unread }) => `${label} 有 ${unread} 条未读消息。`).join(' ');
    setNotice((current) => ({ revision: current.revision + 1, text }));
  }, [conversations, activeConversation]);

  return <span className="visually-hidden" role="status" aria-label="未读消息">
    <span key={notice.revision}>{notice.text}</span>
  </span>;
}

/** Coalesces current arrivals into one count without putting the history into a live region. */
function CurrentConversationMessageStatus({ service, reference }: { service: PrivateChatService; reference?: string }) {
  const [notice, setNotice] = useState({ revision: 0, count: 0 });
  useLayoutEffect(() => {
    setNotice({ revision: 0, count: 0 });
    if (!reference) return;
    let count = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let active = true;
    const unsubscribe = service.subscribeCurrentIncoming(reference, () => {
      count++;
      if (timer !== undefined) return;
      timer = setTimeout(() => {
        const batch = count;
        count = 0;
        timer = undefined;
        if (active && service.getSnapshot().selectedId === reference) {
          setNotice((current) => ({ revision: current.revision + 1, count: batch }));
        }
      }, 120);
    });
    return () => { active = false; clearTimeout(timer); unsubscribe?.(); };
  }, [reference, service]);

  return <span className="visually-hidden" role="status" aria-label="当前会话新消息">
    <span key={notice.revision}>{notice.count > 0 ? `收到 ${notice.count} 条新消息。` : ''}</span>
  </span>;
}

/** Presents only controlled reasons for a terminal delivery rejection. */
function deliveryRejection(code: number): string {
  switch (code) {
    case 400: return '消息内容或参数无效';
    case 403: return '没有发送权限';
    case 404: return '会话或联系人不可用';
    case 413: return '消息过长';
    default: return '发送失败';
  }
}

/** Presents the original row's permission and availability errors beside the untouched message. */
function editRejection(code?: number): string {
  switch (code) {
    case 403: return '编辑未保存。没有编辑权限。';
    case 404: return '编辑未保存。原消息或会话不可用。';
    case 409: return '编辑未保存。提交与原操作冲突。';
    default: return code === undefined ? '编辑未保存。' : `编辑未保存。 ${deliveryRejection(code)}。`;
  }
}

/** Reports authoritative withdrawal failures with no change to the original message. */
function retractionRejection(code?: number): string {
  switch (code) {
    case 403: return '撤回失败。没有撤回权限。';
    case 404: return '撤回失败。原消息或会话不可用。';
    case 409: return '撤回请求与服务器状态冲突。';
    default: return code === undefined ? '撤回未提交。' : '撤回失败，请重试。';
  }
}

/** Identifies a message or reply target inside one authorized conversation without narrowing IDs. */
function messageKey(value: { authorId: string; randomId: string }): string {
  return `${value.authorId}:${value.randomId}`;
}

/** Formats a local calendar date for the history heading and its machine-readable time. */
function localHistoryDate(date: Date): string {
  const year = String(date.getFullYear()).padStart(4, '0');
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
}

/** Captures the first visible canonical message relative to the scroll viewport. */
function firstVisibleMessageAnchor(element: HTMLElement) {
  const top = element.getBoundingClientRect().top;
  const visible = Array.from(element.querySelectorAll<HTMLElement>('[data-message-sequence]'))
    .find((message) => message.getBoundingClientRect().bottom > top);
  const sequence = visible?.dataset.messageSequence;
  return visible && sequence ? { sequence, offset: visible.getBoundingClientRect().top - top, scrollTop: element.scrollTop } : null;
}

/** Resolves an open action only while the full committed key is present in this timeline. */
function timelineMessage(messages: ReadonlyMap<string, PrivateMessage>, target: MessageTarget): PrivateMessage | undefined {
  const current = messages.get(messageKey(target));
  return current?.sequence === target.sequence ? current : undefined;
}

/** Uses the canonical attachment name when a received message has no caption. */
function messagePreview(message: PrivateMessage): string {
  if (message.retracted) return '消息已撤回';
  return message.text || message.attachment?.fileName || '';
}

/** Tracks tweb's floating-sidebar boundary, including resizing an already open conversation. */
function useNarrowLayout(): boolean {
  const [narrow, setNarrow] = useState(() => globalThis.matchMedia?.('(max-width: 925px)').matches ?? false);
  useEffect(() => {
    const media = globalThis.matchMedia?.('(max-width: 925px)');
    if (!media) return;
    /** Updates layout without recreating the account service or discarding drafts. */
    const changed = () => setNarrow(media.matches);
    changed();
    media.addEventListener('change', changed);
    return () => media.removeEventListener('change', changed);
  }, []);
  return narrow;
}

/** Draws a local chat glyph without importing Telegram branding or a remote icon font. */
function ChatIcon() { return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 11.5a8 8 0 0 1-8 8H5l-3 2v-10a9 9 0 0 1 18 0Z" /><path d="M7 10h8M7 14h5" /></svg>; }
/** Draws the search affordance shared by the narrow and wide conversation list. */
function SearchIcon() { return <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="10.5" cy="10.5" r="6.5" /><path d="m16 16 5 5" /></svg>; }

/** Uses the workspace toolbar's standard stroke icon treatment. */
function PhoneIcon() { return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 3h4l2 5-3 2a12 12 0 0 0 6 6l2-3 5 2v4c0 1-1 2-2 2A17 17 0 0 1 3 5c0-1 1-2 2-2Z" /></svg>; }
/** Draws the mobile return affordance with an explicit accessible button label. */
function BackIcon() { return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m14 5-7 7 7 7M7 12h14" /></svg>; }

/** Draws a compact pushpin using the same stroke as the other chat controls. */
function PinIcon() { return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m17 3 4 4-4 2-3 5v3l-2 2-7-7 2-2h3l5-3zM8.5 15.5 3 21" /></svg>; }

/** Represents a persistent unread marker without implying new messages. */
function UnreadIcon() { return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M20 11v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h8M3 7l8.5 6 2.5-2" /><circle cx="19" cy="5" r="2.5" /></svg>; }
/** Draws a send arrow; delivery state remains supplied by SDK receipts. */
function SendIcon() { return <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12 14-8-5 17-3-7-6-2Z" /><path d="m11 14 8-10" /></svg>; }
