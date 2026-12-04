/**
 * TS fallback request pipeline (console-sdk.md §4, §7).
 *
 * [搬: agent-code-platform/frontend/packages/sdk/src/services.impl.ts:3348-3570 HttpClientService] — the
 * module-level object with `baseUrl` and `request/get/post/put/delete/requestRawBinary` becomes one class per SDK
 * instance driven by method descriptors (f8 D1): no endpoint strings, no `normalizeEndpointForBaseUrl`, no cookie
 * `credentials` (Bearer first, D18), no `success:false` legacy envelope. Error shaping follows
 * `createSdkRequestError` (services.impl.ts:3307-3337) but yields {@link ConsoleSdkError}.
 */
import type { CredentialProvider } from '../credential.js';
import { ConsoleSdkError, localError, LOCAL_ERROR_CODES, type PendingApproval } from '../errors.js';
import { EventHub, type SdkEvent, type SdkEventListener } from '../events.js';
import type { Call, CallOptions } from '../generated/dev.js';
import { newTraceId, traceparent } from '../ids.js';
import { noopLogger, redactHeaders, type SdkLogger } from '../logger.js';
import { SDK_VERSION } from '../version.js';
import { buildUrl, isMutation, type MethodDescriptor, type Surface } from './descriptor.js';
import type { Envelope as GeneratedEnvelope } from './management.js';
import { RateLimitMonitor, type RateLimitSnapshot } from './rate-limit.js';
import { RefreshGate } from './refresh-gate.js';
import { RETRY_POLICY, backoffDelayMs, isAutoRetryable, isReadTransportRetryable, serverRetryDelayMs, sleep } from './retry.js';
import { assertRevision, isFormData, isPlainObject, prepareBody, type PreparedBody } from './mutation.js';

/** Default request timeout (pipeline step 5). */
export const DEFAULT_TIMEOUT_MS = 30_000;
/** Upload timeout (pipeline step 5). */
export const UPLOAD_TIMEOUT_MS = 600_000;
/** Platform default locale (api-conventions.md §7). */
const DEFAULT_LOCALE = 'zh-CN';

/** Per-call options: the generated `CallOptions` plus pipeline switches. */
export interface ConsoleCallOptions extends CallOptions {
  /** false disables R2 auto-retry for this call */
  retry?: boolean;
  /** overrides the timeout of this call */
  timeoutMs?: number;
}

/** A generated native exchange that preserves the browser request and response semantics. */
export type NativeExchange = (url: URL, init: RequestInit) => Promise<Response>;

/** Outcome retained for requests that were already in flight during a refresh. */
interface RefreshOutcome {
  rejected: string | null;
  rotated: string | null;
}

/** Options of one pipeline (one per SDK instance). */
export interface HttpClientOptions {
  surface: Surface;
  baseUrl: string;
  credential: CredentialProvider;
  /** `Accept-Language`; defaults to `navigator.language`, then `zh-CN` */
  locale?: string;
  /** ops only: initial `X-Tenant-Id` */
  tenantId?: string | null;
  /** fetch implementation (tests inject a fake) */
  fetch?: typeof fetch;
  /** Resolves an optional native browser transport for one generated method. */
  resolveTransport?: (method: MethodDescriptor, args: readonly string[]) => NativeExchange | Promise<NativeExchange | undefined> | undefined;
  logger?: SdkLogger;
  /** called once per failed refresh (ReauthRequired) */
  onUnauthorized?: () => void;
  /** event listener registered at construction */
  onEvent?: SdkEventListener;
  /** instance key put on events */
  instanceKey?: string;
  timeoutMs?: number;
  uploadTimeoutMs?: number;
}

/** Unvalidated response fields from the generated envelope and pagination convention. */
type Envelope = Partial<Record<keyof GeneratedEnvelope<unknown> | 'pagination', unknown>>;

/** Management readiness of an instance (console-sdk.md §2 `ReadinessSnapshot.management`). */
export type AuthState = 'authenticated' | 'reauth_required' | 'anonymous';

/** Method id of the refresh endpoint: a 1101 on it is never refreshed (no recursion). */
const REFRESH_METHOD_ID = 'auth.refresh';
const LOGOUT_METHOD_ID = 'auth.logout';

/** Outcome of one HTTP exchange. */
type Attempt = { ok: true; value: unknown } | { ok: false; error: ConsoleSdkError; headers?: Headers };

/**
 * Maps an HTTP status without a usable envelope to a code.
 * @param status HTTP status
 */
