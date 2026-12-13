import type { Wire2P2pCallEvent } from './wire2-p2p-call-events.js';

/** An opaque offline envelope addressed to the current Wire2 device. */
export interface Wire2P2pMailboxItem {
  itemId: string;
  appId: string;
  senderAccountId: string;
  senderDeviceId: string;
  targetAccountId: string;
  targetDeviceId: string;
  payloadType: number;
  encryptedPayload: Uint8Array;
  encryptedFileRefs: readonly string[];
  createdAt: string;
  expiresAt: string;
  traceId: string;
}

export interface Wire2P2pMailboxReceipt {
  deletedItemIds: readonly string[];
  missingItemIds: readonly string[];
}

/** A batch stays pending until the application acknowledges processed IDs. */
export interface Wire2P2pMailboxBatch {
  readonly items: readonly Wire2P2pMailboxItem[];
  readCallEvent(itemId: string): Promise<Wire2P2pCallEvent | null>;
  acknowledge(processedItemIds: readonly string[]): Promise<Wire2P2pMailboxReceipt>;
  free(): void;
}
