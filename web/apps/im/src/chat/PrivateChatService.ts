import type { ConfirmedImScope } from '../session/scope';
import type { ConversationDialog, ConversationSearchPage, ConversationSearchReveal, DeliveryState, ForwardOptions, GroupInfoField, GroupRoster, HistoryQuery, MessageReactionEmoji, MessageTarget, PrivateMessage, PrivateMessagingPort, PrivatePeer, PrivateReply, UploadedAttachment } from './contracts';
import { PrivatePeerUnavailableError } from './contracts';
import { groupConversationKey, isGroupUnavailable, privateConversationKey } from './privateConversation';
import { conversationLinkPath, conversationLinkToken, isConversationLinkToken } from './conversationLocation';

export interface PrivateConversationView {
  id: string;
  label: string;
  username?: string;
  unread: number;
  unreadMark?: boolean;
  kind?: 'group';
  pinRank?: number;
}

type OpenConversationOptions = { signal?: AbortSignal; around?: string };
type OpenedConversation = { id: string; sequence: string | null };
type ReplyHistoryResult = { state: 'opened'; sequence: string } | { state: 'unavailable' | 'stale' };

interface RefreshQueue {
  requested: boolean;
  pending: Promise<void> | null;
}

export interface PrivateChatSnapshot {
  conversations: PrivateConversationView[];
  selectedId: string | null;
  messages: PrivateMessage[];
}

/** A compose target belongs to one opaque conversation and one committed message. */
export interface PrivateReplyDraft {
  conversationId: string;
  targetSequence: string;
  preview: string;
}

/** Tracks a submission in its original conversation until an SDK receipt settles it. */
interface LocalSend {
  conversationId: string;
  text: string;
  reply?: PrivateReplyDraft;
  forwardFrom?: string;
  rejection?: number;
  submission?: 'uncertain' | 'retrying';
}

/** Recognizes SDK errors raised before the current intent can enter the durable outbox. */
function wasNotEnqueued(cause: unknown): boolean {
  if (!cause || typeof cause !== 'object' || !('kind' in cause)) return false;
  return cause.kind === 'InvalidInput' || cause.kind === 'NotReady' || cause.kind === 'Conflict';
}

/** Keeps revisions separate from normal sends until the authoritative row is available. */
interface RevisionProgress {
  id: string;
  conversationId: string;
  stage: 'submitting' | 'queued' | 'committed' | 'failed' | 'rejected';
  rejection?: number;
  operationSequence?: string;
}

type ReactionIntent = { kind: 'reaction'; emoji: MessageReactionEmoji; remove: boolean };
type RevisionIntent = { kind: 'edit'; text: string; revision: number } | { kind: 'retract' } | ReactionIntent;
type MessageRevision = RevisionProgress & RevisionIntent;

type AttachmentStage = 'selected' | 'uploading' | 'upload-failed' | 'submitting' | 'submit-failed' | 'submit-uncertain' | 'queued' | 'rejected';

/** A lost submission result may still leave a durable SDK message that can settle. */
function awaitsAttachmentReceipt(stage: AttachmentStage): boolean {
  return stage === 'queued' || stage === 'submit-uncertain';
}

/** One upload's file, original conversation and stable outbox identity. */
export interface AttachmentDraft {
  id: string;
  conversationId: string;
  name: string;
  size: number;
  uploadedBytes: number;
  stage: AttachmentStage;
  rejection?: number;
  /** Keeps the captured caption across each attempt of a replacement upload. */
  reupload?: boolean;
}

interface AttachmentJob extends AttachmentDraft {
  file?: File;
  object?: UploadedAttachment;
  caption?: string;
  request?: AbortController;
}

/** Owns private conversations for one confirmed account and exposes only opaque view references. */
export class PrivateChatService {
  private snapshot: PrivateChatSnapshot = { conversations: [], selectedId: null, messages: [] };
  private readonly referenceByPeer = new Map<string, string>();
  private readonly referenceByGroup = new Map<string, string>();
  private readonly keyByReference = new Map<string, string>();
  private readonly dialogByReference = new Map<string, ConversationDialog>();
  private listRead = Promise.resolve();
  private listMore: Promise<void> | null = null;
  private listNextOffset: number | null = null;
  private listPages = 1;
  private selectionVersion = 0;
  private readonly historyExhausted = new Set<string>();
  private readonly historyFloor = new Map<string, string>();
  private historyWindowVersion = 0;
  private historyCenter: string | null = null;
  private groupRevision = 0;
  private allGroupsInvalidatedAt = 0;
  private readonly groupInvalidatedAt = new Map<string, number>();
  private earlierLoad: { id: string; token: symbol; promise: Promise<void> } | null = null;
  private disposed = false;
  private readonly localSends = new Map<string, LocalSend>();
  private readonly revisions = new Map<string, MessageRevision>();
  private readonly attachmentJobs = new Map<string, AttachmentJob>();
  private readonly pollingReceipts = new Set<string>();
  private readonly readPositions = new Map<string, string>();
  private readonly pendingReadPositions = new Map<string, string>();
  private readonly dialogRefresh: RefreshQueue = { requested: false, pending: null };
  private readonly historyRefresh: RefreshQueue = { requested: false, pending: null };
  private readonly listeners = new Set<() => void>();
  /** Injects the SDK boundary and conversation references for isolated account tests. */
  constructor(private readonly scope: ConfirmedImScope, private readonly port: PrivateMessagingPort, private readonly makeReference: () => string) {}

  /** Reads a complete immutable view snapshot. */
  getSnapshot = (): PrivateChatSnapshot => this.snapshot;

  /** Resolves a durable conversation already available to the authenticated account. */
  async openConversationLink(token: string, signal: AbortSignal): Promise<boolean> {
    return !!await this.openConversationLinkTarget(token, signal);
  }

  /** Resolves an opaque address and optionally focuses an authorized message in the conversation. */
  async openConversationLinkTarget(token: string, signal: AbortSignal, around?: string): Promise<OpenedConversation | null> {
    if (!isConversationLinkToken(token)) return null;
    const version = this.selectionVersion;
    const isCurrent = () => !signal.aborted && !this.disposed && this.selectionVersion === version;
    const seenOffsets = new Set<number>();
    let offset: number | null = 0;
    while (offset !== null && !seenOffsets.has(offset) && isCurrent()) {
      seenOffsets.add(offset);
      const { dialogs, nextOffset } = await this.port.getDialogs(offset, 50);
      if (!isCurrent()) return null;
      const matches = await Promise.all(dialogs.map(async (dialog) => {
        const key = this.keyForDialog(dialog);
        return await conversationLinkToken(this.scope.appId, key) === token ? { dialog, key } : null;
      }));
      if (!isCurrent()) return null;
      const match = matches.find((entry) => entry !== null);
      if (match) {
        const options = { signal, around };
        const opened = await ('groupId' in match.dialog
          ? this.openCreatedGroup(match.dialog.groupId, options) : this.openUser(match.dialog.peerId, options));
        const id = this.snapshot.selectedId;
        if (!opened || signal.aborted || !id || this.selectionVersion !== version + 1 || this.keyByReference.get(id) !== match.key) return null;
        this.dialogByReference.set(id, match.dialog);
        return opened;
      }
      offset = nextOffset;
    }
    return null;
  }