function codeOfBareStatus(status: number): number {
  if (status === 429) return 1005;
  if (status === 502 || status === 503 || status === 504) return 1003;
  return 1000;
}

/** One pipeline instance. */
export class HttpClient {
  readonly surface: Surface;
  readonly baseUrl: string;
  /** Generated namespaces call through this (`createDev(client.call)` …). */
  readonly call: Call;
  protected readonly credential: CredentialProvider;
  protected readonly logger: SdkLogger;
  protected readonly events: EventHub;
  private readonly doFetch: typeof fetch;
  private readonly locale: string | undefined;
  private readonly timeoutMs: number;
  private readonly uploadTimeoutMs: number;
  private tenant: string | null;
  private readonly lifetime = new AbortController();
  private readonly gate = new RefreshGate();
  private reauthRequired = false;
  private readonly limits: RateLimitMonitor;
  private readonly onUnauthorized: (() => void) | undefined;
  private readonly instanceKey: string | undefined;
  private readonly resolveTransport: HttpClientOptions['resolveTransport'];
  private lastRefresh: RefreshOutcome | undefined;
  private refreshingBearer: string | null = null;

  /**
   * @param o pipeline options
   */
  constructor(o: HttpClientOptions) {
    this.surface = o.surface;
    this.baseUrl = o.baseUrl;
    this.credential = o.credential;
    this.logger = o.logger ?? noopLogger;
    this.events = new EventHub((err, e) => this.logger.warn('console_sdk.event_listener_failed', { event: e.name, error: String(err) }));
    if (o.onEvent) this.events.on(o.onEvent);
    this.doFetch = o.fetch ?? globalThis.fetch.bind(globalThis);
    this.resolveTransport = o.resolveTransport;
    this.locale = o.locale;
    this.timeoutMs = o.timeoutMs ?? DEFAULT_TIMEOUT_MS;
    this.uploadTimeoutMs = o.uploadTimeoutMs ?? UPLOAD_TIMEOUT_MS;
    this.tenant = o.tenantId ?? null;
    this.onUnauthorized = o.onUnauthorized;
    this.instanceKey = o.instanceKey;
    this.limits = new RateLimitMonitor((snap) => {
      this.logger.warn('console_sdk.rate_limit_low', { surface: this.surface, limit: snap.limit, remaining: snap.remaining });
      this.emit('console.sdk.rate_limit_low', { ...snap }, this.instanceKey);
    });
    this.call = <Req, Resp>(ref: MethodDescriptor, pathArgs: string[], body: Req | undefined, opts: CallOptions | undefined) =>
      this.request<Resp>(ref, pathArgs, body, opts);
  }

  /** Current ops tenant (always null semantics on dev / tenant: never sent). */
  get tenantId(): string | null {
    return this.tenant;
  }

  /**
   * Sets the ops tenant context sent as `X-Tenant-Id`.
   * @param tenantId tenant ref, or null to clear
   */
  setTenant(tenantId: string | null): void {
    this.tenant = tenantId;
  }

  /**
   * Subscribes to instance events.
   * @param l listener
   * @returns unsubscribe function
   */
  on(l: SdkEventListener): () => void {
    return this.events.on(l);
  }

