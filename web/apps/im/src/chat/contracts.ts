/** A confirmed app-scoped presence snapshot, with an epoch-millisecond expiry when online. */
export type PrivatePeerPresence = { state: 'online'; expiresAt: number } | { state: 'offline' };

/** Public peer display data returned through the authenticated SDK. */
export interface PrivatePeer {
  userId: string;
  displayName: string;
  username?: string;
  presence?: PrivatePeerPresence;
}

/** An authenticated profile lookup that explicitly denied the requested private peer. */
export class PrivatePeerUnavailableError extends Error {
  constructor() {
    super('当前联系人已不可访问。');
    this.name = 'PrivatePeerUnavailableError';
  }
}

/** Server-owned conversation positions and account preferences. */
interface DialogPositions {
  topSequence: string;
  readInbox: string;
  readOutbox: string;
  unread: number;
  unreadMark?: boolean;
  pinRank?: number;
}

export type PrivateDialog = DialogPositions & { peerId: string };
export type GroupDialog = DialogPositions & { groupId: string };
export type ConversationDialog = PrivateDialog | GroupDialog;
export type GroupInvalidation = { groupId: string | null };

/** An authorized, versioned group roster with the caller's current capabilities. */
export type GroupMemberRole = 'creator' | 'admin' | 'member';
export type GroupInfoField = 'title' | 'about';
export interface GroupRoster {
  groupId: string;
  title: string;
  about: string;
  memberRevision: string;
  selfRole: GroupMemberRole;
  canInvite: boolean;
  canRemove: boolean;
  canEditInfo?: boolean;
  infoRevision?: string;
  members: { userId: string; role: GroupMemberRole }[];
}
export type GroupMembershipAction = 'invite' | 'remove' | 'promote' | 'demote';
export interface GroupMembershipReceipt { groupId: string; memberRevision: string; changed: boolean }

/** A reply to an exact message in the current conversation. */
export interface PrivateReply {
  authorId: string;
  randomId: string;
  quote?: { text: string; offset: number };
}

/** Standard PLAIN emoji choices supported by the current gateway. */
export const messageReactionEmojis = ['👍', '❤️', '😂', '😮', '😢', '🔥', '🎉'] as const;
export type MessageReactionEmoji = (typeof messageReactionEmojis)[number];

/** A server-owned reaction count and the current account's selection. */
export interface MessageReaction {
  emoji: MessageReactionEmoji;
  count: number;
  chosen: boolean;
}

/** Canonical attachment metadata. Only a separate authenticated file operation can access its bytes. */
export interface MessageAttachment {
  kind: 'photo' | 'video' | 'audio' | 'file';
  fileId: string;
  fileName: string;
  mimeType: string;
  sizeBytes: string;
}

/** Reads the authorized bytes for one attachment until its viewer is cancelled. */
export type ReadAttachment = (attachment: MessageAttachment, signal: AbortSignal) => Promise<Uint8Array>;

/** Inclusive Wire2 byte positions, carried as lossless decimal strings. */
export interface AttachmentByteRange {
  start: string;
  end: string;
}

/** Reads only the requested authorized byte interval. */
export type ReadAttachmentRange = (attachment: MessageAttachment, range: AttachmentByteRange, signal: AbortSignal) => Promise<Uint8Array>;

/** A verified object reference ready to submit to the existing durable message outbox. */
export type UploadedAttachment = Pick<MessageAttachment, 'fileId' | 'kind'>;

/** Separates object verification from idempotent message submission. */
export interface AttachmentUploads {
  upload(conversation: string, id: string, file: File, signal: AbortSignal,
    onProgress: (uploadedBytes: number) => void): Promise<UploadedAttachment>;
  cancel?(conversation: string, id: string): Promise<void>;
  queue(conversation: string, id: string, file: UploadedAttachment, caption: string): Promise<void>;
}

/** Plain private message projection; React renders text without interpreting HTML. */
export interface PrivateMessage {
  authorId: string;
  randomId: string;
  sequence: string;
  text: string;
  outgoing: boolean;
  timestampMs: number;
  edited?: boolean;
  retracted?: boolean;
  reactionAsOf?: string;
  reactions?: MessageReaction[];
  editRevision?: number;
  editAsOf?: string;
  editable?: boolean;
  reply?: PrivateReply;
  attachment?: MessageAttachment;
  noForwards?: boolean;
  forwardedFrom?: { authorName: string };
}

