/** The private local fixture shared by the native host demos. */
export interface DemoProfile {
  base_url?: string | null;
  origin: string;
  app_id: string;
  auth_issuer?: string | null;
  device_id?: string | null;
  host_key: string;
  host_secret: string;
  host_user_token: string;
  wire_app_ref: string;
  signer_seed: number[];
  signer_public_key: number[];
  noise_key: number[];
  wire_endpoint?: string | null;
}

/** Rejects partial and malformed 32-byte keys before opening the native SDK. */
function isKeyBytes(value: number[]): boolean {
  return Array.isArray(value) && value.length === 32 &&
    value.every((byte: number): boolean => Number.isInteger(byte) && byte >= 0 && byte <= 255);
}

/** Accepts a supplied optional setting only when it is a nonblank string. */
function validOptionalText(value: string | undefined | null): boolean {
  return value === undefined || value === null || (typeof value === 'string' && value.trim().length > 0);
}

/** Parses a profile without including credentials in errors. */
export function parseDemoProfile(source: string): DemoProfile {
  let profile: DemoProfile;
  try {
    profile = JSON.parse(source) as DemoProfile;
  } catch (_error) {
    throw new Error('Invalid demo profile JSON');
  }
  if (profile === null || typeof profile !== 'object') throw new Error('Incomplete demo profile');
  const origin = profile.base_url ?? profile.origin;
  if (typeof origin !== 'string' || !origin.trim() ||
    typeof profile.app_id !== 'string' || !profile.app_id.trim() ||
    typeof profile.host_key !== 'string' || !profile.host_key.trim() ||
    typeof profile.host_secret !== 'string' || !profile.host_secret.trim() ||
    typeof profile.host_user_token !== 'string' || !/^mphu_\S+$/.test(profile.host_user_token) ||
    typeof profile.wire_app_ref !== 'string' || !profile.wire_app_ref.trim() ||
    !validOptionalText(profile.wire_endpoint) || !validOptionalText(profile.auth_issuer) ||
    !validOptionalText(profile.device_id) ||
    !isKeyBytes(profile.signer_seed) || !isKeyBytes(profile.signer_public_key) || !isKeyBytes(profile.noise_key)) {
    throw new Error('Incomplete demo profile');
  }
  profile.origin = origin;
  return profile;
}

/** Adds the UUIDv7 timestamp and version nibble while preserving random and variant bits. */
export function demoMessageId(timestamp: number, entropy: string): string {
  const time = Math.trunc(timestamp).toString(16).padStart(12, '0');
  return `${time.slice(0, 8)}-${time.slice(8)}-7${entropy.slice(15, 18)}-${entropy.slice(19)}`;
}

/** Wraps a raw Ed25519 seed in the PKCS#8 encoding accepted by Crypto Framework. */
export function ed25519PrivateDer(seed: number[]): Uint8Array {
  const result = new Uint8Array(48);
  result.set([0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20]);
  result.set(seed, 16);
  return result;
}
