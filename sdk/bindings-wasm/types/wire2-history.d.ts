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
  reactions: Array<{ emoji: string; count: number; mine: boolean; userIds: string[] }>;
  replyCount?: number;
  replyTo?: Wire2MessageRef;
  replyQuote?: { text: string; offset: number };
  flags: Record<string, boolean>;
}

export interface Wire2HistoryPage {
  messages: Wire2HistoryMessage[];
  topConvSeq: string;
  e2eeFromConvSeq: string;
}

/** Result of an online Wire2 read. PTS stays a decimal string at every wire width. */
export interface Wire2ReadReceipt {
  pts: string;
  ptsCount: 0 | 1;
}
