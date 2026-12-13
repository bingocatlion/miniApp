export interface Wire2HistoryQuery {
  before?: string;
  after?: string;
  around?: string;
  limit: number;
}

export interface Wire2MessageRef {
  conversation: string;
  authorUserId: string;
  randomId: string;
}

/** Receives the exact group ID or a definitive gateway rejection for the supplied operation. */
export type Wire2GroupCreationResult =
  | { state: 'created'; groupId: string }
  | { state: 'rejected'; code: number };

/** A current group identity scoped to one authenticated instance. */
export interface Wire2BasicGroupIdentity {
  appId: string;
  callerId: string;
  groupId: string;
  title: string;
}

/** A current group roster scoped to one authenticated instance. */
export interface Wire2BasicGroupRoster extends Wire2BasicGroupIdentity {
  about: string;
  infoRevision: string;
  memberRevision: string;
  selfRole: 'creator' | 'admin' | 'member';
  canInvite: boolean;
  canRemove: boolean;
  canEditInfo: boolean;
  members: Array<{ userId: string; role: Wire2BasicGroupRoster['selfRole'] }>;
}

export type Wire2GroupInfoField = 'title' | 'about';

export type Wire2GroupMembershipAction = 'invite' | 'remove' | 'promote' | 'demote';
export type Wire2GroupMembershipResult =
  | { state: 'completed'; groupId: string; changed: boolean; memberRevision: string }
  | { state: 'rejected'; code: number };

/** Exact source coordinates and privacy options for a queued forward. */
export interface Wire2ForwardRequest {
  conversation: string;
  authorId: string;
  randomId: string;
  sequence: string;
  dropAuthor?: boolean;
  dropCaption?: boolean;
}

/** Complete committed coordinates for an authored message mutation. */
export interface Wire2MessageTarget {
  authorId: string;
  randomId: string;
  sequence: string;
}

export type Wire2TextEditTarget = Wire2MessageTarget;

export interface Wire2HistoryMessage {
  ref: Wire2MessageRef;
  convSeq: string;
  policy: "plain";
  sender: { userId: string; deviceId: string; kind: "human" | "bot" | "system" };
  out: boolean;
  timestampMs: number;
  receivedAtMs: number;
  order: string;
  content: Record<string, unknown>;
  edited: boolean;
  retracted?: boolean;
  editRevision?: number;
  editAsOf?: string;
  reactions: Array<{ emoji: string; count: number; mine: boolean; userIds: string[] }>;
  reactionAsOf?: string;
  replyCount?: number;
  replyTo?: Wire2MessageRef;
  replyQuote?: { text: string; offset: number };
  forwardOrigin?: { authorName: string; authorUserId: string | null; timestampMs: number | null };
  flags: Record<string, boolean>;
}

export interface Wire2HistoryPage {
  messages: Wire2HistoryMessage[];
  topConvSeq: string;
  e2eeFromConvSeq: string;
}

/** A page of conversation matches with an exclusive continuation even for an empty scan. */
export interface Wire2MessageSearchPage {
  messages: Wire2HistoryMessage[];
  nextBefore: string | null;
}

/** Result of an online Wire2 read. PTS stays a decimal string at every wire width. */
export interface Wire2ReadReceipt {
  pts: string;
  ptsCount: 0 | 1;
}
