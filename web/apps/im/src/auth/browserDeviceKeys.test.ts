import { afterEach, describe, expect, it, vi } from 'vitest';
import { createBrowserDeviceKeys } from './browserDeviceKeys';

describe('createBrowserDeviceKeys', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('should_keep_the_signing_key_non_extractable_and_return_only_public_signing_material', async () => {
    const privateKey = { extractable: false } as CryptoKey;
    const publicKey = { extractable: true } as CryptoKey;
    const generateKey = vi.fn(async () => ({ privateKey, publicKey }));
    const exportKey = vi.fn(async () => new Uint8Array(32).fill(2).buffer);
    const sign = vi.fn(async () => new Uint8Array(64).fill(3).buffer);
    const subtle = { generateKey, exportKey, sign } as unknown as SubtleCrypto;
    const webCrypto = {
      subtle,
      getRandomValues: vi.fn((bytes: Uint8Array) => bytes.fill(4)),
      randomUUID: vi.fn(() => 'browser-device-id'),
    } as unknown as Crypto;
    vi.stubGlobal('crypto', webCrypto);

    const keys = await createBrowserDeviceKeys();
    const proof = await keys.signer.sign(new Uint8Array([5, 6]));

    expect(generateKey).toHaveBeenCalledWith({ name: 'Ed25519' }, false, ['sign', 'verify']);
    expect(exportKey).toHaveBeenCalledWith('raw', publicKey);
    expect(exportKey).not.toHaveBeenCalledWith('pkcs8', privateKey);
    expect(sign).toHaveBeenCalledWith('Ed25519', privateKey, expect.any(ArrayBuffer));
    expect(keys.deviceId).toBe('browser-device-id');
    expect(keys.signer.publicKey).toHaveLength(32);
    expect(keys.noisePrivateKey).toEqual(new Uint8Array(32).fill(4));
    expect(proof).toHaveLength(64);
  });

  it('should_report_browsers_without_ed25519_support', async () => {
    const subtle = { generateKey: vi.fn().mockRejectedValue(new Error('unsupported')) } as unknown as SubtleCrypto;
    vi.stubGlobal('crypto', { subtle, getRandomValues: vi.fn() });

    await expect(createBrowserDeviceKeys()).rejects.toThrow('does not support Ed25519');
  });
});
