import type { ConfirmedImScope } from '../session/scope';

const DOMAIN = new TextEncoder().encode('mp-im:call-device-key:v1\0');
const MAX_I64 = 9_223_372_036_854_775_807n;
const PUBLIC_KEY_BYTES = 32;
const SIGNATURE_BYTES = 64;
const AUTH_DEVICE_REF = /^mp_dk_[0-7][0-9A-HJKMNP-TV-Z]{25}$/;

/** Covers the 60-second Wire2 mailbox lifetime and five seconds of submission allowance. */
export const MIN_CALL_SIGNAL_KEY_SECONDS = 65n;
/** Maximum lifetime of a call device proof published by the standalone browser. */
export const MAX_BROWSER_CALL_PROOF_SECONDS = 600n;

/** The Wire2 coordinates and their corresponding Auth device signing identity. */
export interface CallDeviceKeyOwner extends ConfirmedImScope {
  readonly deviceKeyRef: string;
}

/** The exact key, revision and validity covered by a device proof. */
export interface CallDeviceKeyStatement {
  readonly owner: CallDeviceKeyOwner;
  readonly revision: string;
  readonly expiresAt: string;
  readonly publicKey: Uint8Array<ArrayBuffer>;
}

/** The device's Ed25519 proof for one call encryption key. */
export interface CallDeviceKeyProof extends CallDeviceKeyStatement {
  readonly signature: Uint8Array<ArrayBuffer>;
}

/** Publishes the local proof and reads a verified peer key through the admitted Wire2 connection. */
export interface BrowserCallKeyDirectory {
  publish(proof: CallDeviceKeyProof): Promise<{ revision: string; replayed: boolean }>;
  get(accountId: string, deviceId: string, revision?: string): Promise<CallDeviceKeyStatement | null>;
  /** Reads this device's last publication number, even after its proof expires. */
  ownRevision?(): Promise<string>;
  /** Reads the expiration of the current Auth device session. */
  authorizationExpiresAt?(): Promise<string>;
}

/** Parses the device's publication sequence, including zero before its first publication. */
export function parseCallKeyRevision(value: string): bigint {
  return parseCoordinate(value, 0n);
}

/** Encodes the protocol's canonical input for the registered device signer. */
export function callDeviceKeySigningInput(statement: CallDeviceKeyStatement): Uint8Array<ArrayBuffer> {
  const { owner, revision, expiresAt, publicKey } = statement;
  if (!owner.deviceRef.startsWith('dev_') || !AUTH_DEVICE_REF.test(owner.deviceKeyRef)
    || publicKey.length !== PUBLIC_KEY_BYTES) throw new Error('Invalid call device key statement');
  const integers = [
    parseCoordinate(owner.appId, 0n),
    parseCoordinate(owner.userId, 1n),
    parseCoordinate(owner.deviceRef.slice(4), 1n),
    parseCoordinate(revision, 1n),
    parseCoordinate(expiresAt, 1n),
  ];
  const device = new TextEncoder().encode(owner.deviceKeyRef);
  const input = new Uint8Array(DOMAIN.length + integers.length * 8 + device.length + PUBLIC_KEY_BYTES);
  input.set(DOMAIN);
  const view = new DataView(input.buffer);
  integers.forEach((value, index) => view.setBigInt64(DOMAIN.length + index * 8, value, false));
  const deviceOffset = DOMAIN.length + integers.length * 8;
  input.set(device, deviceOffset);
  input.set(publicKey, deviceOffset + device.length);
  return input;
}

/** Verifies a peer key against device coordinates and a signing key already authenticated by Auth. */
export async function verifyCallDeviceKeyProof(
  proof: CallDeviceKeyProof,
  owner: CallDeviceKeyOwner,
  signingPublicKey: Uint8Array<ArrayBuffer>,
  nowSeconds: bigint,
): Promise<CallDeviceKeyStatement> {
  const statement = {
    owner: { ...proof.owner },
    revision: proof.revision,
    expiresAt: proof.expiresAt,
    publicKey: proof.publicKey.slice(),
  };
  if (statement.owner.appId !== owner.appId || statement.owner.userId !== owner.userId
    || statement.owner.deviceRef !== owner.deviceRef || statement.owner.deviceKeyRef !== owner.deviceKeyRef
    || nowSeconds < 0n || parseCoordinate(statement.expiresAt, 1n) <= nowSeconds
    || proof.signature.length !== SIGNATURE_BYTES || signingPublicKey.length !== PUBLIC_KEY_BYTES) {
    throw new Error('Call device key proof is unavailable for this device');
  }
  const input = callDeviceKeySigningInput(statement);
  const signature = proof.signature.slice();
  const signer = await crypto.subtle.importKey('raw', signingPublicKey, 'Ed25519', false, ['verify']);
  if (!await crypto.subtle.verify('Ed25519', signer, signature, input)) {
    throw new Error('Call device key signature is invalid');
  }
  return statement;
}

/** Limits canonical decimal fields to their corresponding nonnegative Wire2 integers. */
function parseCoordinate(value: string, minimum: bigint): bigint {
  if (typeof value !== 'string' || !/^(0|[1-9]\d{0,18})$/.test(value)) {
    throw new Error('Invalid call device key coordinate');
  }
  const parsed = BigInt(value);
  if (parsed < minimum || parsed > MAX_I64) throw new Error('Invalid call device key coordinate');
  return parsed;
}
