import type { BrowserCallCipher, BrowserCallCipherFactory } from './browserRelayCall';
import { MIN_CALL_SIGNAL_KEY_SECONDS, type CallDeviceKeyStatement } from './browserCallDeviceKeyProof';

type Route = Parameters<BrowserCallCipher['seal']>[1];
type Payload = Parameters<BrowserCallCipher['seal']>[0];
type Device = Route['sender'];
const VERSION = 1;
const HEADER_BYTES = 17;
const HPKE_OVERHEAD_BYTES = 48;
const MAX_REVISION = 9_223_372_036_854_775_807n;
const encoder = new TextEncoder();
const info = encoder.encode('mp-im:call-signal:v1');

/** Creates an authenticated call cipher using already published local and peer device keys. */
export const createPublishedDeviceCallCipher: BrowserCallCipherFactory = (scope, lifetime, loadDeviceKey, directory) => {
  if (!directory) return undefined;
  const keys = directory;

  /** Resolves both advertised revisions and loads the local key matching its verified proof. */
  async function keyPair(route: Route, own: Device, revisions?: [string, string]) {
    lifetime.throwIfAborted();
    if (route.sender.appId !== scope.appId || route.recipient.appId !== scope.appId
      || own.accountId !== scope.userId || `dev_${own.deviceId}` !== scope.deviceRef) {
      throw new Error('The call signal belongs to a different device');
    }
    const [sender, recipient] = await Promise.all([
      keys.get(route.sender.accountId, route.sender.deviceId, revisions?.[0]),
      keys.get(route.recipient.accountId, route.recipient.deviceId, revisions?.[1]),
    ]);
    lifetime.throwIfAborted();
    if (!sender || !recipient
      || !isAdvertisedDevice(sender, route.sender) || !isAdvertisedDevice(recipient, route.recipient)
      || (revisions && (sender.revision !== revisions[0] || recipient.revision !== revisions[1]))) {
      throw new Error('A verified call device key is unavailable');
    }
    const advertised = own === route.sender ? sender : recipient;
    const local = await loadDeviceKey(advertised.publicKey);
    lifetime.throwIfAborted();
    const localPublicKey = local.publicKey;
    if (advertised.publicKey.length !== localPublicKey.length
      || !advertised.publicKey.every((byte, index) => byte === localPublicKey[index])) {
      throw new Error('A verified call device key is unavailable');
    }
    return { local, sender, recipient };
  }

  return {
    async seal(payload, route) {
      const context = snapshotRoute(route);
      const { kind } = payload;
      const plaintext = encoder.encode(JSON.stringify(payload));
      try {
        const { local, sender, recipient } = await keyPair(context, context.sender);
        const minimumExpiry = BigInt(Math.floor(Date.now() / 1_000)) + MIN_CALL_SIGNAL_KEY_SECONDS;
        if (BigInt(sender.expiresAt) <= minimumExpiry || BigInt(recipient.expiresAt) <= minimumExpiry) {
          throw new Error('A call device key expires before offline delivery can finish');
        }
        const revisions: [string, string] = [sender.revision, recipient.revision];
        const associatedData = callSignalContext(context, kind, revisions);
        const encrypted = await local.sealTo(recipient.publicKey, plaintext, info, associatedData);
        lifetime.throwIfAborted();
        const output = new Uint8Array(HEADER_BYTES + encrypted.byteLength);
        output[0] = VERSION;
        const header = new DataView(output.buffer);
        header.setBigUint64(1, BigInt(revisions[0]));
        header.setBigUint64(9, BigInt(revisions[1]));
        output.set(encrypted, HEADER_BYTES);
        return output;
      } finally { plaintext.fill(0); }
    },
    async open(bytes, route, kind) {
      lifetime.throwIfAborted();
      const context = snapshotRoute(route);
      if (bytes.byteLength < HEADER_BYTES + HPKE_OVERHEAD_BYTES || bytes[0] !== VERSION) {
        throw new Error('The call signal format is invalid');
      }
      const snapshot = bytes.slice();
      const header = new DataView(snapshot.buffer);
      const revisions: [string, string] = [header.getBigUint64(1).toString(), header.getBigUint64(9).toString()];
      const associatedData = callSignalContext(context, kind, revisions);
      const { local, sender, recipient } = await keyPair(context, context.recipient, revisions);
      const now = BigInt(Math.floor(Date.now() / 1_000));
      if (BigInt(sender.expiresAt) <= now || BigInt(recipient.expiresAt) <= now) throw new Error('A call device key has expired');
      const plaintext = await local.openFrom(sender.publicKey, snapshot.subarray(HEADER_BYTES), info, associatedData);
      try {
        lifetime.throwIfAborted();
        return readCallPayload(plaintext, kind);
      } finally { plaintext.fill(0); }
    },
  };
};

/** Keeps the route coordinates stable throughout asynchronous lookup and cryptography. */
function snapshotRoute(route: Route): Route {
  return { callId: route.callId, sender: { ...route.sender }, recipient: { ...route.recipient } };
}

/** Matches the key directory's statement to the exact device in the authenticated route. */
function isAdvertisedDevice(statement: CallDeviceKeyStatement, device: Device): boolean {
  const { owner } = statement;
  return owner.appId === device.appId && owner.userId === device.accountId && owner.deviceRef === `dev_${device.deviceId}`;
}

/** Authenticates the route, direction, kind and revisions without lossy account ID conversions. */
function callSignalContext(route: Route, kind: Payload['kind'], revisions: [string, string]): Uint8Array<ArrayBuffer> {
  if (revisions.some((revision) => !/^[1-9]\d{0,18}$/.test(revision) || BigInt(revision) > MAX_REVISION)) {
    throw new Error('The call key revision is invalid');
  }
  const coordinates = (device: Device) => [device.appId, device.accountId, device.deviceId];
  return encoder.encode(JSON.stringify([VERSION, route.callId, kind, coordinates(route.sender), coordinates(route.recipient), ...revisions]));
}

/** Checks the decrypted fields before passing them to browser media and signal handlers. */
function readCallPayload(plaintext: Uint8Array<ArrayBuffer>, kind: Payload['kind']): Payload {
  const value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(plaintext)) as Partial<Payload> | null;
  if (value?.kind === 'ice' && kind === 'ice') {
    const candidate = value.candidate;
    if (candidate && typeof candidate.candidate === 'string'
      && (candidate.sdpMid == null || typeof candidate.sdpMid === 'string')
      && (candidate.usernameFragment == null || typeof candidate.usernameFragment === 'string')
      && (candidate.sdpMLineIndex == null || (Number.isInteger(candidate.sdpMLineIndex)
        && candidate.sdpMLineIndex >= 0 && candidate.sdpMLineIndex <= 65535))) {
      return { kind: 'ice', candidate: { candidate: candidate.candidate, sdpMid: candidate.sdpMid,
        usernameFragment: candidate.usernameFragment, sdpMLineIndex: candidate.sdpMLineIndex } };
    }
  }
  if ((value?.kind === 'offer' || value?.kind === 'answer') && value.kind === kind && typeof value.sdp === 'string') {
    return { kind: value.kind, sdp: value.sdp };
  }
  throw new Error('The decrypted call signal is invalid');
}
