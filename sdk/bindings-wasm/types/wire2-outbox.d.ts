/** Durable delivery status for one client message ID. Wire2 positions stay decimal strings. */
export type Wire2OutboxStatus =
  | { state: "queued" }
  | { state: "sent"; convSeq: string; randomId: string; pts: string }
  | { state: "rejected"; code: number };

/** A verified file reference ready for the durable Wire2 outbox. */
export interface Wire2UploadedAttachment {
  fileId: string;
  kind: 'photo' | 'video' | 'audio' | 'file';
}

/** Short-lived signed staging permission supplied to the configured browser PUT function. */
export interface Wire2AttachmentPutGrant {
  fileId: string;
  url: string;
  method: string;
  expiresAt: number;
  headers: Record<string, string>;
}

/** Scoped signed permission and the original file range to PUT. */
export interface Wire2AttachmentMultipartPutGrant {
  fileId: string;
  url: string;
  expiresAt: number;
  partNumber: number;
  offset: number;
  length: number;
}

/** Retains acknowledged parts for a retry of the same attachment draft. */
export interface Wire2AttachmentMultipartCheckpoint {
  fileId: string;
  uploadId: string;
  etags: string[];
}

/** Supplies browser storage I/O and saves accepted progress in the current workspace. */
export interface Wire2AttachmentMultipartOptions {
  resume?: Wire2AttachmentMultipartCheckpoint;
  put(grant: Wire2AttachmentMultipartPutGrant): Promise<string>;
  onCheckpoint(checkpoint: Wire2AttachmentMultipartCheckpoint): void;
}
