/** A signal delivered to this exact device over its authenticated Wire2 connection. */
export interface Wire2P2pOnlineSignal {
  kind: 'signal';
  callId: string;
  appId: string;
  senderAccountId: string;
  senderDeviceId: string;
  targetAccountId: string;
  targetDeviceId: string;
  signalType: 'offer' | 'answer' | 'ice' | 'renegotiate' | 'control' | 'hangup';
  encryptedSignal: Uint8Array;
  createdAt: string;
}

export interface Wire2P2pTerminalNotice {
  kind: 'terminal';
  callId: string;
  state: 'rejected' | 'ended';
}

export type Wire2P2pCallEvent = Wire2P2pOnlineSignal | Wire2P2pTerminalNotice;

/** Receive future call events until this subscription or its authenticated link is closed. */
export interface Wire2P2pCallEvents {
  recv(): Promise<Wire2P2pCallEvent>;
  close(): void;
  free(): void;
}
