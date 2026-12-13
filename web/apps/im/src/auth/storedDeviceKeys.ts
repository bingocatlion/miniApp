import {
  createBrowserDeviceKeyMaterial,
  materializeBrowserDeviceKeys,
} from './browserDeviceKeys';
import type { BrowserDeviceKeys, BrowserDeviceKeyMaterial } from './browserDeviceKeys';

const DATABASE = 'mp-im-browser-device-v1';

/** Restores the browser's registered device identity across page reloads. */
export async function getOrCreateBrowserDeviceKeys(): Promise<BrowserDeviceKeys> {
  if (!navigator.locks || !globalThis.indexedDB) {
    throw new Error('This browser cannot coordinate persistent device keys across tabs');
  }
  return navigator.locks.request(DATABASE, async () => {
    const database = await openDeviceDatabase();
    try {
      const stored = await readMaterial(database);
      if (stored !== undefined) validateStoredMaterial(stored);
      const material = stored ?? await createBrowserDeviceKeyMaterial();
      if (!stored) await writeMaterial(database, material);
      return materializeBrowserDeviceKeys(material);
    } finally {
      database.close();
    }
  });
}

/** Refuses corrupted or exportable device keys rather than silently changing device identity. */
function validateStoredMaterial(material: BrowserDeviceKeyMaterial): void {
  const privateKey = material?.signingKeys?.privateKey;
  const publicKey = material?.signingKeys?.publicKey;
  if (material?.version !== 1 || typeof material.deviceId !== 'string' || !material.deviceId
    || !(material.noisePrivateKey instanceof Uint8Array) || material.noisePrivateKey.length !== 32
    || !(privateKey instanceof CryptoKey) || !(publicKey instanceof CryptoKey)
    || privateKey.extractable || privateKey.type !== 'private' || publicKey.type !== 'public'
    || privateKey.algorithm.name !== 'Ed25519' || publicKey.algorithm.name !== 'Ed25519'
    || !privateKey.usages.includes('sign') || !publicKey.usages.includes('verify')) {
    throw new Error('Stored browser device keys are invalid; device recovery is required');
  }
}

/** Opens only this version's device-key store and reports blocked upgrades. */
function openDeviceDatabase(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = indexedDB.open(DATABASE, 1);
    request.onupgradeneeded = () => request.result.createObjectStore('keys');
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(new Error('Device key storage could not be opened', { cause: request.error }));
    request.onblocked = () => reject(new Error('Device key storage is blocked by another tab'));
  });
}

/** Reads a structured-cloned CryptoKey pair without exporting its private key bytes. */
function readMaterial(database: IDBDatabase): Promise<BrowserDeviceKeyMaterial | undefined> {
  return new Promise((resolve, reject) => {
    const transaction = database.transaction('keys', 'readonly');
    const request = transaction.objectStore('keys').get('device');
    transaction.oncomplete = () => resolve(request.result);
    transaction.onabort = () => reject(new Error('Device key storage could not be read', { cause: transaction.error }));
  });
}

/** Waits for the durable write transaction before allowing device registration. */
function writeMaterial(database: IDBDatabase, material: BrowserDeviceKeyMaterial): Promise<void> {
  return new Promise((resolve, reject) => {
    const transaction = database.transaction('keys', 'readwrite');
    transaction.objectStore('keys').put(material, 'device');
    transaction.oncomplete = () => resolve();
    transaction.onabort = () => reject(new Error('Device keys could not be persisted', { cause: transaction.error }));
  });
}
