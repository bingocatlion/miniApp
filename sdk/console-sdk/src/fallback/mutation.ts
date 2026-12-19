/**
 * Mutation preparation: idempotency key and revision precheck (console-sdk.md §4 steps 2–3,
 * api-conventions.md §4). Pure functions; the pipeline calls them before any network I/O.
 */
import { localError } from '../errors.js';
import { uuidv7 } from '../ids.js';
import { isMutation, type MethodDescriptor } from './descriptor.js';

/** Body ready to send plus the request id of the call (undefined for GET). */
export interface PreparedBody {
  body: unknown;
  requestId: string | undefined;
}

/**
 * True for `FormData` bodies (multipart).
 * @param v body
 */
export function isFormData(v: unknown): v is FormData {
  return typeof FormData !== 'undefined' && v instanceof FormData;
}

/**
 * True for a plain JSON object (not FormData / Blob / array).
 * @param v value
 */
export function isPlainObject(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && Object.getPrototypeOf(v) === Object.prototype;
}

/**
 * Reads `expected_revision` from a JSON or multipart body.
 * @param body request body
 * @returns true when a usable revision (integer ≥ 0) is present
 */
function hasExpectedRevision(body: unknown): boolean {
  if (isFormData(body)) {
    const v = body.get('expected_revision');
    return typeof v === 'string' && /^\d+$/.test(v);
  }
  if (!isPlainObject(body)) return false;
  const v = body.expected_revision;
  return typeof v === 'number' && Number.isInteger(v) && v >= 0;
}

/**
 * Throws local 1001 when a revisioned mutation lacks `expected_revision` (pipeline step 3).
 * @param d descriptor
 * @param body request body
 * @throws ConsoleSdkError 1001 with `details.fields = ['expected_revision']`
 */
export function assertRevision(d: MethodDescriptor, body: unknown): void {
  if (!d.revisioned || !isMutation(d)) return;
  if (!hasExpectedRevision(body)) throw localError(1001, { fields: ['expected_revision'], method_id: d.id });
}

/**
 * Picks the request id of a mutation: `opts.requestId`, then a `request_id` already in the body, then a new UUIDv7.
 * @param body request body
 * @param explicit `opts.requestId`
 */
function pickRequestId(body: unknown, explicit: string | undefined): string {
  if (explicit) return explicit;
  if (isPlainObject(body) && typeof body.request_id === 'string' && body.request_id) return body.request_id;
  if (isFormData(body)) {
    const v = body.get('request_id');
    if (typeof v === 'string' && v) return v;
  }
  return uuidv7();
}

/**
 * Prepares the body of a call (pipeline step 2). GET: no body, no id. Mutations: a request id written to the body
 * (`request_id` JSON field or form field; DELETE without a body sends none — the header carries it). The caller's
 * object / FormData is never modified.
 * @param d descriptor
 * @param body caller body
 * @param explicitRequestId `opts.requestId` (explicit user retry)
 */
export function prepareBody(d: MethodDescriptor, body: unknown, explicitRequestId: string | undefined): PreparedBody {
  if (!isMutation(d)) return { body: undefined, requestId: undefined };
  const requestId = pickRequestId(body, explicitRequestId);
  if (isFormData(body)) {
    const copy = new FormData();
    body.forEach((v, k) => {
      if (k !== 'request_id') copy.append(k, v);
    });
    copy.append('request_id', requestId);
    return { body: copy, requestId };
  }
  if (body === undefined || body === null) {
    return { body: d.method === 'DELETE' ? undefined : { request_id: requestId }, requestId };
  }
  if (isPlainObject(body)) return { body: { ...body, request_id: requestId }, requestId };
  return { body, requestId };
}
