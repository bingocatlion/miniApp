import { describe, expect, it, vi } from 'vitest';

import {
  ConsoleSdkError,
  isConsoleSdkError,
  isPendingApproval,
  localError,
  LOCAL_ERROR_CODES,
  retryClassOf,
  toUserMessage,
} from '../../src/errors';

describe('retryClassOf', () => {
  it.each([
    [1101, 'R1'],
    [1003, 'R2'],
    [1005, 'R2'],
    [3501, 'R2'],
    [3601, 'R2'],
    [9001, 'R2'],
    [9002, 'R2'],
    [3901, 'R3'],
    [3902, 'R4'],
    [1000, 'R0'],
    [1001, 'R0'],
    [1100, 'R0'],
    [1102, 'R0'],
    [3900, 'R0'],
    [9003, 'R0'],
    [424242, 'R0'],
  ] as const)('should_map_code_%i_to_%s', (code, cls) => {
    // Given a code / When classified / Then the class matches error-codes.md
    expect(retryClassOf(code)).toBe(cls);
  });
});

describe('ConsoleSdkError', () => {
  it('should_carry_integer_code_and_dictionary_fields_when_built_from_envelope', () => {
    // Given an envelope-like init
    const e = new ConsoleSdkError({
      code: 3901,
      errorKey: 'error.request.revision',
      message: 'revision mismatch',
      requestId: 'req_1',
      details: { current_revision: 8 },
      httpStatus: 409,
    });
    // Then
    expect(e).toBeInstanceOf(Error);
    expect(e.name).toBe('ConsoleSdkError');
    expect(e.code).toBe(3901);
    expect(Number.isInteger(e.code)).toBe(true);
    expect(e.errorKey).toBe('error.request.revision');
    expect(e.retryClass).toBe('R3');
    expect(e.retryable).toBe(false);
    expect(e.requestId).toBe('req_1');
    expect(e.details).toEqual({ current_revision: 8 });
    expect(e.httpStatus).toBe(409);
  });

  it('should_fill_errorKey_and_retryable_from_dictionary_when_envelope_omits_them', () => {
    const e = new ConsoleSdkError({ code: 1005, message: 'slow down' });
    expect(e.errorKey).toBe('error.rate_limited');
    expect(e.retryable).toBe(true);
    expect(e.retryClass).toBe('R2');
  });

  it('should_fall_back_to_error_general_when_code_is_unknown_and_key_missing', () => {
    const e = new ConsoleSdkError({ code: 7777, message: 'x' });
    expect(e.errorKey).toBe('error.general');
    expect(e.retryable).toBe(false);
  });

  it('should_coerce_non_integer_code_to_general', () => {
    const e = new ConsoleSdkError({ code: Number.NaN, message: 'x' });
    expect(e.code).toBe(1000);
  });
});

describe('localError', () => {
  it.each([
    [9011, 'sdk.account_not_bound', 'R0'],
    [9013, 'sdk.bridge_event_unknown', 'R0'],
    [9014, 'sdk.bridge_too_old', 'R0'],
    [9015, 'sdk.event_overflow', 'R0'],
    [9016, 'sdk.media_unsupported', 'R0'],
    [9017, 'sdk.offline_queue_full', 'R0'],
    [9018, 'sdk.launch_refused', 'R0'],
    [9020, 'sdk.storage_error', 'R0'],
    [9021, 'sdk.store_lease_conflict', 'R2'],
    [9022, 'sdk.store_epoch_fenced', 'R0'],
    [9030, 'sdk.binding_thread', 'R0'],
  ] as const)('should_classify_host_local_code_%i', (code, key, retryClass) => {
    const error = localError(code);
    expect(error.code).toBe(code);
    expect(error.errorKey).toBe(key);
    expect(error.retryClass).toBe(retryClass);
    expect(error.retryable).toBe(retryClass === 'R2');
  });

  it.each([
    [LOCAL_ERROR_CODES.NetworkUnreachable, 9001, 'sdk.network_unreachable', true],
    [LOCAL_ERROR_CODES.Timeout, 9002, 'sdk.timeout', true],
    [LOCAL_ERROR_CODES.Cancelled, 9003, 'sdk.cancelled', false],
    [LOCAL_ERROR_CODES.NotInitialized, 9010, 'sdk.not_initialized', false],
    [LOCAL_ERROR_CODES.SurfaceDisabled, 9012, 'sdk.surface_disabled', false],
  ] as const)('should_build_local_code_%i', (input, code, key, retryable) => {
    const e = localError(input);
    expect(e.code).toBe(code);
    expect(e.errorKey).toBe(key);
    expect(e.retryable).toBe(retryable);
    expect(e.httpStatus).toBeUndefined();
  });

  it('should_use_server_dictionary_for_1001_raised_locally', () => {
    const e = localError(1001, { fields: ['expected_revision'] });
    expect(e.errorKey).toBe('error.params.invalid');
    expect(e.details).toEqual({ fields: ['expected_revision'] });
  });
});

describe('toUserMessage', () => {
  it('should_translate_errorKey_and_never_read_backend_message', () => {
    // Given an error whose message is backend text
    const e = new ConsoleSdkError({ code: 1103, errorKey: 'error.permission.denied', message: 'BACKEND TEXT' });
    const t = vi.fn((key: string) => `T(${key})`);
    // When
    const out = toUserMessage(e, t);
    // Then
    expect(out).toBe('T(error.permission.denied)');
    expect(t).toHaveBeenCalledTimes(1);
    expect(t.mock.calls[0]?.[0]).toBe('error.permission.denied');
    expect(out).not.toContain('BACKEND TEXT');
  });

  it('should_not_touch_message_property_at_all', () => {
    const e = new ConsoleSdkError({ code: 1103, errorKey: 'error.permission.denied', message: 'm' });
    Object.defineProperty(e, 'message', {
      get() {
        throw new Error('message must not be read');
      },
    });
    expect(toUserMessage(e, (k) => k)).toBe('error.permission.denied');
  });

  it('should_pass_details_as_params', () => {
    const e = new ConsoleSdkError({ code: 3901, details: { current_revision: 3 } });
    const t = vi.fn((key: string, params?: object) => `${key}:${JSON.stringify(params)}`);
    expect(toUserMessage(e, t)).toBe('error.request.revision:{"current_revision":3}');
  });

  it.each([[new Error('boom')], ['string'], [null], [undefined], [{ code: 1103 }]])(
    'should_use_error_general_for_non_sdk_error_%#',
    (thrown) => {
      expect(toUserMessage(thrown, (k) => `T(${k})`)).toBe('T(error.general)');
    },
  );
});

describe('guards', () => {
  it('should_narrow_console_sdk_error', () => {
    expect(isConsoleSdkError(new ConsoleSdkError({ code: 1000 }))).toBe(true);
    expect(isConsoleSdkError(new Error('x'))).toBe(false);
  });

  it.each([
    [{ kind: 'pending_approval', approval_id: 'apr_1' }, true],
    [{ kind: 'pending_approval' }, false],
    [{ kind: 'other', approval_id: 'a' }, false],
    [null, false],
    ['pending_approval', false],
  ])('should_detect_pending_approval_%#', (v, expected) => {
    expect(isPendingApproval(v)).toBe(expected);
  });
});
