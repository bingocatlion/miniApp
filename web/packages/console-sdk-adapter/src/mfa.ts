export type ConsoleMfaProof = { totp: string; recovery_code?: never } | { totp?: never; recovery_code: string };
export type ConsoleMfaChallenge = ConsoleMfaProof & { challenge_id: string };

export interface ConsoleMfaSetup {
  challengeId: string;
  authenticatorUri: string;
  recoveryCodes: string[];
}

/** Reads authenticator setup material for in-memory display on the enrollment page. */
export function readConsoleMfaSetup(value: unknown): ConsoleMfaSetup | null {
  if (typeof value !== 'object' || value === null) return null;
  const { challenge_id, otpauth_uri, recovery_codes } = value as Record<string, unknown>;
  if (typeof challenge_id !== 'string' || !challenge_id) return null;
  if (typeof otpauth_uri !== 'string' || !otpauth_uri.startsWith('otpauth://totp/')) return null;
  if (!Array.isArray(recovery_codes) || !recovery_codes.length || !recovery_codes.every(code => typeof code === 'string' && code)) return null;
  return { challengeId: challenge_id, authenticatorUri: otpauth_uri, recoveryCodes: recovery_codes };
}
