/** Registered call device in a specific application and account. */
export interface Wire2RegisteredCallDevice {
  appId: string;
  accountId: string;
  deviceId: string;
  deviceName: string;
  relayOnly: boolean;
}

/** A short-lived relay-only endpoint registered by the original authenticated device. */
export interface Wire2RelayCallEndpoint {
  readonly endpointId: string;
  readonly expiresAt: string;
  unregister(): Promise<boolean>;
  free(): void;
}

/** A signed public key for the current device with lossless revision and Unix-second expiry. */
export interface Wire2CallKeyPublication {
  deviceKeyRef: string;
  revision: string;
  expiresAt: string;
  publicKey: Uint8Array<ArrayBuffer>;
  signature: Uint8Array<ArrayBuffer>;
}

/** Call key and Auth signing identity returned by the authenticated Wire2 directory. */
export interface Wire2CallDeviceKey extends Wire2CallKeyPublication {
  appId: string;
  accountId: string;
  deviceId: string;
  signingPublicKey: Uint8Array<ArrayBuffer>;
}

/** Exact accepted version and whether its publication was a replay. */
export interface Wire2CallKeyReceipt {
  revision: string;
  replayed: boolean;
}
