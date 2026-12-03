/**
 * Error model of @mp/console-sdk.
 *
 * [搬: agent-code-platform/frontend/packages/api-client/src/errors.ts:1-32 ApiClientError / isApiClientError]
 * Changes from upstream: `code` is the integer code of `docs/contracts/error-codes.json` (was a string
 * catalog code); `errorKey`, `retryClass` (R0–R4, error-codes.md "重试类别"), `details` and `httpStatus`
 * added; `field` / `reason` dropped (they live in `details`). `toUserMessage` and `PendingApproval` are new
 * (console-sdk.md §5).
 */
import { ERROR_CODES } from './generated/error-codes.js';

/** Retry class of an error code (error-codes.md "重试类别"). */
export type RetryClass = 'R0' | 'R1' | 'R2' | 'R3' | 'R4';

/** Client-local SDK codes used by the console SDK (mp-sdk-core.md §9, reserved range 9000–9099). */
export const LOCAL_ERROR_CODES = {
  NetworkUnreachable: 9001,
  Timeout: 9002,
  Cancelled: 9003,
  NotInitialized: 9010,
  SurfaceDisabled: 9012,
} as const;

/** Dictionary entries of the local codes (mp-sdk-core.md §9 table). */
const LOCAL_ERROR_INFO: Readonly<Record<number, { errorKey: string; retryable: boolean }>> = {
  9001: { errorKey: 'sdk.network_unreachable', retryable: true },
  9002: { errorKey: 'sdk.timeout', retryable: true },
  9003: { errorKey: 'sdk.cancelled', retryable: false },
  9010: { errorKey: 'sdk.not_initialized', retryable: false },
  9012: { errorKey: 'sdk.surface_disabled', retryable: false },
};

/** `General` (1000): used when a payload carries no usable integer code. */
const GENERAL_CODE = 1000;
const GENERAL_KEY = 'error.general';

/** Codes retried with backoff (R2): server codes from error-codes.md plus the local transport codes 9001/9002. */
const R2_CODES: ReadonlySet<number> = new Set([1003, 1005, 3501, 3601, 9001, 9002]);

/**
 * Maps an error code to its retry class.
 * @param code integer error code
 * @returns R1 for 1101, R2 for the backoff codes, R3 for 3901, R4 for 3902, otherwise R0
 */
export function retryClassOf(code: number): RetryClass {
  if (code === 1101) return 'R1';
  if (R2_CODES.has(code)) return 'R2';
  if (code === 3901) return 'R3';
  if (code === 3902) return 'R4';
  return 'R0';
}

/** Constructor input of {@link ConsoleSdkError}; mirrors the response envelope (api-conventions.md §2). */
export interface ConsoleSdkErrorInit {
  /** integer error code */
  code: number;
  /** i18n key; defaults to the dictionary key of `code` */
  errorKey?: string;
  /** backend (or local) message: diagnostics only, never shown (use {@link toUserMessage}) */
  message?: string;
  /** request id of the failing call */
  requestId?: string;
  /** structured details, e.g. `current_revision` */
  details?: Record<string, unknown>;
  /** HTTP status when the error came from a response */
  httpStatus?: number;
  /** Server-provided delay before making another attempt. */
  retryAfterMs?: number;
  /** underlying cause (transport error) */
  cause?: unknown;
}

/**
 * Looks up the dictionary entry of a code: server codes from the generated `ERROR_CODES`, local codes from
 * {@link LOCAL_ERROR_INFO}.
 * @param code integer error code
 * @returns the i18n key and retryable flag, or undefined for an unknown code
 */
function dictionaryOf(code: number): { errorKey: string; retryable: boolean } | undefined {
  const local = LOCAL_ERROR_INFO[code];
  if (local) return local;
  const server = ERROR_CODES[code];
  if (server && server.i18nKey && code !== 0) return { errorKey: server.i18nKey, retryable: server.retryable };
  return undefined;
}

/** Typed SDK error carrying the integer code, i18n key, retry class and request id (console-sdk.md §5). */
export class ConsoleSdkError extends Error {
  readonly code: number;
  readonly errorKey: string;
  readonly requestId?: string;
  readonly retryable: boolean;
  readonly retryClass: RetryClass;
  readonly details?: Record<string, unknown>;
  readonly httpStatus?: number;
  readonly retryAfterMs?: number;

  /**
   * @param init envelope fields; a non-integer code becomes 1000 General
   */
  constructor(init: ConsoleSdkErrorInit) {
    super(init.message ?? '', init.cause === undefined ? undefined : { cause: init.cause });
    this.name = 'ConsoleSdkError';
    const code = Number.isInteger(init.code) ? init.code : GENERAL_CODE;
    const dict = dictionaryOf(code);
    this.code = code;
    this.errorKey = init.errorKey && init.errorKey.trim().length > 0 ? init.errorKey : (dict?.errorKey ?? GENERAL_KEY);
    this.retryable = dict?.retryable ?? false;
    this.retryClass = retryClassOf(code);
    if (init.requestId !== undefined) this.requestId = init.requestId;
    if (init.details !== undefined) this.details = init.details;
    if (init.httpStatus !== undefined) this.httpStatus = init.httpStatus;
    if (init.retryAfterMs !== undefined) this.retryAfterMs = init.retryAfterMs;
  }
}

/**
 * Builds an error raised by the SDK itself (no request was answered).
 * @param code a local 9xxx code, or a server code raised locally (e.g. 1001 for a missing `expected_revision`)
 * @param details optional details
 * @param extra optional request id and cause
 * @returns the error
 */
export function localError(
  code: number,
  details?: Record<string, unknown>,
  extra: { requestId?: string; cause?: unknown; message?: string } = {},
): ConsoleSdkError {
  return new ConsoleSdkError({
    code,
    message: extra.message ?? dictionaryOf(code)?.errorKey ?? GENERAL_KEY,
    ...(details === undefined ? {} : { details }),
    ...(extra.requestId === undefined ? {} : { requestId: extra.requestId }),
    ...(extra.cause === undefined ? {} : { cause: extra.cause }),
  });
}

/**
 * Narrows an unknown error to ConsoleSdkError.
 * @param error anything thrown
 * @returns true when `error` is a ConsoleSdkError
 */
export function isConsoleSdkError(error: unknown): error is ConsoleSdkError {
  return error instanceof ConsoleSdkError;
}

/**
 * User-facing text of an error: looks up `errorKey` with `t`, never reads the backend `message`.
 * Non-SDK errors map to `error.general`.
 * @param e anything thrown
 * @param t i18n translate function
 * @returns translated text
 */
export function toUserMessage(e: unknown, t: (key: string, params?: object) => string): string {
  if (!isConsoleSdkError(e)) return t(GENERAL_KEY);
  return e.details === undefined ? t(e.errorKey) : t(e.errorKey, e.details);
}

/** R4 result: the call needs a second approval; it resolves (not rejects) with this value (ops only). */
export interface PendingApproval {
  kind: 'pending_approval';
  approval_id: string;
}

/**
 * Narrows a call result to {@link PendingApproval}.
 * @param r call result
 * @returns true for `{kind:'pending_approval', approval_id: string}`
 */
export function isPendingApproval(r: unknown): r is PendingApproval {
  if (typeof r !== 'object' || r === null) return false;
  const v = r as Record<string, unknown>;
  return v.kind === 'pending_approval' && typeof v.approval_id === 'string';
}