  /**
   * Runs one call through the pipeline.
   * @param d method descriptor
   * @param pathArgs path arguments in template order
   * @param body request body (ignored for GET)
   * @param opts per-call options
   * @returns the envelope `data`, or `{items, pagination}` for paginated responses
   */
  async request<R>(d: MethodDescriptor, pathArgs: readonly string[], body: unknown, opts: ConsoleCallOptions | undefined): Promise<R> {
    if (this.lifetime.signal.aborted) throw localError(LOCAL_ERROR_CODES.NotInitialized, { method_id: d.id });
    const url = buildUrl(this.baseUrl, this.surface, d, pathArgs, opts?.query);
    assertRevision(d, body);
    const prepared = prepareBody(d, body, opts?.requestId);
    const traceId = newTraceId();
    const tenant = this.surface === 'ops' ? this.tenant : null;
    this.logger.debug('console_sdk.call', { method_id: d.id, method: d.method, path: url.pathname, request_id: prepared.requestId });
    let refreshed = false;
    let retries = 0;
    let transportRetries = 0;
    let r: Attempt;
    let logoutToken = d.id === LOGOUT_METHOD_ID ? this.credential.getAccessToken() : undefined;
    let replayBearer: string | undefined;
    for (;;) {
      const selected = this.resolveTransport?.(d, pathArgs);
      const tokenAtLoad = this.credential.getAccessToken();
      const transport = typeof selected === 'function' || selected === undefined ? selected : await selected;
      if (this.lifetime.signal.aborted) throw localError(LOCAL_ERROR_CODES.NotInitialized, { method_id: d.id });
      const bearer = this.credential.getAccessToken();
      if (logoutToken !== undefined && logoutToken !== bearer) {
        throw localError(1102, { reason: 'logout_session_changed' });
      }
      if (selected && typeof selected !== 'function' && tokenAtLoad !== bearer) {
        throw localError(LOCAL_ERROR_CODES.Cancelled, { reason: 'console_session_changed_during_wasm_load' });
      }
      if (replayBearer !== undefined && replayBearer !== bearer) {
        throw localError(LOCAL_ERROR_CODES.Cancelled, { reason: 'console_session_changed_during_retry' });
      }
      const refreshBeforeSend = this.lastRefresh;
      r = await this.send(d, url, prepared, opts, traceId, tenant, bearer, transport);
      if (r.ok) break;
      if (logoutToken !== undefined && logoutToken !== this.credential.getAccessToken()) break;
      const err = r.error;
      if (err.retryClass === 'R1' && !refreshed && d.id !== REFRESH_METHOD_ID) {
        refreshed = true;
        const rotated = await this.refreshToken(bearer, refreshBeforeSend);
        if (!rotated) break;
        replayBearer = rotated;
        if (logoutToken !== undefined) logoutToken = rotated;
        continue;
      }
      const pending = this.pendingApprovalOf(err);
      if (pending) {
        this.logger.info('console_sdk.pending_approval', { method_id: d.id, approval_id: pending.approval_id });
        return pending as R;
      }
      if (isReadTransportRetryable(d, err, transportRetries, opts?.retry !== false)) {
        transportRetries += 1;
        this.logger.info('console_sdk.retry', { method_id: d.id, code: err.code, attempt: transportRetries, delay_ms: RETRY_POLICY.baseDelayMs, transport: true });
        await this.backoff(RETRY_POLICY.baseDelayMs, opts?.signal, prepared.requestId);
        continue;
      }
      if (retries < RETRY_POLICY.maxRetries && isAutoRetryable(d, err, prepared.requestId, opts?.retry !== false)) {
        const delay = backoffDelayMs(retries, r.headers ?? new Headers(), Date.now());
        if (delay <= RETRY_POLICY.maxDelayMs) {
          retries += 1;
          this.logger.info('console_sdk.retry', { method_id: d.id, code: err.code, attempt: retries, delay_ms: delay, request_id: prepared.requestId });
          await this.backoff(delay, opts?.signal, prepared.requestId);
          continue;
        }
      }
      break;
    }
    if (r.ok) {
      this.logger.debug('console_sdk.call_ok', { method_id: d.id, retries });
      return r.value as R;
    }
    this.logger.debug('console_sdk.call_failed', { method_id: d.id, code: r.error.code, request_id: r.error.requestId });
    throw r.error;
  }

  /**
   * R4: on ops, 3902 with `details.approval_id` resolves as {@link PendingApproval}.
   * @param e error of the attempt
   */
  private pendingApprovalOf(e: ConsoleSdkError): PendingApproval | undefined {
    if (e.code !== 3902 || this.surface !== 'ops') return undefined;
    const id = e.details?.approval_id;
    return typeof id === 'string' && id ? { kind: 'pending_approval', approval_id: id } : undefined;
  }

  /**
   * Waits before an R2 retry; aborts with 9003 (caller) or 9010 (disposed).
   * @param ms delay
   * @param callerSignal caller's abort signal
   * @param requestId request id of the call
   */
  private backoff(ms: number, callerSignal: AbortSignal | undefined, requestId: string | undefined): Promise<void> {
    const signal = callerSignal ? AbortSignal.any([callerSignal, this.lifetime.signal]) : this.lifetime.signal;
    const extra = requestId === undefined ? {} : { requestId };
    return sleep(ms, signal, () =>
      this.lifetime.signal.aborted ? localError(LOCAL_ERROR_CODES.NotInitialized, undefined, extra) : localError(LOCAL_ERROR_CODES.Cancelled, undefined, extra),
    );
  }