  /** Formats the address of a loaded persisted conversation. */
  async getConversationLink(id: string): Promise<string | null> {
    const key = this.keyByReference.get(id);
    return !this.disposed && key && this.dialogByReference.has(id)
      ? conversationLinkPath(await conversationLinkToken(this.scope.appId, key)) : null;
  }

  /** Drops the visible history when browser navigation returns to the desktop list. */
  clearSelection(): void {
    if (!this.snapshot.selectedId) return;
    ++this.selectionVersion;
    this.resetHistoryWindow(this.snapshot.selectedId);
    this.publish({ ...this.snapshot, selectedId: null, messages: [] });
  }

  /** Derives the SDK key only from an authoritative row in the current account. */
  private keyForDialog(dialog: ConversationDialog): string {
    return 'groupId' in dialog ? groupConversationKey(dialog.groupId) : privateConversationKey(this.scope.userId, dialog.peerId);
  }

  /** Observes account-local view changes and returns an unsubscribe callback. */
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Publishes one complete account-local view update. */
  private publish(snapshot: PrivateChatSnapshot): void {
    if (snapshot.selectedId && this.revisions.size) {
      for (const message of snapshot.messages) {
        const key = this.revisionKey(snapshot.selectedId, message);
        const job = this.revisions.get(key);
        if (job && (message.retracted || hasConfirmedRevision(message, job))) {
          this.revisions.delete(key);
        }
      }
    }
    this.snapshot = snapshot;
    for (const listener of this.listeners) listener();
  }

  /** Opens a discovered user only after the authenticated profile confirms its exact identity. */
  async openUser(userId: string, { signal, around }: OpenConversationOptions = {}): Promise<OpenedConversation | null> {
    if (this.disposed || signal?.aborted) return null;
    const key = privateConversationKey(this.scope.userId, userId);
    const version = ++this.selectionVersion;
    const isCurrent = () => !this.disposed && !signal?.aborted && version === this.selectionVersion;
    const peer = await this.port.verifyPeer(userId);
    if (!isCurrent()) return null;
    if (peer.userId !== userId) throw new Error('联系人身份不匹配。');
    const opening = await this.readOpeningHistory(key, isCurrent, around);
    if (!opening || !isCurrent()) return null;
    const { history, sequence } = opening;
    const id = this.referenceByPeer.get(peer.userId) ?? this.makeReference();
    this.referenceByPeer.set(peer.userId, id);
    this.keyByReference.set(id, key);
    const existing = this.snapshot.conversations.find((item) => item.id === id);
    const identity = { label: peer.displayName, ...(peer.username && { username: peer.username }) };
    const conversation = existing ? { ...existing, ...identity } : { id, ...identity, unread: 0 };
    const conversations = existing ? this.snapshot.conversations.map((item) => item.id === id ? conversation : item)
      : [...this.snapshot.conversations, conversation];
    this.resetHistoryWindow(id, sequence === history.topSequence ? null : sequence);
    this.publish({ conversations, selectedId: id, messages: ordered(history.messages) });
    return { id, sequence };
  }

  /** Resolves the other participant in the currently selected private conversation. */
  selectedPrivatePeerId(conversationId: string): string | undefined {
    const key = this.keyByReference.get(conversationId);
    if (this.disposed || this.snapshot.selectedId !== conversationId || !key?.startsWith('dm:')) return;
    const [, left, right] = key.split(':');
    return left === this.scope.userId ? right : right === this.scope.userId ? left : undefined;
  }

  /** Refreshes the selected private peer's public profile through the authenticated SDK. */
  async readSelectedPeerProfile(conversationId: string, signal?: AbortSignal): Promise<Pick<PrivatePeer, 'displayName' | 'username' | 'presence'> | null> {
    const peerId = this.selectedPrivatePeerId(conversationId);
    if (!peerId || signal?.aborted) return null;
    const version = this.selectionVersion;
    const isCurrent = () => !signal?.aborted && !this.disposed && this.selectionVersion === version
      && this.snapshot.selectedId === conversationId;
    try {
      const peer = await this.port.verifyPeer(peerId);
      if (!isCurrent()) return null;
      if (peer.userId !== peerId) throw new Error('联系人身份不匹配。');
      const { displayName, username, presence } = peer;
      const current = this.snapshot.conversations.find((item) => item.id === conversationId);
      const publicName = username ?? current?.username;
      if (current && (current.label !== displayName || current.username !== publicName)) {
        this.publish({ ...this.snapshot, conversations: this.snapshot.conversations.map((item) =>
          item.id === conversationId ? { ...item, label: displayName, ...(publicName && { username: publicName }) } : item) });
      }
      return { displayName, username, ...(presence && { presence }) };
    } catch (cause) {
      if (!isCurrent() || cause instanceof PrivatePeerUnavailableError) return null;
      throw cause;
    }
  }

  /** Opens a group after verifying current membership and reading its authorized history. */
  async openCreatedGroup(groupId: string, { signal, around }: OpenConversationOptions = {}): Promise<OpenedConversation | null> {
    const verifyGroup = this.port.verifyGroup;
    if (this.disposed || !verifyGroup || signal?.aborted) return null;
    const key = groupConversationKey(groupId);
    const version = ++this.selectionVersion;
    const groupRevision = this.groupRevision;
    const isCurrent = () => !this.disposed && !signal?.aborted && version === this.selectionVersion
      && !this.groupChangedSince(groupId, groupRevision);
    const group = await verifyGroup.call(this.port, groupId);
    if (!isCurrent()) return null;
    if (group.groupId !== groupId) throw new Error('群组身份不匹配。');
    const opening = await this.readOpeningHistory(key, isCurrent, around);
    if (!opening || !isCurrent()) return null;
    const { history, sequence } = opening;
    const id = this.referenceByGroup.get(groupId) ?? this.makeReference();
    const existing = this.snapshot.conversations.find((item) => item.id === id);
    const conversation = { id, unread: existing?.unread ?? 0, ...existing, kind: 'group' as const, label: group.title };
    this.referenceByGroup.set(groupId, id);
    this.keyByReference.set(id, key);
    this.resetHistoryWindow(id, sequence === history.topSequence ? null : sequence);
    this.publish({ conversations: [conversation, ...this.snapshot.conversations.filter((item) => item.id !== id)],
      selectedId: id, messages: ordered(history.messages) });
    return { id, sequence };
  }

  /** Reads the requested message window, falling back to latest if the message is no longer visible. */
  private async readOpeningHistory(key: string, isCurrent: () => boolean, around?: string) {
    if (around) {
      const history = await this.readHistory(key, { around, limit: 50 });
      if (!isCurrent()) return null;
      if (history.messages.some((message) => message.sequence === around && !message.retracted)) return { history, sequence: around };
    }
    const history = await this.readHistory(key, { limit: 50 });
    return { history, sequence: null };
  }

  /** Reads the selected group's current roster and fences a later switch or membership loss. */
  async readGroupRoster(conversationId: string): Promise<GroupRoster | null> {
    const groupId = this.selectedGroupId(conversationId);
    const read = this.port.getGroupRoster;
    if (!groupId || !read) return null;
    const version = this.selectionVersion;
    const roster = await this.readWithGroupEntitlement(groupConversationKey(groupId), () => read.call(this.port, groupId));
    if (roster.groupId !== groupId) throw new Error('群组身份不匹配。');
    return version === this.selectionVersion && this.selectedGroupId(conversationId) === groupId ? roster : null;
  }

