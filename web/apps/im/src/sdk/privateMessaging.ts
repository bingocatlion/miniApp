import { v7 as uuidv7 } from 'uuid';
import type { GroupInfoField, PrivatePeerPresence } from '../chat/contracts';
import { messageReactionEmojis, PrivatePeerUnavailableError, type DeliveryState, type ForwardOptions, type ForwardSource, type GroupInvalidation, type GroupMemberRole, type GroupMembershipAction, type GroupRoster, type IncomingMessageNotice, type MessageReaction, type MessageReactionEmoji, type MessageTarget, type PrivateMessage, type PrivateMessagingPort, type PrivateReply, type PrivateTypingEvent } from '../chat/contracts';
import { privateConversationKey } from '../chat/privateConversation';
import { projectWire2Attachment } from './wire2Attachment';

type BrowserSdk = typeof import('../../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js');
type Client = InstanceType<BrowserSdk['MessagingClient']>;
type MessagingClient = Client & {
  getCurrentBasicGroup?: (groupId: string) => Promise<unknown>;
  getWire2BasicGroupRoster?: (groupId: string) => Promise<unknown>;
  editWire2BasicGroupInfo?: (groupId: string, field: GroupInfoField, value: string) => Promise<void>;
  changeWire2BasicGroupMembership?: (operationId: string, groupId: string, userId: string, action: string) => Promise<unknown>;
  createWire2BasicGroup?: (operationId: string, title: string, memberIds: string[]) => Promise<unknown>;
  queueWire2TextReply?: (conversation: string, id: string, targetSequence: string, text: string) => Promise<void>;
  queueWire2TextEdit?: (conversation: string, id: string, target: MessageTarget, text: string) => Promise<void>;
  queueWire2Retract?: (conversation: string, id: string, target: MessageTarget) => Promise<void>;
  queueWire2Reaction?: (conversation: string, id: string, target: MessageTarget, emoji: string, remove: boolean) => Promise<void>;
  queueWire2Forward?: (conversation: string, id: string, source: ForwardSource & ForwardOptions) => Promise<void>;
  setWire2Typing?: (conversation: string, active: boolean) => Promise<void>;
  setWire2DialogPinned?: (conversation: string, pinned: boolean) => Promise<void>;
  setWire2DialogUnread?: (conversation: string, unread: boolean) => Promise<void>;
  searchWire2Messages?: (conversation: string, query: string, before: string | undefined, limit: number)
    => Promise<{ messages: HistoryMessage[]; nextBefore: string | null }>;
};
type HistoryMessage = Awaited<ReturnType<Client['getHistory']>>['messages'][number] & {
  forwardOrigin?: unknown;
  editRevision?: unknown;
  editAsOf?: unknown;
  reactionAsOf?: unknown;
  retracted?: unknown;
};

interface SdkUpdate {
  kind: string;
  peer_type?: string | number;
  peer_id?: unknown;
  peer_id_string?: unknown;
  actor_user_id?: unknown;
  is_typing?: unknown;
  group_id?: unknown;
  reason?: string;
  payloadJson?: string;
  payload_json?: string;
  message?: unknown;
}

/** Preserves SDK i64 values and rejects narrowing through JavaScript Number. */
function decimal(value: unknown, zero = false): string {
  const text = typeof value === 'bigint' ? value.toString() : value;
  if (typeof text !== 'string' || !(zero ? /^(0|[1-9][0-9]*)$/ : /^[1-9][0-9]*$/).test(text)
    || BigInt(text) > 9223372036854775807n) throw new Error('invalid SDK decimal position');
  return text;
}

