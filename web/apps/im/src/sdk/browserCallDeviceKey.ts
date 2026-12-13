import type { BrowserDeviceSigner } from '../auth/identityHost';
import type { ConfirmedImScope } from '../session/scope';
import { callDeviceKeySigningInput, MAX_BROWSER_CALL_PROOF_SECONDS, parseCallKeyRevision, type CallDeviceKeyProof,
  type CallDeviceKeyStatement } from './browserCallDeviceKeyProof';
import { openCallHpke, sealCallHpke, type CallHpkeBytes } from './browserCallHpke';

const DATABASE = 'mp-im-browser-call-device-v1';
const STORE = 'keys';
const KEY_BYTES = 32;
const IV_BYTES = 12;

/** A session-bound X25519 device key for a call cipher. */
export interface BrowserCallDeviceKey {
  readonly publicKey: Uint8Array<ArrayBuffer>;
  deriveBits(peerPublicKey: Uint8Array<ArrayBuffer>): Promise<ArrayBuffer>;
  prove(revision: string, expiresAt: string): Promise<CallDeviceKeyProof>;
  sealTo(recipient: CallHpkeBytes, plaintext: CallHpkeBytes, info: CallHpkeBytes, associatedData: CallHpkeBytes): Promise<CallHpkeBytes>;
  openFrom(sender: CallHpkeBytes, ciphertext: CallHpkeBytes, info: CallHpkeBytes, associatedData: CallHpkeBytes): Promise<CallHpkeBytes>;
}

/** Loads the current key or the precise key indicated by an authenticated statement. */
export type LoadBrowserCallDeviceKey = ((publicKey?: CallHpkeBytes) => Promise<BrowserCallDeviceKey>) & {
  readonly rotation?: {
    /** Serializes directory writes for the same device across browser tabs. */
    serialize<T>(publish: () => Promise<T>): Promise<T>;
    /** Persists a candidate before publication and preserves the preceding live key. */
    stage(current: CallDeviceKeyStatement | null): Promise<BrowserCallDeviceKey>;
    /** Records the signed validity before a publication can become visible to peers. */
    retain(proof: CallDeviceKeyProof): Promise<void>;
  };
};

interface WrappedCallDeviceKey {
  readonly publicKey: ArrayBuffer;
  readonly wrappingKey: CryptoKey;
  readonly iv: Uint8Array<ArrayBuffer>;
  readonly wrapped: ArrayBuffer;
}

interface RetainedCallDeviceKey { readonly key: WrappedCallDeviceKey; readonly expiresAt: string }

interface StoredCallDeviceKey extends WrappedCallDeviceKey {
  readonly retainUntil?: string;
  readonly previous?: readonly RetainedCallDeviceKey[];
}

