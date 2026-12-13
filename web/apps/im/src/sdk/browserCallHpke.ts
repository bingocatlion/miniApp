import { Aes128Gcm, CipherSuite, DhkemX25519HkdfSha256, HkdfSha256 } from '@hpke/core';

const suite = new CipherSuite({ kem: new DhkemX25519HkdfSha256(), kdf: new HkdfSha256(), aead: new Aes128Gcm() });
const ENCAPSULATED_KEY_BYTES = 32;
const AUTH_TAG_BYTES = 16;

/** Bytes backed by an ordinary ArrayBuffer, as required by Web Crypto. */
export type CallHpkeBytes = Uint8Array<ArrayBuffer>;

/** Seals one authenticated HPKE message, with the encapsulated key preceding the ciphertext. */
export async function sealCallHpke(
  sender: CryptoKeyPair, recipient: CallHpkeBytes, plaintext: CallHpkeBytes,
  info: CallHpkeBytes, associatedData: CallHpkeBytes,
): Promise<CallHpkeBytes> {
  const recipientPublicKey = await suite.kem.deserializePublicKey(recipient);
  const { enc, ct } = await suite.seal({ senderKey: sender, recipientPublicKey, info }, plaintext, associatedData);
  const result = new Uint8Array(enc.byteLength + ct.byteLength);
  result.set(new Uint8Array(enc));
  result.set(new Uint8Array(ct), enc.byteLength);
  return result;
}

/** Opens one authenticated HPKE message with an already verified sender public key. */
export async function openCallHpke(
  recipient: CryptoKeyPair, sender: CallHpkeBytes, ciphertext: CallHpkeBytes,
  info: CallHpkeBytes, associatedData: CallHpkeBytes,
): Promise<CallHpkeBytes> {
  if (ciphertext.byteLength < ENCAPSULATED_KEY_BYTES + AUTH_TAG_BYTES) throw new Error('The encrypted call signal is truncated');
  const senderPublicKey = await suite.kem.deserializePublicKey(sender);
  const enc = ciphertext.subarray(0, ENCAPSULATED_KEY_BYTES);
  return new Uint8Array(await suite.open({ recipientKey: recipient, senderPublicKey, enc, info },
    ciphertext.subarray(ENCAPSULATED_KEY_BYTES), associatedData));
}
