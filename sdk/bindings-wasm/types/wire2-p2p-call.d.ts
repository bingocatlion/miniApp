/** Indicates where the gateway accepted the signal for the selected device. */
export type Wire2P2pCallDelivery = 'relay' | 'mailbox';

/** One call on the original authenticated Wire2 connection. */
export interface Wire2P2pCall {
  invite(encryptedOffer: Uint8Array): Promise<Wire2P2pCallDelivery>;
  answer(encryptedAnswer: Uint8Array): Promise<void>;
  sendIce(encryptedCandidate: Uint8Array): Promise<Wire2P2pCallDelivery>;
  reject(): Promise<void>;
  hangup(): Promise<void>;
  free(): void;
}
