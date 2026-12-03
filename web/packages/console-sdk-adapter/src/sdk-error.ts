import { isConsoleSdkError, LOCAL_ERROR_CODES, localError } from '@mp/console-sdk';

export type MpErrorState = 'error' | 'retryable' | 'forbidden' | 'not-found' | 'conflict' | 'quota' | 'rate-limited' | 'offline' | 'pending-approval';

export interface MpFlatError {
  code: number;
  errorKey: string;
  state: MpErrorState;
  requestId?: string;
  httpStatus?: number;
  details?: Record<string, unknown>;
  retryAfterMs?: number;
}

const errorStates: Partial<Record<number, MpErrorState>> = {
  1002: 'not-found',
  1005: 'rate-limited',
  1103: 'forbidden',
  1304: 'quota',
  3000: 'not-found',
  3104: 'not-found',
  3700: 'quota',
  3701: 'quota',
  3901: 'conflict',
  3902: 'pending-approval'
};

/** Projects an SDK error into the data needed by the page without exposing its diagnostic message. */
export function mapSdkError(error: unknown, online = globalThis.navigator?.onLine !== false): MpFlatError {
  const sdkError = isConsoleSdkError(error) ? error : localError(1000);
  const { code, errorKey, details, requestId, httpStatus, retryAfterMs } = sdkError;
  const state = code === LOCAL_ERROR_CODES.NetworkUnreachable && !online
    ? 'offline'
    : (errorStates[code] ?? (sdkError.retryable ? 'retryable' : 'error'));

  return {
    code,
    errorKey,
    state,
    ...(details === undefined ? {} : { details }),
    ...(requestId === undefined ? {} : { requestId }),
    ...(httpStatus === undefined ? {} : { httpStatus }),
    ...(retryAfterMs === undefined ? {} : { retryAfterMs })
  };
}