/** Preserves the original numeric lexemes in older SDK update callbacks. */
function incomingNotice(event: SdkUpdate, hasGroups: boolean): IncomingMessageNotice | undefined {
  try {
    const json = event.payloadJson ?? event.payload_json;
    const exactFields = ['app_id', 'peer_id', 'from_id', 'message_id'];
    const update: SdkUpdate = typeof json === 'string' ? JSON.parse(json,
      (key, value: unknown, context?: { source?: string }) =>
        typeof value === 'number' && exactFields.includes(key) ? context?.source ?? value : value) : event;
    if (update?.kind !== 'new_message' || !update.message || typeof update.message !== 'object') return;
    const message = update.message as Record<string, unknown>;
    if (message.is_outgoing !== false || message.is_silent === true || message.is_pending === true
      || message.is_service === true || message.from_id_type !== 1) return;
    const kind = message.peer_type === 1 ? 'private' : hasGroups && message.peer_type === 2 ? 'group' : undefined;
    if (!kind || typeof message.date !== 'number' || !Number.isSafeInteger(message.date * 1_000) || message.date <= 0) return;
    const exactDecimal = (value: unknown) => decimal(typeof value === 'number' && Number.isSafeInteger(value) ? String(value) : value);
    const id = exactDecimal(message.peer_id);
    const authorId = exactDecimal(message.from_id);
    if (kind === 'private' && id !== authorId) return;
    return { kind, id, authorId, appId: exactDecimal(message.app_id), sequence: exactDecimal(message.message_id), sentAt: message.date * 1_000 };
  } catch { return; }
}

/** Projects either live SDK JSON envelopes or structured typing payloads with exact peer IDs. */
function conversationTyping(event: SdkUpdate, hasGroups: boolean): PrivateTypingEvent | undefined {
  try {
    const payload = event.payloadJson ?? event.payload_json;
    const value: SdkUpdate | null = typeof payload === 'string' ? JSON.parse(payload) : event;
    if (value?.kind !== 'user_typing' || typeof value.is_typing !== 'boolean') return;
    const userId = decimal(value.actor_user_id);
    if (hasGroups && (value.peer_type === 2 || value.peer_type === 'chat')) {
      const groupId = decimal(value.peer_type === 2 ? value.peer_id_string : value.peer_id);
      return { userId, groupId, active: value.is_typing };
    }
    const peer = value.peer_type === 1 ? value.peer_id_string : value.peer_type === 'user' ? value.peer_id : undefined;
    if (peer !== undefined && decimal(peer) === userId) return { userId, active: value.is_typing };
  } catch { return; }
}

/** Wire2 message keys carry nonzero signed random identifiers. */
function randomId(value: unknown): string {
  const text = typeof value === 'bigint' ? value.toString() : value;
  if (typeof text !== 'string' || !/^-?[1-9][0-9]{0,18}$/.test(text)
    || BigInt(text) < -9223372036854775808n || BigInt(text) > 9223372036854775807n) {
    throw new Error('invalid SDK message key');
  }
  return text;
}

/** Rejects malformed public projections while keeping every identifier as its original decimal string. */
function publicUser(value: { userId: string; username: string | null; displayName: string }) {
  const userId = decimal(value.userId);
  if (typeof value.username !== 'string' || !/^[a-z0-9]{16}$/.test(value.username)
    || typeof value.displayName !== 'string' || !value.displayName.trim()) throw new Error('invalid public user profile');
  return { userId, username: value.username, displayName: value.displayName };
}

/** Preserves typed presence when the SDK can read it and leaves old or malformed projections unknown. */
function publicPresence(value: unknown): PrivatePeerPresence | undefined {
  if (!value || typeof value !== 'object' || !('state' in value)) return undefined;
  if (value.state === 'offline') return { state: 'offline' };
  if (value.state === 'online' && 'expiresAt' in value && typeof value.expiresAt === 'number'
    && Number.isSafeInteger(value.expiresAt) && value.expiresAt > Date.now()) {
    return { state: 'online', expiresAt: value.expiresAt };
  }
  return undefined;
}

/** Accepts only an exact reference in the requested conversation and a plain, positioned quote. */
function projectReply(message: HistoryMessage, conversation: string): PrivateReply | undefined {
  const target = message.replyTo;
  const quote = message.replyQuote;
  if (target === undefined && quote === undefined) return undefined;
  if (!target || target.conversation !== conversation) throw new Error('invalid SDK reply reference');
  const reply: PrivateReply = { authorId: decimal(target.authorUserId), randomId: randomId(target.randomId) };
  if (quote !== undefined) {
    if (!quote || typeof quote.text !== 'string' || !Number.isSafeInteger(quote.offset) || quote.offset < 0) {
      throw new Error('invalid SDK reply quote');
    }
    reply.quote = { text: quote.text, offset: quote.offset };
  }
  return reply;
}