/** Provides lazy access to the current session's persisted call key. */
export function bindBrowserCallDeviceKey(
  scope: ConfirmedImScope,
  deviceKeyRef: string,
  lifetime: AbortSignal,
  sign: BrowserDeviceSigner['sign'],
): LoadBrowserCallDeviceKey {
  const owner = { appId: scope.appId, userId: scope.userId, deviceRef: scope.deviceRef, deviceKeyRef };
  const keyId = JSON.stringify([owner.appId, owner.userId, owner.deviceRef, owner.deviceKeyRef]);
  let pairs = new WeakMap<BrowserCallDeviceKey, CryptoKeyPair>();
  lifetime.addEventListener('abort', () => { pairs = new WeakMap(); }, { once: true });

  /** Loads and prunes one device's record while holding its local storage lock. */
  async function withStoredKey<T>(action: (database: IDBDatabase, record?: StoredCallDeviceKey) => Promise<T>): Promise<T> {
    lifetime.throwIfAborted();
    if (!navigator.locks || !globalThis.indexedDB || !globalThis.crypto?.subtle) {
      throw new Error('This browser cannot persist call device keys');
    }
    return navigator.locks.request(`${DATABASE}:${keyId}`, { signal: lifetime }, async () => {
      const database = await openCallKeyDatabase();
      try {
        lifetime.throwIfAborted();
        let record = await readCallKey(database, keyId);
        lifetime.throwIfAborted();
        if (record !== undefined) {
          validateCallKey(record);
          if (record.retainUntil !== undefined) parseCallKeyRevision(record.retainUntil);
          if (record.previous !== undefined) {
            if (!Array.isArray(record.previous)) throw invalidStoredKey();
            const now = nowSeconds();
            const previous = record.previous.filter(({ expiresAt }) => parseCallKeyRevision(expiresAt) > now);
            if (previous.length !== record.previous.length) {
              record = { ...record, previous };
              await saveCallKey(database, keyId, record);
            }
          }
        }
        lifetime.throwIfAborted();
        return await action(database, record);
      } finally { database.close(); }
    });
  }

  /** Builds a session-bound handle that invalidates retained keys at their signed expiration. */
  async function openKey(record: WrappedCallDeviceKey, expiresAt?: string): Promise<BrowserCallDeviceKey> {
    validateCallKey(record);
    const privateKey = await crypto.subtle.unwrapKey(
      'pkcs8', record.wrapped, record.wrappingKey, wrappingAlgorithm(keyId, record.publicKey, record.iv),
      'X25519', false, ['deriveBits'],
    );
    const publicBytes = record.publicKey;
    const publicKey = await crypto.subtle.importKey('raw', publicBytes, 'X25519', true, []);
    const expiry = expiresAt === undefined ? undefined : parseCallKeyRevision(expiresAt);
    /** Rechecks authorization before accessing or returning private key operations. */
    function requireLive(): void {
      lifetime.throwIfAborted();
      if (expiry !== undefined && expiry <= nowSeconds()) throw new Error('The retained call key has expired');
    }

    const handle: BrowserCallDeviceKey = {
      get publicKey() { return new Uint8Array(publicBytes.slice(0)); },
      /** Signs only the active key with the registered device's Ed25519 signer. */
      async prove(revision, expiresAt) {
        requireLive();
        if (expiry !== undefined) throw new Error('The retained call key cannot publish a new proof');
        const statement = { owner: { ...owner }, revision, expiresAt, publicKey: handle.publicKey };
        const signature = await sign(callDeviceKeySigningInput(statement));
        requireLive();
        if (signature.length !== 64) throw new Error('Invalid call device key proof signature');
        return { ...statement, signature: new Uint8Array(signature) };
      },
      /** Derives one secret without exporting the local key. */
      async deriveBits(peerPublicKey) {
        requireLive();
        if (peerPublicKey.byteLength !== KEY_BYTES) throw new Error('Invalid call device public key');
        const remote = await crypto.subtle.importKey('raw', peerPublicKey, 'X25519', false, []);
        requireLive();
        const bits = await crypto.subtle.deriveBits({ name: 'X25519', public: remote }, pairs.get(handle)!.privateKey, KEY_BYTES * 8);
        try { requireLive(); return bits; }
        catch (error) { new Uint8Array(bits).fill(0); throw error; }
      },
      /** Seals one message with a session-bound device key. */
      async sealTo(recipient, plaintext, info, associatedData) {
        requireLive();
        const ciphertext = await sealCallHpke(pairs.get(handle)!, recipient, plaintext, info, associatedData);
        requireLive();
        return ciphertext;
      },
      /** Opens an authenticated message if the exact version is still available. */
      async openFrom(sender, ciphertext, info, associatedData) {
        requireLive();
        const plaintext = await openCallHpke(pairs.get(handle)!, sender, ciphertext, info, associatedData);
        try { requireLive(); return plaintext; }
        catch (error) { plaintext.fill(0); throw error; }
      },
    };
    requireLive();
    pairs.set(handle, { privateKey, publicKey });
    return handle;
  }

  /** Reads an exact public key or initializes this device's current record. */
  async function load(publicKey?: CallHpkeBytes): Promise<BrowserCallDeviceKey> {
    const expected = publicKey?.slice();
    return withStoredKey(async (database, record) => {
      if (expected) {
        if (record && samePublicKey(record.publicKey, expected)) return openKey(record);
        const previous = record?.previous?.find(({ key }) => samePublicKey(key.publicKey, expected));
        if (!previous) throw new Error('This browser does not hold the requested call key');
        return openKey(previous.key, previous.expiresAt);
      }
      if (record) return openKey(record);
      const created = await wrapCallKey(keyId);
      const handle = await openKey(created);
      await saveCallKey(database, keyId, created);
      lifetime.throwIfAborted();
      return handle;
    });
  }

  return Object.assign(load, { rotation: {
    async serialize<T>(publish: () => Promise<T>): Promise<T> {
      lifetime.throwIfAborted();
      if (!navigator.locks) throw new Error('This browser cannot serialize call key publication');
      return navigator.locks.request(`${DATABASE}:publish:${keyId}`, { signal: lifetime }, async () => {
        lifetime.throwIfAborted();
        return publish();
      });
    },
    async stage(current: CallDeviceKeyStatement | null): Promise<BrowserCallDeviceKey> {
      return withStoredKey(async (database, record) => {
        if (!record) throw new Error('The call device key must be initialized before it can rotate');
        if (current && (current.owner.appId !== owner.appId || current.owner.userId !== owner.userId
          || current.owner.deviceRef !== owner.deviceRef || current.owner.deviceKeyRef !== owner.deviceKeyRef)) {
          throw new Error('The published key belongs to a different call device');
        }
        const previous = [...(record.previous ?? [])];
        if (current && !samePublicKey(record.publicKey, current.publicKey)) {
          // Another tab or a lost request may have already saved the replacement before publishing it.
          const predecessor = previous.find(({ key }) => samePublicKey(key.publicKey, current.publicKey));
          if (!predecessor) throw new Error('The published call key does not belong to this browser');
          await openKey(predecessor.key, predecessor.expiresAt);
          return openKey(record);
        }
        if (!current && (record.retainUntil === undefined || parseCallKeyRevision(record.retainUntil) > nowSeconds())) {
          return openKey(record);
        }
        await openKey(record);
        if (current && parseCallKeyRevision(current.expiresAt) > nowSeconds()) {
          const { publicKey, wrappingKey, iv, wrapped } = record;
          const publishedExpiry = parseCallKeyRevision(current.expiresAt);
          // Older installations may have published several proofs without recording their latest expiration.
          const retained = record.retainUntil === undefined ? nowSeconds() + MAX_BROWSER_CALL_PROOF_SECONDS
            : parseCallKeyRevision(record.retainUntil);
          const expiresAt = (retained > publishedExpiry ? retained : publishedExpiry).toString();
          previous.push({ key: { publicKey, wrappingKey, iv, wrapped }, expiresAt });
        }
        const candidate = { ...await wrapCallKey(keyId), previous };
        const handle = await openKey(candidate);
        await saveCallKey(database, keyId, candidate);
        lifetime.throwIfAborted();
        return handle;
      });
    },
    async retain(proof: CallDeviceKeyProof): Promise<void> {
      await withStoredKey(async (database, record) => {
        const expiresAt = parseCallKeyRevision(proof.expiresAt);
        if (!record || !samePublicKey(record.publicKey, proof.publicKey) || expiresAt <= nowSeconds()) {
          throw new Error('The signed call key is no longer current');
        }
        if (record.retainUntil === undefined || parseCallKeyRevision(record.retainUntil) < expiresAt) {
          await saveCallKey(database, keyId, { ...record, retainUntil: proof.expiresAt });
        }
      });
    },
  } });
}