  /**
   * R1: joins the instance's single-flight refresh. On failure the instance enters `reauth_required`,
   * `onUnauthorized` runs once per failed flight and a `console.sdk.reauth_required` event is emitted.
   * @param rejected bearer used on the rejected request
   * @param beforeSend latest completed refresh when that request was sent
   * @returns the rotated access token, or null when refresh fails
   */
  private async refreshToken(rejected: string | null, beforeSend: RefreshOutcome | undefined): Promise<string | null> {
    const current = this.credential.getAccessToken();
    const completed = this.lastRefresh;
    if (completed && completed !== beforeSend && completed.rejected === rejected) {
      return completed.rotated === current ? current : null;
    }
    if (current !== rejected || (this.gate.inflight && this.refreshingBearer !== rejected)) return null;
    this.logger.info('console_sdk.refresh_join', { surface: this.surface, inflight: this.gate.inflight });
    const token = await this.gate.run(
      async () => {
        this.refreshingBearer = rejected;
        let rotated: string | null = null;
        try {
          rotated = (await this.credential.refresh())?.trim() || null;
          return rotated;
        } finally {
          this.lastRefresh = { rejected, rotated };
        }
      },
      () => {
        const session = this.credential.getAccessToken();
        if (session !== null && session !== rejected) return;
        this.reauthRequired = true;
        this.logger.warn('console_sdk.reauth_required', { surface: this.surface });
        this.emit('console.sdk.reauth_required', { surface: this.surface }, this.instanceKey);
        this.onUnauthorized?.();
      },
    );
    if (!token || token !== this.credential.getAccessToken()) return null;
    this.reauthRequired = false;
    return token;
  }

  /**
   * Builds request headers.
   * @param d descriptor
   * @param traceId trace id of the call
   * @param jsonBody true when a JSON body is sent
   * @param requestId mutation request id (`X-Request-Id`)
   * @param tenant tenant snapshot for the logical call
   * @param token bearer used for this exchange
   */
  protected headersFor(d: MethodDescriptor, traceId: string, jsonBody: boolean, requestId: string | undefined, tenant: string | null, token: string | null): Record<string, string> {
    const h: Record<string, string> = {
      Accept: 'application/json',
      'Accept-Language': this.locale ?? globalThis.navigator?.language ?? DEFAULT_LOCALE,
      'X-SDK-Version': SDK_VERSION,
      traceparent: traceparent(traceId),
    };
    if (token) h.Authorization = `Bearer ${token}`;
    if (tenant) h['X-Tenant-Id'] = tenant;
    if (jsonBody) h['Content-Type'] = 'application/json';
    if (requestId !== undefined && isMutation(d)) h['X-Request-Id'] = requestId;
    return h;
  }

  /**
   * Performs one HTTP exchange with timeout and maps the response.
   * @param d descriptor
   * @param url request URL
   * @param prepared prepared body and request id
   * @param opts call options
   * @param traceId trace id
   * @param tenant tenant snapshot for the logical call
   * @param bearer token snapshot for the exchange
   * @param transport optional catalog-bound native exchange
   */
  protected async send(d: MethodDescriptor, url: URL, prepared: PreparedBody, opts: ConsoleCallOptions | undefined, traceId: string, tenant: string | null, bearer: string | null, transport?: NativeExchange): Promise<Attempt> {
    const { body, requestId } = prepared;
    const isForm = isFormData(body);
    const sendBody = isMutation(d) && body !== undefined;
    const jsonBody = sendBody && !isForm;
    const headers = this.headersFor(d, traceId, jsonBody, requestId, tenant, bearer);
    const timeout = opts?.timeoutMs ?? (d.upload || isForm ? this.uploadTimeoutMs : this.timeoutMs);
    const timeoutCtl = new AbortController();
    const timer = setTimeout(() => timeoutCtl.abort(new DOMException('timeout', 'TimeoutError')), timeout);
    const signals = [timeoutCtl.signal, this.lifetime.signal, ...(opts?.signal ? [opts.signal] : [])];
    this.logger.debug('console_sdk.http_request', { method_id: d.id, url: url.pathname, headers: redactHeaders(headers) });
    let res: Response;
    try {
      res = await (transport ?? this.doFetch)(url, {
        method: d.method,
        headers,
        credentials: 'omit',
        body: !sendBody ? undefined : isForm ? (body as FormData) : JSON.stringify(body),
        signal: AbortSignal.any(signals),
      });
    } catch (err) {
      return { ok: false, error: this.transportError(err, timeoutCtl.signal, opts?.signal, requestId) };
    } finally {
      clearTimeout(timer);
    }
    return this.parse(res);
  }