  /** Subscribes using the selected conversation identity before any roster response arrives. */
  subscribeGroupRoster(conversationId: string, onChange: () => void): (() => void) | undefined {
    const groupId = this.selectedGroupId(conversationId);
    if (!groupId) return undefined;
    return this.port.subscribeGroupRoster?.((changed) => {
      if (changed === groupId && this.selectedGroupId(conversationId) === groupId) onChange();
    });
  }

  /** Resolves a group through the current account's selected conversation reference. */
  private selectedGroupId(conversationId: string): string | undefined {
    const key = this.keyByReference.get(conversationId);
    if (this.disposed || this.snapshot.selectedId !== conversationId || !key?.startsWith('chat:')) return undefined;
    return key.slice(5);
  }

  /** Changes a single group field and refreshes the server-confirmed conversation title. */
  async editGroupInfo(reference: string, field: GroupInfoField, value: string): Promise<void> {
    const key = this.keyByReference.get(reference);
    const edit = this.port.editGroupInfo;
    if (this.disposed || this.snapshot.selectedId !== reference || !key?.startsWith('chat:') || !edit) {
      throw new Error('当前群资料无法编辑。');
    }
    await this.readWithGroupEntitlement(key, () => edit.call(this.port, key.slice(5), field, value));
    await this.loadConversations();
  }

  /** Opens a conversation using its opaque application reference. */
  async selectConversation(id: string): Promise<void> {
    if (this.disposed) return;
    const key = this.keyByReference.get(id);
    if (!key) throw new Error('会话不存在。');
    const version = ++this.selectionVersion;
    this.resetHistoryWindow(id);
    this.publish({ ...this.snapshot, selectedId: id, messages: [] });
    const history = await this.readHistory(key, { limit: 50 });
    if (this.disposed || version !== this.selectionVersion || this.snapshot.selectedId !== id) return;
    this.publish({ ...this.snapshot, selectedId: id, messages: ordered(history.messages) });
  }

  /** Drops pagination from the previous history range before displaying a new range. */
  private resetHistoryWindow(id: string, center: string | null = null): void {
    this.historyFloor.delete(id);
    this.historyExhausted.delete(id);
    this.earlierLoad = null;
    this.historyCenter = center;
    ++this.historyWindowVersion;
  }

  /** Indicates that the timeline is showing context around a result. */
  isShowingSearchContext(): boolean { return this.historyCenter !== null; }

  /** Searches only the active conversation and discards results from a previous selection. */
  async searchConversation(id: string, query: string, before?: string): Promise<ConversationSearchPage | null> {
    const key = this.keyByReference.get(id);
    const search = this.port.searchMessages;
    if (this.disposed || this.snapshot.selectedId !== id || !key || !search) return null;
    const version = this.selectionVersion;
    const page = await this.readWithGroupEntitlement(key, () => search.call(this.port, key, query, before));
    return !this.disposed && version === this.selectionVersion ? page : null;
  }

  /** Opens canonical history only when the exact search hit is still available. */
  async revealSearchResult(id: string, sequence: string): Promise<ConversationSearchReveal> {
    const key = this.keyByReference.get(id);
    if (this.disposed || this.snapshot.selectedId !== id || !key) return 'stale';
    const version = this.selectionVersion;
    const history = await this.readHistory(key, { around: sequence, limit: 50 });
    if (this.disposed || version !== this.selectionVersion || this.snapshot.selectedId !== id) return 'stale';
    const hit = history.messages.find((message) => message.sequence === sequence);
    if (!hit || hit.retracted) return 'unavailable';
    ++this.selectionVersion;
    this.resetHistoryWindow(id, sequence);
    this.publish({ ...this.snapshot, messages: ordered(history.messages) });
    return 'opened';
  }

  /** Looks up a quoted key using only authorized earlier pages, without appending intermediate results. */
  async revealEarlierReply(id: string, reply: PrivateReply, signal: AbortSignal): Promise<ReplyHistoryResult> {
    const key = this.keyByReference.get(id);
    const version = this.selectionVersion;
    const current = () => !this.disposed && !signal.aborted
      && this.snapshot.selectedId === id && this.selectionVersion === version;
    if (!key || !current()) return { state: 'stale' };

    let before = this.snapshot.messages[0]?.sequence;
    while (before && BigInt(before) > 1n && current()) {
      const cursor = before;
      const page = await this.readHistory(key, { before: cursor, limit: 50 });
      if (!current()) return { state: 'stale' };
      const messages = ordered(page.messages.filter((message) => BigInt(message.sequence) < BigInt(cursor)));
      const original = messages.find((message) => message.authorId === reply.authorId && message.randomId === reply.randomId);
      if (original) {
        ++this.selectionVersion;
        this.resetHistoryWindow(id, original.sequence);
        this.publish({ ...this.snapshot, messages });
        return { state: 'opened', sequence: original.sequence };
      }
      before = messages[0]?.sequence;
    }
    return { state: current() ? 'unavailable' : 'stale' };
  }

  /** Publishes transient input state for the current verified conversation. */
  async setTyping(reference: string, active: boolean): Promise<void> {
    const conversation = this.keyByReference.get(reference);
    const send = this.port.setTyping;
    if (!this.disposed && conversation && send) {
      await this.readWithGroupEntitlement(conversation, () => send.call(this.port, conversation, active));
    }
  }

  /** Allows a pin only when the SDK has returned a persisted dialog. */
  canPinDialog(reference: string): boolean {
    return !!this.port.setDialogPinned && this.hasPersistedDialog(reference);
  }

  /** Submits the scoped pin and refreshes the confirmed order without relocating the active chat. */
  async setDialogPinned(reference: string, pinned: boolean): Promise<void> {
    const conversation = this.keyByReference.get(reference);
    const setPinned = this.port.setDialogPinned;
    if (!conversation || !setPinned || !this.hasPersistedDialog(reference)) throw new Error('当前会话无法置顶。');
    await this.readWithGroupEntitlement(conversation, () => setPinned.call(this.port, conversation, pinned));
    await this.loadConversations();
  }

  /** Restricts manual unread to a canonical dialog already returned by the current account. */
  hasPersistedDialog(reference: string): boolean {
    return !this.disposed && this.dialogByReference.has(reference);
  }

  /** Applies the confirmed manual mark independently of the numbered unread count. */
  async setDialogUnread(reference: string, unread: boolean): Promise<void> {
    const conversation = this.keyByReference.get(reference);
    const setUnread = this.port.setDialogUnread;
    if (!conversation || !setUnread || !this.hasPersistedDialog(reference)) throw new Error('当前会话无法标记未读。');
    await this.readWithGroupEntitlement(conversation, () => setUnread.call(this.port, conversation, unread));
    await this.loadConversations();
  }

  /** Delivers input state only from the peer or group associated with the workspace reference. */
  subscribeTyping(reference: string, listener: (userId: string, active: boolean) => void): (() => void) | undefined {
    return this.port.subscribeTyping?.(({ userId, groupId, active }) => {
      if (this.disposed || userId === this.scope.userId) return;
      const target = groupId ? this.referenceByGroup.get(groupId) : this.referenceByPeer.get(userId);
      if (target === reference) listener(userId, active);
    });
  }