/** Uses the integer clock of the authenticated proof. */
function nowSeconds(): bigint { return BigInt(Math.floor(Date.now() / 1_000)); }

/** Compares a directory's verified public key bytes to a stored key. */
function samePublicKey(stored: ArrayBuffer, expected: CallHpkeBytes): boolean {
  return stored.byteLength === expected.byteLength && new Uint8Array(stored).every((byte, index) => byte === expected[index]);
}

/** Wraps the initial X25519 key inside Web Crypto so JS handles only the ciphertext and public bytes. */
async function wrapCallKey(keyId: string): Promise<WrappedCallDeviceKey> {
  const keyPair = await crypto.subtle.generateKey('X25519', true, ['deriveBits']);
  if (!('privateKey' in keyPair)) throw new Error('The browser did not generate an X25519 key pair');
  const wrappingKey = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 256 }, false, ['wrapKey', 'unwrapKey']);
  const iv = crypto.getRandomValues(new Uint8Array(IV_BYTES));
  const publicKey = await crypto.subtle.exportKey('raw', keyPair.publicKey);
  const wrapped = await crypto.subtle.wrapKey('pkcs8', keyPair.privateKey, wrappingKey, wrappingAlgorithm(keyId, publicKey, iv));
  return { publicKey, wrappingKey, iv, wrapped };
}

