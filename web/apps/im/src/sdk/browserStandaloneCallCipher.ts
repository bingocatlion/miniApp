import type { BrowserCallCipherFactory } from './browserRelayCall';
import { MAX_BROWSER_CALL_PROOF_SECONDS, MIN_CALL_SIGNAL_KEY_SECONDS, parseCallKeyRevision,
  type CallDeviceKeyStatement } from './browserCallDeviceKeyProof';
import { createPublishedDeviceCallCipher } from './browserCallSignalCipher';

const RENEW_AHEAD_SECONDS = 120n;
const RETRY_AFTER_SECONDS = 15n;

/** Provides call encryption for the independently hosted client. */
export const createStandaloneBrowserCallCipher: BrowserCallCipherFactory = (scope, lifetime, loadDeviceKey, directory) => {
  const deviceId = /^dev_([1-9]\d{0,18})$/.exec(scope.deviceRef)?.[1];
  if (!deviceId || !directory?.ownRevision || !directory.authorizationExpiresAt) return undefined;
  const localDeviceId = deviceId;
  const keys = directory;
  const rotation = loadDeviceKey.rotation;
  const readRevision = directory.ownRevision.bind(directory);
  const readAuthorizationExpiry = directory.authorizationExpiresAt.bind(directory);
  const cipher = createPublishedDeviceCallCipher(scope, lifetime, loadDeviceKey, keys);
  if (!cipher) return undefined;
  let readyUntil = 0n;
  let preparing: Promise<void> | undefined;

  /** Checks that the key read back from the directory still belongs to the local browser. */
  function matches(statement: CallDeviceKeyStatement, localKey: Uint8Array): boolean {
    const { owner, publicKey } = statement;
    return owner.appId === scope.appId && owner.userId === scope.userId && owner.deviceRef === scope.deviceRef
      && publicKey.length === localKey.length && publicKey.every((byte, index) => byte === localKey[index]);
  }

  /** Uses a fresh signed registration or publishes the next durable revision once. */
  async function publishOrReuse(): Promise<void> {
    const active = await loadDeviceKey();
    lifetime.throwIfAborted();
    const current = await keys.get(scope.userId, localDeviceId);
    lifetime.throwIfAborted();
    const activeExpiry = current && matches(current, active.publicKey) ? BigInt(current.expiresAt) : null;
    if (activeExpiry !== null && activeExpiry > secondsNow() + RENEW_AHEAD_SECONDS) {
      readyUntil = activeExpiry - RENEW_AHEAD_SECONDS;
      return;
    }
    if (current && activeExpiry === null && !rotation) {
      throw new Error('The registered call key differs from this browser key');
    }
    const [lastRevision, authExpiration] = await Promise.all([readRevision(), readAuthorizationExpiry()]);
    lifetime.throwIfAborted();
    const revision = parseCallKeyRevision((parseCallKeyRevision(lastRevision) + 1n).toString());
    const now = secondsNow();
    const authSeconds = Math.floor(Date.parse(authExpiration) / 1_000);
    if (!Number.isFinite(authSeconds) || BigInt(authSeconds) <= now + MIN_CALL_SIGNAL_KEY_SECONDS) {
      throw new Error('Call device authorization expires before offline delivery can finish');
    }
    const expiresAt = min(now + MAX_BROWSER_CALL_PROOF_SECONDS, BigInt(authSeconds));
    if (activeExpiry !== null && activeExpiry >= expiresAt) {
      // A proof already reaches this authorization's limit. Retry once Auth can extend it.
      readyUntil = min(activeExpiry - MIN_CALL_SIGNAL_KEY_SECONDS, now + RETRY_AFTER_SECONDS);
      return;
    }
    const local = rotation ? await rotation.stage(current) : active;
    lifetime.throwIfAborted();
    const publicKey = local.publicKey;
    const proof = await local.prove(revision.toString(), expiresAt.toString());
    await rotation?.retain(proof);
    lifetime.throwIfAborted();
    let confirmedExpiry = expiresAt;
    try {
      const receipt = await keys.publish(proof);
      if (receipt.revision !== proof.revision) throw new Error('The call key receipt has a different revision');
    } catch (error) {
      lifetime.throwIfAborted();
      const confirmed = await keys.get(scope.userId, localDeviceId);
      if (!confirmed || !matches(confirmed, publicKey) || parseCallKeyRevision(confirmed.revision) < revision
        || BigInt(confirmed.expiresAt) <= secondsNow() + MIN_CALL_SIGNAL_KEY_SECONDS) throw error;
      confirmedExpiry = BigInt(confirmed.expiresAt);
    }
    lifetime.throwIfAborted();
    const confirmedAt = secondsNow();
    const usableUntil = confirmedExpiry - MIN_CALL_SIGNAL_KEY_SECONDS;
    if (usableUntil <= confirmedAt) throw new Error('The confirmed call key expires before offline delivery can finish');
    const renewAt = confirmedExpiry - RENEW_AHEAD_SECONDS;
    const nextAttempt = confirmedAt + RETRY_AFTER_SECONDS;
    readyUntil = min(usableUntil, renewAt > nextAttempt ? renewAt : nextAttempt);
  }

  /** Coalesces registrations and retains a confirmed proof until its next renewal window. */
  async function prepare(): Promise<void> {
    lifetime.throwIfAborted();
    if (secondsNow() < readyUntil) return;
    preparing ??= (rotation ? rotation.serialize(publishOrReuse) : publishOrReuse())
      .finally(() => { preparing = undefined; });
    await preparing;
    lifetime.throwIfAborted();
  }

  return { ...cipher, prepare, async seal(payload, route) {
    await prepare();
    return cipher.seal(payload, route);
  } };
};

/** Uses the same integer epoch units as the signed Wire2 statement. */
function secondsNow(): bigint { return BigInt(Math.floor(Date.now() / 1_000)); }

/** Limits a proof lifetime without converting a Wire2 position to a JavaScript number. */
function min(left: bigint, right: bigint): bigint { return left < right ? left : right; }