  /** Emits distinct committed arrivals for the current conversation, excluding its initial history. */
  subscribeCurrentIncoming(reference: string, listener: () => void): (() => void) | undefined {
    if (this.disposed || this.snapshot.selectedId !== reference) return;
    const historyTop = BigInt(this.snapshot.messages.at(-1)?.sequence ?? '0');
    const dialogTop = BigInt(this.dialogByReference.get(reference)?.topSequence ?? '0');
    let floor = historyTop > dialogTop ? historyTop : dialogTop;
    const recent = new Set<bigint>();
    return this.port.subscribeIncoming?.((notice) => {
      if (this.disposed || this.snapshot.selectedId !== reference || notice.appId !== this.scope.appId
          || notice.authorId === this.scope.userId) return;
      const references = notice.kind === 'group' ? this.referenceByGroup : this.referenceByPeer;
      if (references.get(notice.id) !== reference) return;
      const loadedTop = BigInt(this.snapshot.messages.at(-1)?.sequence ?? '0');
      if (loadedTop > floor) floor = loadedTop;
      const position = BigInt(notice.sequence);
      if (position <= floor || recent.has(position)) return;
      recent.add(position);
      if (recent.size > 128) {
        const oldest = recent.values().next().value!;
        recent.delete(oldest);
        if (oldest > floor) floor = oldest;
      }
      listener();
    });
  }

  /** Invalidates the affected group references and clears any displayed history before refreshing. */
  invalidateGroup(groupId: string | null): void {
    if (this.disposed) return;
    ++this.groupRevision;
    if (groupId === null) {
      this.allGroupsInvalidatedAt = this.groupRevision;
      this.groupInvalidatedAt.clear();
    } else {
      this.groupInvalidatedAt.set(groupId, this.groupRevision);
    }
    const targets = groupId === null ? [...this.referenceByGroup.keys()] : [groupId];
    const removed = new Set<string>();
    for (const target of targets) {
      const reference = this.referenceByGroup.get(target);
      if (!reference) continue;
      removed.add(reference);
      this.referenceByGroup.delete(target);
      this.keyByReference.delete(reference);
      this.dialogByReference.delete(reference);
      this.historyFloor.delete(reference);
      this.historyExhausted.delete(reference);
    }
    for (const [id, send] of this.localSends) {
      if (removed.has(send.conversationId)) this.localSends.delete(id);
    }
    for (const [key, revision] of this.revisions) {
      if (removed.has(revision.conversationId)) this.revisions.delete(key);
    }
    for (const [id, attachment] of this.attachmentJobs) {
      if (removed.has(attachment.conversationId)) {
        attachment.request?.abort();
        this.attachmentJobs.delete(id);
      }
    }
    if (!removed.size) return;
    const selected = this.snapshot.selectedId !== null && removed.has(this.snapshot.selectedId);
    if (selected) {
      // The active group window is stale. A different conversation can still be opening.
      ++this.historyWindowVersion;
      this.historyCenter = null;
      this.earlierLoad = null;
    }
    this.publish({
      conversations: this.snapshot.conversations.filter(({ id }) => !removed.has(id)),
      selectedId: selected ? null : this.snapshot.selectedId,
      messages: selected ? [] : this.snapshot.messages,
    });
  }

  /** Covers both exact revocations and session-wide invalidation of group views. */
  private groupChangedSince(groupId: string, revision: number): boolean {
    return this.allGroupsInvalidatedAt > revision || (this.groupInvalidatedAt.get(groupId) ?? 0) > revision;
  }

  /** Treats a current group denial as a local revocation, including when a push was missed. */
  private async readWithGroupEntitlement<T>(key: string, read: () => Promise<T>): Promise<T> {
    if (!key.startsWith('chat:')) return read();
    const groupId = key.slice(5);
    const reference = this.referenceByGroup.get(groupId);
    const groupRevision = this.groupRevision;
    try {
      return await read();
    } catch (error) {
      const current = this.referenceByGroup.get(groupId) === reference && !this.groupChangedSince(groupId, groupRevision);
      if (current && isGroupUnavailable(error)) this.invalidateGroup(groupId);
      throw error;
    }
  }

  /** Reads the selected history via the same revocation path as conversation search. */
  private readHistory(key: string, query: HistoryQuery) {
    return this.readWithGroupEntitlement(key, () => this.port.getHistory(key, query));
  }

  /** Reports whether the active page can request an earlier authoritative history range. */
  canLoadOlder(): boolean {
    const id = this.snapshot.selectedId;
    const first = this.snapshot.messages[0]?.sequence;
    return !!id && !!first && BigInt(first) > 1n && !this.historyExhausted.has(id);
  }

  /** Exposes request state only for the selected opaque conversation. */
  isLoadingOlder(): boolean { return !!this.earlierLoad && this.earlierLoad.id === this.snapshot.selectedId; }

  /** Coalesces an earlier-history fetch and preserves exact canonical cursors across overlapping updates. */
  loadOlder(): Promise<void> {
    if (this.disposed || !this.canLoadOlder()) return Promise.resolve();
    const id = this.snapshot.selectedId!;
    if (this.earlierLoad?.id === id) return this.earlierLoad.promise;
    const key = this.keyByReference.get(id)!;
    const before = this.snapshot.messages[0].sequence;
    const version = this.selectionVersion;
    const isCurrent = () => !this.disposed && version === this.selectionVersion && this.snapshot.selectedId === id;
    const base = this.snapshot.messages;
    const token = Symbol();
    const promise = Promise.resolve().then(async () => {
      if (!isCurrent()) return;
      const page = await this.readHistory(key, { before, limit: 50 });
      if (!isCurrent()) return;
      const earlier = page.messages.filter((message) => BigInt(message.sequence) < BigInt(before));
      if (!earlier.length) this.historyExhausted.add(id);
      const messages = mergeHistory(base, this.snapshot.messages, earlier);
      if (messages[0]) this.historyFloor.set(id, messages[0].sequence);
      ++this.historyWindowVersion;
      this.publish({ ...this.snapshot, messages });
    }).finally(() => {
      if (this.earlierLoad?.token === token) {
        this.earlierLoad = null;
        if (!this.disposed) this.publish({ ...this.snapshot });
      }
    });
    this.earlierLoad = { id, token, promise };
    this.publish({ ...this.snapshot });
    return promise;
  }

  /** Invalidates pending reads and clears this account's visible data on unmount or logout. */
  dispose(): void {
    this.disposed = true;
    ++this.selectionVersion;
    this.referenceByPeer.clear();
    this.referenceByGroup.clear();
    this.groupInvalidatedAt.clear();
    this.keyByReference.clear();
    this.dialogByReference.clear();
    this.listNextOffset = null;
    this.localSends.clear();
    this.revisions.clear();
    for (const job of this.attachmentJobs.values()) job.request?.abort();
    this.attachmentJobs.clear();
    this.pollingReceipts.clear();
    this.historyExhausted.clear();
    this.historyFloor.clear();
    this.earlierLoad = null;
    this.readPositions.clear();
    this.pendingReadPositions.clear();
    this.publish({ conversations: [], selectedId: null, messages: [] });
    this.listeners.clear();
  }

  /** Loads the current window of SDK dialog pages without discarding local contact entries. */
  loadConversations(): Promise<void> {
    return this.enqueueListRead(() => this.readConversationPages(0, this.listPages));
  }

  /** Reports whether the raw SDK list contains another page, even after private filtering. */
  hasMoreConversations(): boolean { return this.listNextOffset !== null; }