/** Accepts canonical counts once per supported choice and keeps the full-width revision. */
function projectReactions(message: HistoryMessage, sequence: string): Pick<PrivateMessage, 'reactions' | 'reactionAsOf'> {
  if (message.reactionAsOf === undefined) return {};
  const reactionAsOf = decimal(message.reactionAsOf);
  if (BigInt(reactionAsOf) <= BigInt(sequence) || !Array.isArray(message.reactions)) throw new Error('invalid SDK reaction revision');
  const seen = new Set<string>();
  const reactions: MessageReaction[] = message.reactions.map(({ emoji, count, mine }) => {
    const choice = messageReactionEmojis.find((candidate) => candidate === emoji);
    if (!choice || seen.has(choice) || !Number.isSafeInteger(count) || count < 1 || count > 0x7fffffff || typeof mine !== 'boolean') {
      throw new Error('invalid SDK reaction counts');
    }
    seen.add(choice);
    return { emoji: choice, count, chosen: mine };
  });
  return { reactions, reactionAsOf };
}

/** Accepts only the canonical group-role domain from the verified SDK link. */
function groupRole(value: unknown): value is GroupMemberRole {
  return value === 'creator' || value === 'admin' || value === 'member';
}

/** Validates the complete current roster before presenting any privileged controls. */
function projectGroupRoster(raw: unknown, scope: { appId: string; userId: string }, groupId: string): GroupRoster {
  const view = raw as Partial<GroupRoster> & { appId?: unknown; callerId?: unknown };
  if (!view || view.appId !== scope.appId || view.callerId !== scope.userId || view.groupId !== groupId
    || typeof view.title !== 'string' || !view.title.trim() || typeof view.about !== 'string'
    || !groupRole(view.selfRole) || typeof view.canInvite !== 'boolean' || typeof view.canRemove !== 'boolean'
    || !Array.isArray(view.members) || !view.members.length || view.members.length > 200) throw new Error('invalid SDK group roster');
  const members = view.members.map((member) => {
    if (!member || !groupRole(member.role)) throw new Error('invalid SDK group role');
    return { userId: decimal(member.userId), role: member.role };
  });
  if (new Set(members.map((member) => member.userId)).size !== members.length
    || members.find((member) => member.userId === scope.userId)?.role !== view.selfRole
    || (view.selfRole === 'member' && (view.canInvite || view.canRemove || view.canEditInfo))) throw new Error('invalid SDK roster roles');
  const info = view.infoRevision !== undefined && typeof view.canEditInfo === 'boolean'
    ? { infoRevision: decimal(view.infoRevision, true), canEditInfo: view.canEditInfo } : {};
  return { groupId, title: view.title, about: view.about, memberRevision: decimal(view.memberRevision, true),
    selfRole: view.selfRole, canInvite: view.canInvite, canRemove: view.canRemove, members, ...info };
}

/** Projects a canonical timeline or search row through the same verified message boundary. */
function projectMessage(message: HistoryMessage, conversation: string): PrivateMessage {
  if (message.ref.conversation !== conversation) throw new Error('SDK history conversation mismatch');
  const authorId = decimal(message.sender.userId);
  if (decimal(message.ref.authorUserId) !== authorId) throw new Error('SDK history author mismatch');
  if (message.retracted === true) {
    return { authorId, randomId: randomId(message.ref.randomId), sequence: decimal(message.convSeq),
      text: '消息已撤回', outgoing: message.out, timestampMs: message.timestampMs, retracted: true, noForwards: true };
  }
  const reply = projectReply(message, conversation);
  const media = projectWire2Attachment(message.content.media);
  const content = message.content.text;
  const plainText = content && typeof content === 'object' && 'text' in content && typeof content.text === 'string'
    ? content.text : undefined;
  const origin = message.forwardOrigin;
  const forwardedFrom = origin && typeof origin === 'object' && 'authorName' in origin && typeof origin.authorName === 'string'
    ? { authorName: origin.authorName } : undefined;
  const text = media ? media.caption : plainText ?? '暂不支持的消息类型';
  const revision = message.editRevision;
  const confirmedRevision = message.edited === true && typeof revision === 'number'
    && Number.isInteger(revision) && revision > 0 && revision <= 0x7fffffff;
  const editAsOf = confirmedRevision && message.editAsOf !== undefined ? decimal(message.editAsOf) : undefined;
  const sequence = decimal(message.convSeq);
  return { authorId, randomId: randomId(message.ref.randomId),
    sequence, text, outgoing: message.out, timestampMs: message.timestampMs,
    ...projectReactions(message, sequence),
    ...(message.edited === true && { edited: true }),
    ...(confirmedRevision && { editRevision: revision }),
    ...(editAsOf && { editAsOf }),
    ...(message.out && !media && !!plainText?.trim() && { editable: true }),
    ...(media ? { attachment: media.attachment } : {}),
    ...(reply ? { reply } : {}),
    ...(message.content.noforwards === true && { noForwards: true }),
    ...(forwardedFrom && { forwardedFrom }) };
}

