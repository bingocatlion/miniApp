import type { BrowserDeviceSigner } from './identityHost';

export interface BrowserDeviceKeys {
  deviceId: string;
  signer: BrowserDeviceSigner;
  noisePrivateKey: Uint8Array;
}

/** Structured-cloneable key material; never serialize it as JSON or log it. */
export interface BrowserDeviceKeyMaterial {
  version: 1;
  deviceId: string;
  signingKeys: CryptoKeyPair;
  noisePrivateKey: Uint8Array;
}

/** Creates browser-only Ed25519 and X25519 key material without exporting private keys. */
export async function createBrowserDeviceKeys(): Promise<BrowserDeviceKeys> {
  return materializeBrowserDeviceKeys(await createBrowserDeviceKeyMaterial());
}

/** Generates a nonextractable signing key for memory or IndexedDB structured cloning. */
export async function createBrowserDeviceKeyMaterial(): Promise<BrowserDeviceKeyMaterial> {
  if (!globalThis.crypto?.subtle || !globalThis.crypto.getRandomValues) {
    throw new Error('This browser does not provide secure cryptographic storage');
  }

  let keyPair: CryptoKeyPair;
  try {
    keyPair = await crypto.subtle.generateKey({ name: 'Ed25519' }, false, ['sign', 'verify']);
  } catch {
    throw new Error('This browser does not support Ed25519 device keys');
  }
  const noisePrivateKey = crypto.getRandomValues(new Uint8Array(32));
  return {
    version: 1,
    deviceId: crypto.randomUUID(),
    signingKeys: keyPair,
    noisePrivateKey,
  };
}

/** Exposes signing operations while keeping the Ed25519 private CryptoKey internal. */
export async function materializeBrowserDeviceKeys(material: BrowserDeviceKeyMaterial): Promise<BrowserDeviceKeys> {
  const publicKey = new Uint8Array(await crypto.subtle.exportKey('raw', material.signingKeys.publicKey));
  return {
    deviceId: material.deviceId,
    signer: {
      publicKey,
      async sign(input: Uint8Array): Promise<Uint8Array> {
        const signingBuffer = new ArrayBuffer(input.byteLength);
        new Uint8Array(signingBuffer).set(input);
        const signature = await crypto.subtle.sign('Ed25519', material.signingKeys.privateKey, signingBuffer);
        return new Uint8Array(signature);
      },
    },
    noisePrivateKey: material.noisePrivateKey.slice(),
  };
}