  /** Reports progress only for user-requested continuation of the list. */
  isLoadingMoreConversations(): boolean { return this.listMore !== null; }

  /** Loads the next page with the exact SDK offset and coalesces repeated list actions. */
  loadMoreConversations(): Promise<void> {
    if (this.listMore) return this.listMore;
    if (this.disposed || !this.hasMoreConversations()) return Promise.resolve();
    this.listMore = this.enqueueListRead(async () => {
      if (this.listNextOffset !== null) await this.readConversationPages(this.listNextOffset, 1);
    }).finally(() => {
      this.listMore = null;
      if (!this.disposed) this.publish({ ...this.snapshot });
    });
    this.publish({ ...this.snapshot });
    return this.listMore;
  }

  /** Serializes refreshes and continuation so a late first page cannot overwrite the list cursor. */
  private enqueueListRead(read: () => Promise<void>): Promise<void> {
    const pending = this.listRead.then(async () => { if (!this.disposed) await read(); });
    this.listRead = pending.catch(() => {});
    return pending;
  }

  /** Reads raw pages and publishes only dialogs whose identities are verified. */
  private async readConversationPages(start: number, requestedPages: number): Promise<void> {
    const dialogs = new Map<string, ConversationDialog>();
    const groupRevision = this.groupRevision;
    let offset: number | null = start;
    let pages = 0;
    while (offset !== null && pages < requestedPages) {
      const page = await this.port.getDialogs(offset, 50);
      if (this.disposed) return;
      for (const dialog of page.dialogs) {
        const key = this.keyForDialog(dialog);
        dialogs.set(key, dialog);
      }
      offset = page.nextOffset;
      pages++;
    }
    const denied = new Map<string, string | undefined>();
    const entries = await Promise.all([...dialogs].map(async ([key, dialog]) => {
      if ('groupId' in dialog) {
        if (!this.port.verifyGroup) return null;
        const reference = this.referenceByGroup.get(dialog.groupId);
        try {
          const group = await this.port.verifyGroup(dialog.groupId);
          if (group.groupId !== dialog.groupId) throw new Error('群组身份不匹配。');
          return { dialog, key, label: group.title };
        } catch (error) {
          if (!isGroupUnavailable(error)) throw error;
          denied.set(dialog.groupId, reference);
          return null;
        }
      }
      const reference = this.referenceByPeer.get(dialog.peerId);
      const cached = this.snapshot.conversations.find((item) => item.id === reference);
      const peer = cached ? { userId: dialog.peerId, displayName: cached.label, username: cached.username }
        : await this.port.verifyPeer(dialog.peerId).catch((cause: unknown) => {
          if (cause instanceof PrivatePeerUnavailableError) return null;
          throw cause;
        });
      if (!peer) return null;
      if (peer.userId !== dialog.peerId) throw new Error('联系人身份不匹配。');
      return { dialog, key, label: peer.displayName, username: peer.username };
    }));
    if (this.disposed) return;
    this.listNextOffset = offset;
    const append = start !== 0;
    this.listPages = append ? this.listPages + pages : pages;
    for (const [groupId, reference] of denied) {
      const current = this.referenceByGroup.get(groupId) === reference && !this.groupChangedSince(groupId, groupRevision);
      if (current) this.invalidateGroup(groupId);
    }
    const previous = new Map(this.snapshot.conversations.map((item) => [item.id, item]));
    const views = entries.flatMap<PrivateConversationView>((entry) => {
      if (!entry) return [];
      const { dialog, key, label, username } = entry;
      if ('groupId' in dialog && this.groupChangedSince(dialog.groupId, groupRevision)) return [];
      const [references, identity] = 'groupId' in dialog
        ? [this.referenceByGroup, dialog.groupId] : [this.referenceByPeer, dialog.peerId];
      const id = references.get(identity) ?? this.makeReference();
      references.set(identity, id);
      this.keyByReference.set(id, key);
      this.dialogByReference.set(id, dialog);
      // Directory refresh may still be waiting on another user when a more recent profile arrives.
      const current = 'peerId' in dialog ? previous.get(id) : undefined;
      const display = current ? { label: current.label, username: current.username } : { label, username };
      // A delayed list row can predate this browser's confirmed read receipt.
      const readPosition = this.readPositions.get(id);
      const allRead = readPosition !== undefined && BigInt(readPosition) >= BigInt(dialog.topSequence);
      return [{ id, label: display.label, ...(display.username && { username: display.username }), unread: allRead ? 0 : dialog.unread,
        ...(dialog.unreadMark && { unreadMark: true }), ...(dialog.pinRank && { pinRank: dialog.pinRank }),
        ...('groupId' in dialog && { kind: 'group' as const }) }];
    });
    const updated = new Map(views.map((item) => [item.id, item]));
    const conversations = append
      ? [...this.snapshot.conversations.map((item) => updated.get(item.id) ?? item), ...views.filter((item) => !previous.has(item.id))]
      : [...views, ...this.snapshot.conversations.filter((item) => !updated.has(item.id))];
    conversations.sort((first, second) => (second.pinRank ?? 0) - (first.pinRank ?? 0));
    this.publish({ ...this.snapshot, conversations });
  }

  /** Schedules the dialog list and the active history independently for each SDK invalidation. */
  refresh(): Promise<void> {
    if (this.disposed) return Promise.resolve();
    return Promise.all([
      this.requestRefresh(this.dialogRefresh, () => this.loadConversations()),
      this.requestRefresh(this.historyRefresh, () => this.refreshSelectedHistory()),
    ]).then(() => {});
  }

  /** Shares an in-flight refresh and runs a newer request after the current read settles. */
  private requestRefresh(queue: RefreshQueue, read: () => Promise<void>): Promise<void> {
    queue.requested = true;
    queue.pending ??= Promise.resolve().then(async () => {
      try {
        while (queue.requested && !this.disposed) {
          queue.requested = false;
          try { await read(); }
          catch (cause) {
            if (!queue.requested || this.disposed) throw cause;
          }
        }
      } finally { queue.pending = null; }
    });
    return queue.pending;
  }

  /** Reloads only the selected, authorized history and retains its loaded reading window. */
  private async refreshSelectedHistory(): Promise<void> {
    const id = this.snapshot.selectedId;
    const key = id ? this.keyByReference.get(id) : undefined;
    if (!id || !key || this.disposed) return;
    const version = this.selectionVersion;
    const current = () => !this.disposed && version === this.selectionVersion && this.snapshot.selectedId === id;
    const windowVersion = this.historyWindowVersion;
    const floor = this.historyFloor.get(id);
    const history = await this.readHistory(key, this.historyCenter ? { around: this.historyCenter, limit: 50 } : { limit: 50 });
    let messages = ordered(history.messages);
    let before = messages[0]?.sequence;
    while (floor && before && BigInt(before) > BigInt(floor) && current()) {
      const cursor = before;
      const page = await this.readHistory(key, { before: cursor, limit: 50 });
      const earlier = page.messages.filter((message) => BigInt(message.sequence) < BigInt(cursor));
      if (!earlier.length) break;
      messages = mergeHistory(messages, earlier);
      before = messages[0]?.sequence;
    }
    if (!current()) return;
    if (windowVersion === this.historyWindowVersion) this.publish({ ...this.snapshot, messages });
    else this.historyRefresh.requested = true;
  }

