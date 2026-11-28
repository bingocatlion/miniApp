/** Durable delivery status for one client message ID. Wire2 positions stay decimal strings. */
export type Wire2OutboxStatus =
  | { state: "queued" }
  | { state: "sent"; convSeq: string; randomId: string; pts: string }
  | { state: "rejected"; code: number };