/** References one committed message by its complete, lossless Wire2 key. */
export interface MessageTarget {
  authorId: string;
  randomId: string;
  sequence: string;
}

export interface ForwardSource extends MessageTarget {
  conversation: string;
}

export interface ForwardOptions {
  dropAuthor: boolean;
  dropCaption: boolean;
}

export interface PrivateHistory {
  messages: PrivateMessage[];
  topSequence: string;
}

/** An exact history range, or a window around a server sequence. */
export type HistoryQuery = { before?: string; around?: string; limit: number };

/** The result of scanning one authorized range of the selected conversation. */
export interface ConversationSearchPage {
  messages: PrivateMessage[];
  nextBefore: string | null;
}

/** Result of checking a search hit against current conversation history. */
export type ConversationSearchReveal = 'opened' | 'unavailable' | 'stale';

export type DeliveryState =
  | { state: 'queued' }
  | { state: 'sent'; convSeq: string; randomId: string; pts: string }
  | { state: 'rejected'; code: number };

/** A short-lived input state for a peer or a current basic group. */
export interface PrivateTypingEvent {
  userId: string;
  groupId?: string;
  active: boolean;
}

/** Routes a committed incoming message without exposing its contents to the notification surface. */
export interface IncomingMessageNotice {
  kind: 'private' | 'group';
  id: string;
  appId: string;
  authorId: string;
  sequence: string;
  sentAt: number;
}

/** The application's private messaging boundary implemented only by the public SDK adapter. */
export interface PrivateMessagingPort {
  searchUsers(query: string): Promise<PrivatePeer[]>;
  verifyPeer(userId: string): Promise<PrivatePeer>;
  verifyGroup?(groupId: string): Promise<{ groupId: string; title: string }>;
  getGroupRoster?(groupId: string): Promise<GroupRoster>;
  editGroupInfo?(groupId: string, field: GroupInfoField, value: string): Promise<void>;
  changeGroupMembership?(operationId: string, groupId: string, userId: string, action: GroupMembershipAction): Promise<GroupMembershipReceipt>;
  subscribeGroupRoster?(listener: (groupId: string) => void): () => void;
  createGroup?(operationId: string, title: string, memberIds: string[]): Promise<string>;
  getDialogs(offset: number, limit: number): Promise<{ dialogs: ConversationDialog[]; nextOffset: number | null }>;
  getHistory(conversation: string, query: HistoryQuery): Promise<PrivateHistory>;
  searchMessages?(conversation: string, query: string, before?: string): Promise<ConversationSearchPage>;
  readAttachment?: ReadAttachment;
  readAttachmentRange?: ReadAttachmentRange;
  attachmentUploads?: AttachmentUploads;
  createClientMessageId(): string;
  queueText(conversation: string, clientMessageId: string, text: string): Promise<void>;
  queueTextReply?(conversation: string, clientMessageId: string, targetSequence: string, text: string): Promise<void>;
  queueTextEdit?(conversation: string, clientMessageId: string, target: MessageTarget, text: string): Promise<void>;
  queueRetraction?(conversation: string, clientMessageId: string, target: MessageTarget): Promise<void>;
  queueReaction?(conversation: string, clientMessageId: string, target: MessageTarget, emoji: MessageReactionEmoji, remove: boolean): Promise<void>;
  queueForward?(conversation: string, clientMessageId: string, source: ForwardSource, options: ForwardOptions): Promise<void>;
  getDeliveryState(clientMessageId: string): Promise<DeliveryState | null>;
  pollUpdates?(): Promise<void>;
  markRead(conversation: string, maxSequence: string): Promise<void>;
  setDialogPinned?(conversation: string, pinned: boolean): Promise<void>;
  setDialogUnread?(conversation: string, unread: boolean): Promise<void>;
  setTyping?(conversation: string, active: boolean): Promise<void>;
  subscribeTyping?(listener: (event: PrivateTypingEvent) => void): () => void;
  subscribeIncoming?(listener: (notice: IncomingMessageNotice) => void): () => void;
  subscribeChanges(listener: (event?: GroupInvalidation) => void): () => void;
}