  /** Stages locally selected files and returns the names rejected by the size limit. */
  selectAttachments(files: File[]): string[] {
    const conversationId = this.snapshot.selectedId;
    if (this.disposed || !conversationId || !this.port.attachmentUploads) return [];
    const rejected: string[] = [];
    for (const file of files) {
      if (file.size === 0 || file.size > 32 * 1024 * 1024) {
        rejected.push(file.name);
        continue;
      }
      const id = this.port.createClientMessageId();
      this.attachmentJobs.set(id, { id, conversationId, file, name: file.name, size: file.size,
        uploadedBytes: 0, stage: 'selected' });
    }
    if (rejected.length < files.length) this.publish({ ...this.snapshot });
    return rejected;
  }

  /** Displays only the active conversation's file jobs. */
  getAttachments(): AttachmentDraft[] {
    return [...this.attachmentJobs.values()].filter((job) => job.conversationId === this.snapshot.selectedId);
  }

  /** Removes an unsent file and interrupts a running upload before it can submit a message. */
  removeAttachment(id: string): void {
    const job = this.attachmentJobs.get(id);
    if (!job || job.conversationId !== this.snapshot.selectedId || job.stage === 'submitting' || awaitsAttachmentReceipt(job.stage)) return;
    this.attachmentJobs.delete(id);
    if (job.request) job.request.abort();
    else if (job.stage === 'upload-failed') {
      const conversation = this.keyByReference.get(job.conversationId);
      if (conversation) void this.port.attachmentUploads?.cancel?.(conversation, id)
        .catch(() => console.debug('im_attachment_cancel_failed'));
    }
    this.publish({ ...this.snapshot });
  }

  /** Preserves uncertain submissions and starts a new request only after a confirmed unavailable file. */
  async sendAttachment(id: string, caption: string): Promise<{ caption: string } | undefined> {
    const previous = this.attachmentJobs.get(id);
    const uploads = this.port.attachmentUploads;
    if (this.disposed || !previous || !uploads || previous.conversationId !== this.snapshot.selectedId) return;
    const retryRejected = previous.stage === 'rejected' && previous.rejection === 404 && !!previous.file;
    const priorUncertain = previous.stage === 'submit-uncertain';
    if (!retryRejected && !priorUncertain && previous.stage !== 'selected'
      && previous.stage !== 'upload-failed' && previous.stage !== 'submit-failed') return;
    const conversation = this.keyByReference.get(previous.conversationId);
    if (!conversation) return;

    const job: AttachmentJob = retryRejected ? {
      ...previous, id: this.port.createClientMessageId(), object: undefined,
      stage: 'selected', uploadedBytes: 0, rejection: undefined, reupload: true,
    } : previous;
    if (retryRejected) {
      this.attachmentJobs.delete(id);
      this.attachmentJobs.set(job.id, job);
    }
    const current = () => !this.disposed && this.attachmentJobs.get(job.id) === job && this.keyByReference.has(job.conversationId);
    try {
      if (!job.object && job.file) {
        const request = new AbortController();
        job.request = request;
        job.uploadedBytes = 0;
        job.stage = 'uploading';
        this.publish({ ...this.snapshot });
        const object = await uploads.upload(conversation, job.id, job.file, request.signal, (uploadedBytes) => {
          if (!current() || job.request !== request || !Number.isSafeInteger(uploadedBytes)
            || uploadedBytes < job.uploadedBytes || uploadedBytes > job.size) return;
          job.uploadedBytes = uploadedBytes;
          this.publish({ ...this.snapshot });
        });
        if (!current()) return;
        job.object = object;
        job.request = undefined;
      }
      if (!job.object) return;
      job.caption ??= caption;
      job.stage = 'submitting';
      this.publish({ ...this.snapshot });
      await uploads.queue(conversation, job.id, job.object, job.caption);
      if (!current()) return;
      job.stage = 'queued';
      this.publish({ ...this.snapshot });
      return { caption: job.caption };
    } catch (cause) {
      if (current()) {
        if (!job.object) job.stage = 'upload-failed';
        else if (!priorUncertain && wasNotEnqueued(cause)) job.stage = 'submit-failed';
        else job.stage = 'submit-uncertain';
        job.request = undefined;
        this.publish({ ...this.snapshot });
      }
    }
  }

  /** Queues one stable application message ID before clearing the composer's draft. */
  async sendText(text: string, reply?: PrivateReplyDraft): Promise<void> {
    if (this.disposed) return;
    const id = this.snapshot.selectedId;
    const key = id ? this.keyByReference.get(id) : undefined;
    if (!id || !key) throw new Error('请先选择会话。');
    if (!text.trim()) throw new Error('消息不能为空。');
    if (reply && (reply.conversationId !== id || !this.port.queueTextReply)) {
      throw new Error('当前会话无法发送回复。');
    }
    const clientMessageId = this.port.createClientMessageId();
    const message: LocalSend = { conversationId: id, text, reply };
    try { await this.queueLocalText(key, clientMessageId, message); }
    catch (cause) {
      if (wasNotEnqueued(cause)) throw cause;
      message.submission = 'uncertain';
    }
    if (this.disposed || !this.keyByReference.has(id)) return;
    this.localSends.set(clientMessageId, message);
    this.publish({ ...this.snapshot });
  }

  /** Queues the original text and reply target through their corresponding durable SDK method. */
  private async queueLocalText(conversation: string, id: string, message: LocalSend): Promise<void> {
    if (message.reply) {
      if (!this.port.queueTextReply) throw new Error('当前会话无法发送回复。');
      await this.port.queueTextReply(conversation, id, message.reply.targetSequence, message.text);
    } else await this.port.queueText(conversation, id, message.text);
  }

  /** Displays only the currently selected conversation's submissions that need reconciliation. */
  getUncertainTextSubmissions(): { id: string; text: string; reply?: PrivateReplyDraft; retrying: boolean }[] {
    return [...this.localSends].flatMap(([id, message]) =>
      message.conversationId === this.snapshot.selectedId && message.submission
        ? [{ id, text: message.text, reply: message.reply, retrying: message.submission === 'retrying' }] : []);
  }

  /** Retries the exact stored intent, yielding to a more recent durable receipt when one arrives. */
  async retryTextSubmission(id: string): Promise<void> {
    const message = this.localSends.get(id);
    if (this.disposed || !message || message.conversationId !== this.snapshot.selectedId || message.submission !== 'uncertain') return;
    const conversation = this.keyByReference.get(message.conversationId);
    if (!conversation) return;
    message.submission = 'retrying';
    this.publish({ ...this.snapshot });
    let submission: LocalSend['submission'];
    try { await this.queueLocalText(conversation, id, message); }
    catch { submission = 'uncertain'; }
    if (this.localSends.get(id) !== message) return;
    message.submission = submission;
    this.publish({ ...this.snapshot });
  }

  /** Returns edit support only for an authored, committed text in this workspace. */
  canEdit(message: PrivateMessage): boolean {
    return !!this.port.queueTextEdit && message.editable === true && !message.attachment && this.ownsMessage(message);
  }

  /** Allows withdrawal of the account's committed text or attachments until withdrawn. */
  ownsMessage(message: PrivateMessage): boolean {
    return message.outgoing && message.authorId === this.scope.userId && !message.retracted;
  }

  /** Uses the account-relative conversation and complete message coordinates for revisions. */
  private revisionKey(conversationId: string, target: MessageTarget): string {
    return [conversationId, target.sequence, target.authorId, target.randomId].join(':');
  }

