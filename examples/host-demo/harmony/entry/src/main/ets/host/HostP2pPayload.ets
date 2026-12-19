const MAX_BYTES: number = 64 * 1024;
const BASE64_ALPHABET: string = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

/** Validates canonical standard Base64 while retaining all opaque ciphertext bits. */
export function ciphertextBase64(input: string): string {
  const text = input.trim();
  const padding = text.endsWith('==') ? 2 : text.endsWith('=') ? 1 : 0;
  const size = text.length / 4 * 3 - padding;
  const symbols = text.slice(0, text.length - padding);
  const last = BASE64_ALPHABET.indexOf(symbols.charAt(symbols.length - 1));
  const unusedBits = padding === 2 ? 15 : padding === 1 ? 3 : 0;
  if (text.length % 4 !== 0 || size < 1 || size > MAX_BYTES || !/^[A-Za-z0-9+/]+$/.test(symbols) ||
    (last & unusedBits) !== 0) {
    throw new Error('Invalid Base64 ciphertext');
  }
  return text;
}
