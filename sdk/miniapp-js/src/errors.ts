import { record } from './case.js'

/** Reports a local API unavailable in the current launch. */
export function surfaceDisabled(event: string): MpError {
  return new MpError({
    code: MpErrorCode.SurfaceDisabled, errMsg: `${event}:fail surface disabled`,
    error_key: 'sdk.surface_disabled', retryable: false,
  })
}

/** Stable codes surfaced by the mini-program SDK. */
export const MpErrorCode = {
  CapabilityNotDeclared: 3004,
  OAuthConsentRequired: 3413,
  OAuthInvalidScope: 3412,
  OAuthDomainNotAllowed: 3416,
  FileQuotaExceeded: 3700,
  TenantQuotaExceeded: 1304,
  ImDisabled: 3800,
  DeviceLimitExceeded: 1206,
  TenantAccessDenied: 1302,
  NetworkUnreachable: 9001,
  Timeout: 9002,
  Cancelled: 9003,
  NotInitialized: 9010,
  AccountNotBound: 9011,
  SurfaceDisabled: 9012,
  BridgeEventUnknown: 9013,
  BridgeTooOld: 9014,
  EventOverflow: 9015,
  MediaUnsupported: 9016,
} as const

/** Error shape received from a host bridge failure callback. */
export interface BridgeFailure {
  code: number
  errMsg: string
  error_key: string
  request_id?: string | null
  retryable: boolean
  details?: Record<string, unknown> | null
}

/** Platform and SDK error returned by the mini-program API. */
export class MpError extends Error {
  readonly code: number
  readonly errCode: number
  readonly errMsg: string
  readonly errorKey: string
  readonly requestId?: string
  readonly retryable: boolean
  readonly details?: Record<string, unknown>

  /** Preserves the host failure fields using the public camelCase API. */
  constructor(failure: BridgeFailure) {
    super(failure.errMsg)
    this.name = 'MpError'
    this.code = this.errCode = failure.code
    this.errMsg = failure.errMsg
    this.errorKey = failure.error_key
    this.requestId = failure.request_id ?? undefined
    this.retryable = failure.retryable
    this.details = failure.details ?? undefined
  }

  /** Reports cancellations using the platform's stable code. */
  get isCancel(): boolean {
    return this.code === MpErrorCode.Cancelled
  }

  /** Converts a bridge rejection, using a fixed message for malformed failures. */
  static from(cause: unknown): MpError {
    if (cause instanceof MpError) return cause
    const failure = record(cause)
    const code = failure?.code ?? failure?.errCode
    if (typeof code !== 'number' || !Number.isInteger(code) || code === 0 || typeof failure?.errMsg !== 'string') {
      return new MpError({ code: 1000, errMsg: 'bridge:fail unavailable', error_key: 'error.general', retryable: false })
    }
    return new MpError({
      code,
      errMsg: failure.errMsg,
      error_key: typeof failure.error_key === 'string' ? failure.error_key : 'error.general',
      request_id: typeof failure.request_id === 'string' ? failure.request_id : undefined,
      retryable: failure.retryable === true,
      details: record(failure.details),
    })
  }
}