  /** Reads the local revision status for an exact committed row. */
  getMessageRevision(conversationId: string, target: MessageTarget): Readonly<MessageRevision> | undefined {
    return this.revisions.get(this.revisionKey(conversationId, target));
  }

  /** Queues one edit and retains the same ID if local persistence of an identical retry was uncertain. */
  async editText(conversationId: string, original: PrivateMessage, text: string): Promise<void> {
    const conversation = this.keyByReference.get(conversationId);
    const key = this.revisionKey(conversationId, original);
    const message = this.snapshot.messages.find((item) => this.revisionKey(conversationId, item) === key);
    const queue = this.port.queueTextEdit;
    if (this.disposed || this.snapshot.selectedId !== conversationId || !conversation || !message || !queue || !this.canEdit(message)) {
      throw new Error('当前消息无法编辑。');
    }
    if (message.text !== original.text || message.editRevision !== original.editRevision) {
      throw new Error('消息已在另一处更新，请重新打开编辑。');
    }
    if (!text.trim() || Array.from(text).length > 4096 || text === original.text) {
      throw new Error('请填写有修改的正文，最多 4096 个字符。');
    }
    const target = { authorId: message.authorId, randomId: message.randomId, sequence: message.sequence };
    await this.submitRevision(conversationId, key, { kind: 'edit', text, revision: message.editRevision ?? 0 },
      (id) => queue.call(this.port, conversation, id, target, text));
  }

  /** Queues withdrawal of the exact currently displayed self-authored row. */
  async retractMessage(conversationId: string, target: MessageTarget): Promise<void> {
    const conversation = this.keyByReference.get(conversationId);
    const key = this.revisionKey(conversationId, target);
    const original = this.snapshot.messages.find((item) => this.revisionKey(conversationId, item) === key);
    const queue = this.port.queueRetraction;
    if (this.disposed || this.snapshot.selectedId !== conversationId || !conversation || !original || !queue || !this.ownsMessage(original)) {
      throw new Error('当前消息无法撤回。');
    }
    const exact = { authorId: original.authorId, randomId: original.randomId, sequence: original.sequence };
    await this.submitRevision(conversationId, key, { kind: 'retract' },
      (id) => queue.call(this.port, conversation, id, exact));
  }

  /** Queues an explicit selection or removal for a currently visible committed message. */
  async setMessageReaction(conversationId: string, target: MessageTarget, emoji: MessageReactionEmoji, remove: boolean): Promise<void> {
    const conversation = this.keyByReference.get(conversationId);
    const key = this.revisionKey(conversationId, target);
    const message = this.snapshot.messages.find((item) => this.revisionKey(conversationId, item) === key);
    const queue = this.port.queueReaction;
    if (this.disposed || this.snapshot.selectedId !== conversationId || !conversation || !message || message.retracted || !queue) {
      throw new Error('当前消息无法回应。');
    }
    const exact = { authorId: message.authorId, randomId: message.randomId, sequence: message.sequence };
    await this.submitRevision(conversationId, key, { kind: 'reaction', emoji, remove },
      (id) => queue.call(this.port, conversation, id, exact, emoji, remove));
  }

  /** Serializes revisions of a local row and reuses the ID for an uncertain identical retry. */
  private async submitRevision(conversationId: string, key: string, intent: RevisionIntent, enqueue: (id: string) => Promise<void>): Promise<void> {
    const previous = this.revisions.get(key);
    if (previous && previous.stage !== 'failed' && previous.stage !== 'rejected') {
      throw new Error('这条消息已有操作等待确认。');
    }
    const retry = previous?.stage === 'failed' && sameRevisionIntent(previous, intent);
    const id = retry ? previous.id : this.port.createClientMessageId();
    const revision: MessageRevision = { ...intent, id, conversationId, stage: 'submitting' };
    this.revisions.set(key, revision);
    this.publish({ ...this.snapshot });
    try {
      await enqueue(id);
      revision.stage = 'queued';
    } catch {
      revision.stage = 'failed';
      const action = { edit: '编辑', retract: '撤回', reaction: '回应' }[intent.kind];
      throw new Error(`${action}未加入发件箱，请重试。`);
    } finally {
      if (!this.disposed && this.revisions.get(key) === revision) this.publish({ ...this.snapshot });
    }
  }

  /** Queues the selected committed message by key, keeping the source and destination drafts intact. */
  async forwardMessage(sourceId: string, sequence: string, destinationId: string, options: ForwardOptions): Promise<void> {
    const source = this.keyByReference.get(sourceId);
    const destination = this.keyByReference.get(destinationId);
    const queue = this.port.queueForward;
    const message = this.snapshot.messages.find((item) => item.sequence === sequence);
    if (this.disposed || this.snapshot.selectedId !== sourceId || !source || !destination || !queue || !message || message.noForwards || message.retracted) {
      throw new Error('当前消息无法转发。');
    }
    const id = this.port.createClientMessageId();
    await queue.call(this.port, destination, id, { conversation: source, authorId: message.authorId,
      randomId: message.randomId, sequence }, options);
    if (this.disposed || !this.keyByReference.has(destinationId)) return;
    this.localSends.set(id, { conversationId: destinationId, text: '转发消息', forwardFrom: sourceId });
    this.publish({ ...this.snapshot });
  }

  /** Reports a rejected forward in its originating conversation without creating an editable copy. */
  forwardRejection(): number | undefined {
    return [...this.localSends.values()].find(({ forwardFrom, rejection }) =>
      forwardFrom === this.snapshot.selectedId && rejection !== undefined)?.rejection;
  }

  /** Reports a forward waiting for its server receipt in the source conversation. */
  hasPendingForward(): boolean {
    return [...this.localSends.values()].some(({ forwardFrom, rejection }) =>
      forwardFrom === this.snapshot.selectedId && rejection === undefined);
  }

  /** Reports local outstanding sends for the selected conversation. */
  hasPendingMessages(): boolean {
    return [...this.localSends.values()].some(({ conversationId, rejection, submission }) =>
      conversationId === this.snapshot.selectedId && rejection === undefined && !submission);
  }

  /** Exposes only this conversation's terminally rejected messages for editing. */
  getFailedMessages(): { id: string; text: string; code: number; forward?: true }[] {
    return [...this.localSends].flatMap(([id, { conversationId, text, rejection, forwardFrom }]) =>
      conversationId === this.snapshot.selectedId && rejection !== undefined
        ? [{ id, text, code: rejection, ...(forwardFrom && { forward: true as const }) }] : []);
  }

  /** Dismisses a rejected forward without turning it into an editable text send. */
  dismissForwardRejection(): void {
    for (const [id, { forwardFrom, rejection }] of this.localSends) {
      if (forwardFrom === this.snapshot.selectedId && rejection !== undefined) this.localSends.delete(id);
    }
    this.publish({ ...this.snapshot });
  }

  /** Moves a rejected submission out of the timeline when the user restores it as a draft. */
  takeFailedMessage(id: string): { text: string; reply?: PrivateReplyDraft } | undefined {
    const failed = this.localSends.get(id);
    if (!failed || failed.forwardFrom || failed.conversationId !== this.snapshot.selectedId || failed.rejection === undefined) return;
    this.localSends.delete(id);
    this.publish({ ...this.snapshot });
    return { text: failed.text, ...(failed.reply ? { reply: failed.reply } : {}) };
  }

