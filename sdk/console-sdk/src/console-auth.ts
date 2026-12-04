import type { AuthLoginRequest, AuthUserInfoResponse } from './generated/types.js';

export type ConsoleLoginInput = AuthLoginRequest;
export type ConsoleProfile = AuthUserInfoResponse;

interface ConsoleAccessToken {
  accessToken: string;
  expiresAt: number;
}

export interface ConsoleSessionTokens extends ConsoleAccessToken {
  refreshToken: string;
}

/** Reads a signed access token and its absolute expiry, including a partial MFA grant. */
export function readConsoleAccessToken(value: unknown): ConsoleAccessToken | null {
  if (typeof value !== 'object' || value === null) return null;
  const { access_token, expires_in } = value as Record<string, unknown>;
  if (typeof access_token !== 'string' || !access_token) return null;
  if (typeof expires_in !== 'number' || !Number.isSafeInteger(expires_in) || expires_in <= 0) return null;
  const expiresAt = Date.now() + expires_in * 1000;
  return Number.isSafeInteger(expiresAt) ? { accessToken: access_token, expiresAt } : null;
}

/** Reads the token fields common to login and refresh responses. */
export function readConsoleTokens(value: unknown): ConsoleSessionTokens | null {
  const access = readConsoleAccessToken(value);
  const refresh = (value as { refresh_token?: unknown } | null)?.refresh_token;
  return access && typeof refresh === 'string' && refresh ? { ...access, refreshToken: refresh } : null;
}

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