  /**
   * Maps a fetch rejection to a local error.
   * @param err rejection
   * @param timeoutSignal the timeout signal of the attempt
   * @param callerSignal the caller's signal
   * @param requestId request id of the call (kept so the caller can retry explicitly with it)
   */
  private transportError(err: unknown, timeoutSignal: AbortSignal, callerSignal: AbortSignal | undefined, requestId: string | undefined): ConsoleSdkError {
    const extra = { cause: err, ...(requestId === undefined ? {} : { requestId }) };
    if (timeoutSignal.aborted) return localError(LOCAL_ERROR_CODES.Timeout, undefined, extra);
    if (this.lifetime.signal.aborted) return localError(LOCAL_ERROR_CODES.NotInitialized, undefined, extra);
    if (callerSignal?.aborted) return localError(LOCAL_ERROR_CODES.Cancelled, undefined, extra);
    return localError(LOCAL_ERROR_CODES.NetworkUnreachable, undefined, extra);
  }

  /**
   * Parses a response into data or an error (pipeline step 6).
   * @param res fetch response
   */
  private async parse(res: Response): Promise<Attempt> {
    this.limits.record(res.headers);
    const text = await res.text().catch((err: unknown) => {
      this.logger.debug('console_sdk.body_unreadable', { status: res.status, error: String(err) });
      return '';
    });
    let env: Envelope | null = null;
    try {
      const parsed: unknown = text ? JSON.parse(text) : null;
      env = isPlainObject(parsed) ? (parsed as Envelope) : null;
    } catch {
      env = null; // non-JSON body (gateway page): mapped from the HTTP status below
    }
    const headerRequestId = res.headers.get('X-Request-Id') ?? undefined;
    const delay = serverRetryDelayMs(res.headers, Date.now());
    const retryAfterMs = delay !== undefined && Number.isFinite(delay) ? delay : undefined;
    if (!env || typeof env.code !== 'number') {
      if (res.ok) return { ok: true, value: env ?? undefined };
      const error = new ConsoleSdkError({
        code: codeOfBareStatus(res.status),
        message: `HTTP ${res.status}`,
        httpStatus: res.status,
        retryAfterMs,
        ...(headerRequestId === undefined ? {} : { requestId: headerRequestId }),
      });
      return { ok: false, error, headers: res.headers };
    }
    if (env.code === 0) {
      const value = env.pagination !== undefined ? { items: env.data, pagination: env.pagination } : env.data;
      return { ok: true, value };
    }
    const requestId = typeof env.request_id === 'string' ? env.request_id : headerRequestId;
    const error = new ConsoleSdkError({
      code: env.code,
      message: typeof env.message === 'string' ? env.message : '',
      httpStatus: res.status,
      retryAfterMs,
      ...(typeof env.error_key === 'string' ? { errorKey: env.error_key } : {}),
      ...(requestId === undefined ? {} : { requestId }),
      ...(isPlainObject(env.details) ? { details: env.details } : {}),
    });
    return { ok: false, error, headers: res.headers };
  }

  /**
   * Emits an instance event.
   * @param name event name
   * @param data payload
   * @param instance instance key
   */
  protected emit(name: SdkEvent['name'], data: Record<string, unknown>, instance?: string): void {
    this.events.emit({ name, data, ...(instance === undefined ? {} : { instance }) });
  }

  /**
   * Management readiness axis: `reauth_required` after a failed refresh (until a refresh succeeds),
   * otherwise `authenticated` when a token is present, else `anonymous`.
   */
  authState(): AuthState {
    if (this.reauthRequired) return 'reauth_required';
    return this.credential.getAccessToken() ? 'authenticated' : 'anonymous';
  }

  /** Last observed rate-limit state of this instance. */
  rateLimit(): RateLimitSnapshot {
    return this.limits.snapshot();
  }

  /**
   * Reports that this instance runs on the TS fallback engine (`console.sdk.fallback`, console-sdk.md §7).
   * @param data event payload
   */
  emitFallback(data: Record<string, unknown>): void {
    this.logger.info('console_sdk.fallback', data);
    this.emit('console.sdk.fallback', data, this.instanceKey);
  }

  /** Aborts in-flight requests; later calls fail with 9010. */
  dispose(): void {
    this.lifetime.abort();
    this.events.clear();
  }
}