/** Binds the wrapped secret to its database version, account, device and advertised public key. */
function wrappingAlgorithm(keyId: string, publicKey: ArrayBuffer, iv: Uint8Array<ArrayBuffer>): AesGcmParams {
  const identity = new TextEncoder().encode(JSON.stringify([DATABASE, keyId]));
  const additionalData = new Uint8Array(identity.length + KEY_BYTES);
  additionalData.set(identity);
  additionalData.set(new Uint8Array(publicKey), identity.length);
  return { name: 'AES-GCM', iv, additionalData };
}

/** Rejects unsupported or damaged material without replacing the registered public key. */
function validateCallKey(key: WrappedCallDeviceKey): void {
  if (!(key?.publicKey instanceof ArrayBuffer) || key.publicKey.byteLength !== KEY_BYTES
    || !(key.iv instanceof Uint8Array) || key.iv.byteLength !== IV_BYTES
    || !(key.wrapped instanceof ArrayBuffer) || key.wrapped.byteLength <= 16 || key.wrapped.byteLength > 128
    || !(key.wrappingKey instanceof CryptoKey) || key.wrappingKey.type !== 'secret' || key.wrappingKey.extractable
    || key.wrappingKey.algorithm.name !== 'AES-GCM' || (key.wrappingKey.algorithm as AesKeyAlgorithm).length !== 256
    || !key.wrappingKey.usages.includes('unwrapKey')) {
    throw invalidStoredKey();
  }
}

/** Reports an unusable record without generating a replacement. */
function invalidStoredKey(): Error { return new Error('Stored browser call device key is invalid'); }

/** Opens the call store separately from the Auth signing and transport keys. */
function openCallKeyDatabase(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    let blocked = false;
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(STORE);
    request.onsuccess = () => {
      if (blocked) request.result.close();
      else resolve(request.result);
    };
    request.onerror = () => reject(new Error('Call device key storage could not be opened', { cause: request.error }));
    request.onblocked = () => {
      blocked = true;
      reject(new Error('Call device key storage is blocked by another tab'));
    };
  });
}

/** Reads one scope's encrypted record, with undefined reserved for a missing record. */
function readCallKey(database: IDBDatabase, keyId: string): Promise<StoredCallDeviceKey | undefined> {
  return new Promise((resolve, reject) => {
    const transaction = database.transaction(STORE, 'readonly');
    const request = transaction.objectStore(STORE).get(keyId);
    transaction.oncomplete = () => resolve(request.result);
    transaction.onabort = () => reject(new Error('Call device key storage could not be read', { cause: transaction.error }));
  });
}

/** Commits the active key and live history together under the storage lock. */
function saveCallKey(database: IDBDatabase, keyId: string, record: StoredCallDeviceKey): Promise<void> {
  return new Promise((resolve, reject) => {
    const transaction = database.transaction(STORE, 'readwrite');
    transaction.objectStore(STORE).put(record, keyId);
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(new Error('Call device key could not be persisted', { cause: transaction.error }));
  });
}