/** Adapts public SDK operations and invalidation events to private application ports. */
export function createPrivateMessagingPort(_sdk: BrowserSdk, initialClient: MessagingClient, isClosed: () => boolean) {
  const listeners = new Set<(event?: GroupInvalidation) => void>();
  const typingListeners = new Set<(event: PrivateTypingEvent) => void>();
  const rosterListeners = new Set<(groupId: string) => void>();
  const incomingListeners = new Set<(notice: IncomingMessageNotice) => void>();
  let client = initialClient;
  let linkReads = new AbortController();
  const hasGroups = typeof initialClient.getCurrentBasicGroup === 'function';
  const hasReplies = typeof initialClient.queueWire2TextReply === 'function';
  // The frozen SDK clears a snapshot mark when it applies a numeric read receipt.
  const legacyUnread = typeof initialClient.setWire2DialogUnread === 'function' ? null : {
    confirmed: new Set<string>(), retainedAfterRead: new Set<string>(),
  };
  const changes = new Set(['new_message', 'message_edited', 'messages_deleted', 'dialog_updated', 'read_history_updated', 'message_sent_success', 'message_sent_failed', 'database_rebuilt', 'history_invalidated', 'chat_updated', 'sync_completed']);
  /** Transfers view notifications to the replacement without accepting updates from the retired link. */
  const attach = (source: MessagingClient) => {
    source.set_update_listener((event: SdkUpdate) => {
      if (isClosed() || source !== client) return;
      if (event.kind === 'database_rebuilt') {
        legacyUnread?.confirmed.clear();
        legacyUnread?.retainedAfterRead.clear();
      }
      if (event.kind === 'user_typing') {
        const typing = conversationTyping(event, hasGroups);
        if (typing) for (const listener of typingListeners) listener(typing);
        return;
      }
      if (!changes.has(event.kind)) return;
      if (hasGroups && event.kind === 'dialog_updated' && event.peer_type === 2) {
        try {
          const groupId = decimal(event.peer_id_string);
          for (const listener of rosterListeners) listener(groupId);
        } catch { console.debug('im_group_roster_event_without_exact_id'); }
      }
      if (hasGroups && event.kind === 'history_invalidated' && event.peer_type === 2) {
        if (event.reason === 'group_membership_removed') {
          let groupId: string | null;
          try { groupId = decimal(event.group_id); }
          catch { groupId = null; }
          for (const listener of listeners) listener({ groupId });
          return;
        }
        if (event.reason === 'wire2_plain_cache_reset') {
          for (const listener of listeners) listener({ groupId: null });
          return;
        }
      }
      for (const listener of listeners) listener();
      if (event.kind === 'new_message' && incomingListeners.size) {
        const notice = incomingNotice(event, hasGroups);
        if (notice) for (const listener of incomingListeners) listener(notice);
      }
    });
  };
  attach(client);
  /** Rejects late view work before it touches a released WASM handle. */
  const requireOpen = () => { if (isClosed() || linkReads.signal.aborted) throw new Error('IM runtime is closed'); };
  const retired = Symbol('retired IM read');

  /** Repeats a query or monotonic receipt once on a confirmed replacement even if the retired SDK never settles. */
  async function readCurrentLink<T>(read: (source: MessagingClient, signal: AbortSignal) => Promise<T>): Promise<T> {
    for (let attempt = 0; attempt < 2; attempt++) {
      requireOpen();
      const source = client;
      const signal = linkReads.signal;
      let retire!: () => void;
      const replaced = new Promise<typeof retired>((resolve) => { retire = () => resolve(retired); });
      signal.addEventListener('abort', retire, { once: true });
      try {
        const value = await Promise.race([read(source, signal), replaced]);
        requireOpen();
        if (!signal.aborted && value !== retired) return value;
      } catch (cause) {
        requireOpen();
        if (!signal.aborted) throw cause;
      } finally {
        signal.removeEventListener('abort', retire);
      }
    }
    throw new Error('IM connection changed during authorized read');
  }

  const port: PrivateMessagingPort = {
    /** Searches only server-authorized public users. */
    async searchUsers(query) {
      const users = await readCurrentLink((source) => source.searchImUsers(query, 20));
      return users.map(publicUser);
    },
    /** Looks up the peer using the authenticated application profile authority. */
    async verifyPeer(userId) {
      const value = await readCurrentLink((source) => source.getImUserProfile(userId)).catch((cause: unknown) => {
        requireOpen();
        if (cause && typeof cause === 'object' && 'kind' in cause && cause.kind === 'CoreError'
          && 'message' in cause && typeof cause.message === 'string') {
          const status = /^API error: (\d{3}) - /.exec(cause.message)?.[1];
          if (cause.message === 'API error: 404 - RPC error: 404 - user not found'
            || cause.message === 'API error: 404 - user not found') {
            console.debug('im_private_peer_unavailable');
            throw new PrivatePeerUnavailableError();
          }
          console.debug('im_private_peer_lookup_failed', status ?? 'transport');
        }
        throw cause;
      });
      requireOpen();
      const profile = publicUser(value);
      if (profile.userId !== userId) throw new Error('peer identity mismatch');
      console.debug('im_peer_verified');
      const presence = publicPresence('presence' in value ? value.presence : undefined);
      return presence ? { ...profile, presence } : profile;
    },
    ...(hasGroups && {
      /** Looks up a fresh group identity and compares it to this runtime's confirmed account. */
      async verifyGroup(groupId: string) {
        decimal(groupId);
        const { group, scope } = await readCurrentLink(async (source, signal) => {
          const group = await source.getCurrentBasicGroup?.(groupId);
          signal.throwIfAborted();
          return { group, scope: await source.getConfirmedImScope() };
        });
        if (!scope || !group || typeof group !== 'object' || !('appId' in group) || group.appId !== scope.appId
          || !('callerId' in group) || group.callerId !== scope.userId || !('groupId' in group) || group.groupId !== groupId
          || !('title' in group) || typeof group.title !== 'string' || !group.title.trim()) {
          throw new Error('group identity mismatch');
        }
        return { groupId, title: group.title };
      },
    }),
    ...(hasGroups && typeof initialClient.createWire2BasicGroup === 'function' && {
      /** Submits a stable operation exclusively on the current client's authenticated link. */
      async createGroup(operationId: string, title: string, memberIds: string[]) {
        requireOpen();
        const source = client;
        if (!source.createWire2BasicGroup) throw new Error('当前消息组件暂不支持建群。');
        const result = await source.createWire2BasicGroup(operationId, title, memberIds.map((id) => decimal(id)));
        requireOpen();
        if (source !== client || !result || typeof result !== 'object' || !('state' in result)) throw new Error('群聊确认不可用。');
        if (result.state === 'created' && 'groupId' in result) return decimal(result.groupId);
        if (result.state === 'rejected' && 'code' in result && typeof result.code === 'number') {
          throw Object.assign(new Error('网关拒绝创建群聊。'), { code: result.code });
        }
        throw new Error('群聊确认不可用。');
      },
    }),
    ...(hasGroups && typeof initialClient.getWire2BasicGroupRoster === 'function' && {
      /** Reads the roster only from the still-verified instance that supplied the account. */
      async getGroupRoster(groupId: string) {
        requireOpen();
        const source = client;
        const scope = await source.getConfirmedImScope();
        requireOpen();
        if (!scope || source !== client || !source.getWire2BasicGroupRoster) throw new Error('当前群成员暂不可用。');
        const roster = await source.getWire2BasicGroupRoster(decimal(groupId));
        requireOpen();
        if (source !== client) throw new Error('群成员响应已失效。');
        return projectGroupRoster(roster, scope, groupId);
      },
      /** Observes authoritative group dialog changes without refreshes on private traffic. */
      subscribeGroupRoster(listener: (groupId: string) => void) {
        requireOpen(); rosterListeners.add(listener);
        return () => { rosterListeners.delete(listener); };
      },
    }),
    ...(hasGroups && typeof initialClient.changeWire2BasicGroupMembership === 'function' && {
      /** Keeps the committed receipt on the authenticated group link that issued it. */
      async changeGroupMembership(operationId: string, groupId: string, userId: string, action: GroupMembershipAction) {
        requireOpen();
        const source = client;
        if (!source.changeWire2BasicGroupMembership) throw new Error('当前群成员操作不可用。');
        const result = await source.changeWire2BasicGroupMembership(operationId, decimal(groupId), decimal(userId), action);
        requireOpen();
        if (source !== client || !result || typeof result !== 'object' || !('state' in result)) throw new Error('群成员回执已失效。');
        if (result.state === 'rejected' && 'code' in result && typeof result.code === 'number') {
          throw Object.assign(new Error('网关拒绝群成员操作。'), { code: result.code });
        }
        if (result.state !== 'completed' || !('groupId' in result) || result.groupId !== groupId
          || !('changed' in result) || typeof result.changed !== 'boolean' || !('memberRevision' in result)) throw new Error('群成员回执无效。');
        return { groupId, changed: result.changed, memberRevision: decimal(result.memberRevision, true) };
      },
    }),
    ...(hasGroups && typeof initialClient.editWire2BasicGroupInfo === 'function' && {
      /** Uses the authorized instance's independent group metadata mutation. */
      async editGroupInfo(groupId: string, field: GroupInfoField, value: string) {
        requireOpen();
        const source = client;
        if (!source.editWire2BasicGroupInfo) throw new Error('当前群资料编辑不可用。');
        await source.editWire2BasicGroupInfo(decimal(groupId), field, value);
        requireOpen();
        if (source !== client) throw new Error('群资料编辑回执已失效。');
      },
    }),
    /** Reads the SDK's scoped canonical dialog cache, retaining all full-width positions. */
    async getDialogs(offset, limit) {
      requireOpen();
      const source = client;
      const scope = await source.getConfirmedImScope();
      requireOpen();
      if (!scope) throw new Error('IM scope is unavailable');
      if (source !== client) throw new Error('IM connection changed during dialog read');
      const page = await source.get_local_dialogs_page(0, limit, offset);
      requireOpen();
      if (source !== client) throw new Error('IM connection changed during dialog read');
      const dialogs = page.dialogs.filter((item: { peer_type_name: string }) =>
        item.peer_type_name === 'user' || (hasGroups && item.peer_type_name === 'chat'))
        .map((item: Record<string, unknown>) => {
          if (decimal(item.app_id) !== scope.appId) throw new Error('SDK dialog application mismatch');
          if (typeof item.unread_count !== 'number' || !Number.isInteger(item.unread_count) || item.unread_count < 0) throw new Error('invalid unread count');
          const identity = item.peer_type_name === 'chat' ? { groupId: decimal(item.peer_id) } : { peerId: decimal(item.peer_id) };
          const pinRank = item.is_pinned === true && typeof item.pinned_order === 'number'
            && Number.isSafeInteger(item.pinned_order) && item.pinned_order > 0 ? item.pinned_order : undefined;
          let unreadMark = item.is_unread_mark === true;
          if (legacyUnread && identity.peerId !== undefined) {
            const conversation = privateConversationKey(scope.userId, identity.peerId);
            if (unreadMark) legacyUnread.confirmed.add(conversation);
            else if (legacyUnread.retainedAfterRead.has(conversation)) unreadMark = true;
            else legacyUnread.confirmed.delete(conversation);
          }
          return { ...identity, topSequence: decimal(item.top_message, true),
            readInbox: decimal(item.read_inbox_max, true), readOutbox: decimal(item.read_outbox_max, true),
            unread: item.unread_count, ...(pinRank && { pinRank }), ...(unreadMark && { unreadMark: true }) };
        });
      const nextOffset: unknown = page.next_offset ?? null;
      if (nextOffset !== null && (typeof nextOffset !== 'number' || !Number.isInteger(nextOffset)
        || nextOffset <= offset || nextOffset > 0xffffffff)) {
        throw new Error('invalid SDK dialog offset');
      }
      return { dialogs, nextOffset };
    },
    /** Reads canonical PLAIN history through the SDK's cache and hole-aware fetch path. */
    async getHistory(conversation, query) {
      console.debug('im_history_step', 'requested');
      const page = await readCurrentLink((source) => source.getHistory(conversation, query));
      console.debug('im_history_received', page.messages.length);
      const messages = page.messages.map((message) => projectMessage(message, conversation));
      return { messages, topSequence: decimal(page.topConvSeq, true) };
    },
    ...(typeof initialClient.searchWire2Messages === 'function' && {
      /** Searches the current client and rejects pages from a replaced connection. */
      async searchMessages(conversation: string, query: string, before?: string) {
        requireOpen();
        const source = client;
        if (!source.searchWire2Messages) throw new Error('当前会话无法搜索消息。');
        const page = await source.searchWire2Messages(conversation, query, before === undefined ? undefined : decimal(before), 25);
        requireOpen();
        if (source !== client) throw new Error('IM connection changed during message search');
        const messages = page.messages.map((message) => projectMessage(message, conversation));
        const nextBefore = page.nextBefore === null ? null : decimal(page.nextBefore);
        if (nextBefore !== null && before !== undefined && BigInt(nextBefore) >= BigInt(before)) {
          throw new Error('invalid SDK message search cursor');
        }
        return { messages, nextBefore };
      },
    }),
    /** Creates one stable UUIDv7 before queuing; retries keep that exact identifier. */
    createClientMessageId() { requireOpen(); return uuidv7(); },
    /** Persists text in the SDK outbox; this return alone does not mean server delivery. */
    async queueText(conversation, clientMessageId, text) {
      requireOpen();
      await client.queueWire2Text(conversation, clientMessageId, text);
    },
    ...(hasReplies && {
      /** Writes an exact committed target through the same durable queue as a plain send. */
      async queueTextReply(conversation: string, clientMessageId: string, targetSequence: string, text: string) {
        requireOpen();
        if (!client.queueWire2TextReply || (conversation.startsWith('chat:') && !hasGroups)) throw new Error('回复发送暂不可用。');
        await client.queueWire2TextReply(conversation, clientMessageId, decimal(targetSequence), text);
      },
    }),
    ...(typeof initialClient.queueWire2TextEdit === 'function' && {
      /** Queues the authored text against an immutable, full-width server key. */
      async queueTextEdit(conversation: string, id: string, target: MessageTarget, text: string) {
        requireOpen();
        if (!client.queueWire2TextEdit) throw new Error('当前消息组件暂不支持编辑。');
        await client.queueWire2TextEdit(conversation, id, {
          authorId: decimal(target.authorId), randomId: randomId(target.randomId), sequence: decimal(target.sequence),
        }, text);
      },
    }),
    ...(typeof initialClient.queueWire2Retract === 'function' && {
      /** Queues a content-free withdrawal in the verified account's current client. */
      async queueRetraction(conversation: string, id: string, target: MessageTarget) {
        requireOpen();
        if (!client.queueWire2Retract) throw new Error('当前消息组件暂不支持撤回。');
        await client.queueWire2Retract(conversation, id, {
          authorId: decimal(target.authorId), randomId: randomId(target.randomId), sequence: decimal(target.sequence),
        });
      },
    }),
    ...(typeof initialClient.queueWire2Reaction === 'function' && {
      /** Queues an explicit add or remove against the complete committed key. */
      async queueReaction(conversation: string, id: string, target: MessageTarget, emoji: MessageReactionEmoji, remove: boolean) {
        requireOpen();
        if (!client.queueWire2Reaction) throw new Error('当前消息组件暂不支持回应。');
        await client.queueWire2Reaction(conversation, id, {
          authorId: decimal(target.authorId), randomId: randomId(target.randomId), sequence: decimal(target.sequence),
        }, emoji, remove);
      },
    }),
    ...(typeof initialClient.queueWire2Forward === 'function' && {
      /** Queues only exact source coordinates and forward options through the scoped SDK. */
      async queueForward(conversation: string, id: string, source: ForwardSource, options: ForwardOptions) {
        requireOpen();
        if (!client.queueWire2Forward) throw new Error('转发暂不可用。');
        await client.queueWire2Forward(conversation, id, { ...options, conversation: source.conversation,
          authorId: decimal(source.authorId), randomId: randomId(source.randomId), sequence: decimal(source.sequence) });
      },
    }),
    /** Reads durable delivery state without sending or inventing a server acknowledgement. */
    async getDeliveryState(clientMessageId): Promise<DeliveryState | null> {
      requireOpen();
      const value = await client.getWire2OutboxStatus(clientMessageId);
      if (value === null) return null;
      if (value.state === 'queued') return { state: 'queued' };
      if (value.state === 'sent') return { state: 'sent', convSeq: decimal(value.convSeq), randomId: randomId(value.randomId), pts: decimal(value.pts, true) };
      if (value.state === 'rejected') return { state: 'rejected', code: value.code };
      throw new Error('unknown SDK delivery state');
    },
    /** Commits the same visible private history position if the authenticated link is replaced. */
    async markRead(conversation, maxSequence) {
      await readCurrentLink((source) => {
        if (legacyUnread?.confirmed.has(conversation)) legacyUnread.retainedAfterRead.add(conversation);
        return source.markRead(conversation, maxSequence);
      });
    },
    ...(typeof initialClient.setWire2DialogPinned === 'function' && {
      /** Submits the desired value on the current verified instance. */
      async setDialogPinned(conversation: string, pinned: boolean) {
        requireOpen();
        if (!client.setWire2DialogPinned) throw new Error('当前会话无法置顶。');
        await client.setWire2DialogPinned(conversation, pinned);
      },
    }),
    ...(typeof initialClient.setWire2DialogUnread === 'function' && {
      /** Submits an account-only manual mark on the connected SDK instance. */
      async setDialogUnread(conversation: string, unread: boolean) {
        requireOpen();
        if (!client.setWire2DialogUnread) throw new Error('当前会话无法标记未读。');
        await client.setWire2DialogUnread(conversation, unread);
      },
    }),
    ...(typeof initialClient.setWire2Typing === 'function' && {
      /** Sends an ephemeral indicator through the current verified client. */
      async setTyping(conversation: string, active: boolean) {
        requireOpen();
        await client.setWire2Typing?.(conversation, active);
      },
    }),
    /** Observes typing without invalidating storage-backed conversations or messages. */
    subscribeTyping(listener) {
      requireOpen(); typingListeners.add(listener);
      return () => { typingListeners.delete(listener); };
    },
    /** Emits committed incoming coordinates from the currently installed SDK link. */
    subscribeIncoming(listener) {
      requireOpen(); incomingListeners.add(listener);
      return () => { incomingListeners.delete(listener); };
    },
    /** Subscribes to invalidations while keeping protocol payloads inside the SDK. */
    subscribeChanges(listener) {
      requireOpen(); listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
  return {
    port,
    /** Preserves the application port and replaces only its verified SDK transport. */
    replaceClient(next: MessagingClient) {
      legacyUnread?.confirmed.clear();
      legacyUnread?.retainedAfterRead.clear();
      attach(next);
      client = next;
      const previous = linkReads;
      linkReads = new AbortController();
      previous.abort();
    },
    /** Clears the old workspace subscriptions when its account ends. */
    release() {
      linkReads.abort();
      listeners.clear(); typingListeners.clear(); rosterListeners.clear(); incomingListeners.clear();
    },
  };
}