  /** Preserves a pending operation when its durable status temporarily cannot be read. */
  private async readDeliveryReceipt(id: string) {
    try { return await this.port.getDeliveryState(id); }
    catch {
      if (!this.disposed) console.debug('im_delivery_receipt_read_failed');
      return null;
    }
  }

  /** Applies one durable result independently and skips duplicate reads while it is in flight. */
  private async pollDeliveryReceipt(id: string, apply: (value: DeliveryState) => 'committed' | 'updated' | undefined): Promise<void> {
    if (this.pollingReceipts.has(id)) return;
    this.pollingReceipts.add(id);
    try {
      const value = await this.readDeliveryReceipt(id);
      if (this.disposed || !value) return;
      const change = apply(value);
      if (change) this.publish({ ...this.snapshot });
      if (change === 'committed') {
        await this.port.pollUpdates?.();
        await this.refresh();
      }
    } finally {
      this.pollingReceipts.delete(id);
    }
  }

  /** Observes SDK receipts locally and refreshes committed sends once their outcome is known. */
  async refreshDelivery(): Promise<void> {
    if (this.disposed || (!this.localSends.size && !this.attachmentJobs.size && !this.revisions.size)) return;
    const pending = [...this.localSends].filter(([, message]) => message.rejection === undefined);
    const attachments = [...this.attachmentJobs.values()].filter((job) => awaitsAttachmentReceipt(job.stage));
    const revisions = [...this.revisions].filter(([, job]) => job.stage === 'queued');
    const revisionChecks = revisions.map(([key, job]) => this.pollDeliveryReceipt(job.id, (value) => {
      if (this.revisions.get(key) !== job || job.stage !== 'queued') return;
      if (value.state === 'sent') {
        job.stage = 'committed';
        job.operationSequence = value.convSeq;
        return 'committed';
      }
      if (value.state === 'rejected') {
        job.stage = 'rejected';
        job.rejection = value.code;
        return 'updated';
      }
    }));
    const attachmentChecks = attachments.map((job) => this.pollDeliveryReceipt(job.id, (value) => {
      if (this.attachmentJobs.get(job.id) !== job || !awaitsAttachmentReceipt(job.stage)) return;
      if (value.state === 'sent') {
        this.attachmentJobs.delete(job.id);
        return 'committed';
      }
      if (value.state === 'rejected') {
        job.stage = 'rejected';
        job.rejection = value.code;
        if (value.code !== 404) job.file = undefined;
        return 'updated';
      }
      if (value.state === 'queued' && job.stage === 'submit-uncertain') {
        job.stage = 'queued';
        return 'updated';
      }
    }));
    const textChecks = pending.map(([id, message]) => this.pollDeliveryReceipt(id, (value) => {
      if (this.localSends.get(id) !== message) return;
      if (value.state === 'sent') {
        this.localSends.delete(id);
        return 'committed';
      }
      if (value.state === 'rejected') {
        this.localSends.set(id, { ...message, rejection: value.code, submission: undefined });
        return 'updated';
      }
      if (value.state === 'queued' && message.submission) {
        this.localSends.set(id, { ...message, submission: undefined });
        return 'updated';
      }
    }));
    const id = this.snapshot.selectedId;
    const waitingForHistory = id && this.snapshot.messages.some((message) => this.getMessageRevision(id, message)?.stage === 'committed');
    await Promise.all([...revisionChecks, ...attachmentChecks, ...textChecks, waitingForHistory ? this.refresh() : undefined]);
  }

  /** Marks a private position only when the visible timeline still represents the current history. */
  async markSelectedRead(rendered: PrivateChatSnapshot): Promise<void> {
    if (this.disposed || this.historyCenter !== null || rendered.selectedId !== this.snapshot.selectedId
      || rendered.messages !== this.snapshot.messages) return;
    const id = rendered.selectedId;
    const key = id ? this.keyByReference.get(id) : undefined;
    if (!id || !key || key.startsWith('chat:')) return;
    const incoming = rendered.messages.filter((message) => !message.outgoing);
    const latest = incoming.reduce((max, message) => BigInt(message.sequence) > BigInt(max) ? message.sequence : max, '0');
    const known = [this.readPositions.get(id), this.dialogByReference.get(id)?.readInbox, this.pendingReadPositions.get(id)];
    const position = BigInt(latest);
    if (position <= 0n || known.some((value) => value && position <= BigInt(value))) return;
    this.pendingReadPositions.set(id, latest);
    try { await this.port.markRead(key, latest); }
    finally {
      if (this.pendingReadPositions.get(id) === latest) this.pendingReadPositions.delete(id);
    }
    if (this.disposed || position <= BigInt(this.readPositions.get(id) ?? '0')) return;
    this.readPositions.set(id, latest);
    const dialog = this.dialogByReference.get(id);
    if ((dialog && BigInt(dialog.topSequence) > position) || (this.snapshot.selectedId === id
      && this.snapshot.messages.some((message) => !message.outgoing && BigInt(message.sequence) > position))) return;
    this.publish({ ...this.snapshot, conversations: this.snapshot.conversations.map((item) => item.id === id ? { ...item, unread: 0 } : item) });
  }

  /** Uses the peer's authoritative read-outbox cursor to label confirmed outgoing messages. */
  isMessageRead(sequence: string): boolean {
    const dialog = this.snapshot.selectedId ? this.dialogByReference.get(this.snapshot.selectedId) : undefined;
    return !!dialog && 'peerId' in dialog && BigInt(sequence) > 0n && BigInt(sequence) <= BigInt(dialog.readOutbox);
  }

}

/** An uncertain retry reuses its ID only for the exact same operation intent. */
function sameRevisionIntent(previous: RevisionIntent, next: RevisionIntent): boolean {
  switch (next.kind) {
    case 'edit': return previous.kind === 'edit' && previous.text === next.text;
    case 'reaction': return previous.kind === 'reaction' && previous.emoji === next.emoji && previous.remove === next.remove;
    case 'retract': return previous.kind === 'retract';
  }
}

/** A history projection at or beyond the receipt reconciles an edit or reaction. */
function hasConfirmedRevision(message: PrivateMessage, edit: MessageRevision): boolean {
  if (edit.stage !== 'committed' || edit.operationSequence === undefined) return false;
  if (edit.kind === 'reaction') {
    return message.reactionAsOf !== undefined && BigInt(message.reactionAsOf) >= BigInt(edit.operationSequence);
  }
  return edit.kind === 'edit' && message.edited === true
    && message.editRevision !== undefined && message.editRevision > edit.revision
    && message.editAsOf !== undefined && BigInt(message.editAsOf) >= BigInt(edit.operationSequence);
}

/** Orders exact server positions without converting a difference through Number. */
function ordered(messages: PrivateMessage[]): PrivateMessage[] {
  return [...messages].sort((a, b) => BigInt(a.sequence) < BigInt(b.sequence) ? -1 : BigInt(a.sequence) > BigInt(b.sequence) ? 1 : 0);
}

/** Merges canonical positions exactly; newer projections replace duplicate positions before ordering. */
function mergeHistory(...pages: PrivateMessage[][]): PrivateMessage[] {
  const messages = new Map<string, PrivateMessage>();
  for (const page of pages) for (const message of page) messages.set(message.sequence, message);
  return ordered([...messages.values()]);
}
