/**
 * SDK instances and their registry (console-sdk.md §2, f8 design D3).
 *
 * [参: agent-code-platform/frontend/packages/sdk/src/services.impl.ts:35-37 `sdkInstances` /
 * `sdkInitializationPromises`, 95 `getSdkConfigKey`, 2440-2540 `initSdk` / `getSdkInstance` / `getSdkInstances`]
 * — kept: a keyed registry and de-duplicated concurrent init. Dropped: the "active instance" global and every
 * service that read it; the key is now `(surface, baseUrl, tenantId?)` and each instance owns its pipeline,
 * credential and RefreshGate, so two environments on one page never share state (P-ENV-ISO, CS-05).
 *
 * Engines: only the TS fallback exists until the wasm build lands (f8 tasks 9.x / f6). `engine:'auto'` therefore
 * resolves to `ts` and reports `console.sdk.fallback` once; `engine:'wasm'` fails with 9012.
 */
import type { CredentialProvider } from './credential.js';
import { localError, LOCAL_ERROR_CODES } from './errors.js';
import type { SdkEventListener } from './events.js';
import type { Surface } from './fallback/descriptor.js';
import { HttpClient, type AuthState } from './fallback/http-client.js';
import type { RateLimitSnapshot } from './fallback/rate-limit.js';
import { createDev } from './generated/dev.js';
import { createOps } from './generated/ops.js';
import { createTenant } from './generated/tenant.js';
import type { SdkLogger } from './logger.js';

/** Engine choice. */
export type EngineChoice = 'wasm' | 'ts' | 'auto';

/** Options of {@link initConsoleSdk}. */
export interface ConsoleSdkOptions {
  surface: Surface;
  /** origin (plus optional path prefix) of the API gateway; the surface prefix is added per call */
  baseUrl: string;
  credential: CredentialProvider;
  /** `Accept-Language`; defaults to `navigator.language` */
  locale?: string;
  /** ops only: default `X-Tenant-Id`; ignored (and not part of the key) on dev / tenant */
  tenantId?: string | null;
  /** default `auto` */
  engine?: EngineChoice;
  /** CDN location of the wasm build (used once the wasm engine exists) */
  wasmUrl?: string;
  /** refresh failed (ReauthRequired) */
  onUnauthorized?: () => void;
  /** instance events, including the init-time `console.sdk.fallback` */
  onEvent?: SdkEventListener;
  /** fetch implementation (tests, SSR) */
  fetch?: typeof fetch;
  logger?: SdkLogger;
}

/** Generated management namespace of a surface. */
export type ManagementOf<S extends Surface> = S extends 'dev'
  ? ReturnType<typeof createDev>
  : S extends 'tenant'
    ? ReturnType<typeof createTenant>
    : ReturnType<typeof createOps>;

/** Readiness vector of an instance. `realtime` stays undefined in the foundation build (CS-01). */
export interface ReadinessSnapshot {
  engine: 'wasm' | 'ts';
  foundation: 'ready' | 'disposed';
  management: AuthState;
  realtime: undefined;
}

/** One SDK instance. */
export interface ConsoleSdk<S extends Surface> {
  readonly surface: S;
  readonly engine: 'wasm' | 'ts';
  readonly baseUrl: string;
  /** registry key `(surface, baseUrl, tenantId?)` */
  readonly key: string;
  readonly tenantId: string | null;
  readonly management: ManagementOf<S>;
  /** realtime surface: not part of the foundation build */
  readonly realtime: undefined;
  readiness(): ReadinessSnapshot;
  /** ops only: switches `X-Tenant-Id` (and the registry key) */
  setTenant(tenantId: string | null): void;
  /** subscribe to instance events */
  on(listener: SdkEventListener): () => void;
  /** last observed RateLimit state */
  rateLimit(): RateLimitSnapshot;
  /** aborts in-flight calls, unregisters; later calls fail with 9010 */
  dispose(): Promise<void>;
}

const instances = new Map<string, ConsoleSdk<Surface>>();
const pending = new Map<string, Promise<ConsoleSdk<Surface>>>();

/**
 * Normalizes a base URL for keys and requests: trims whitespace and trailing slashes.
 * @param baseUrl base URL
 */
function normalizeBaseUrl(baseUrl: string): string {
  return baseUrl.trim().replace(/\/+$/, '');
}

/**
 * Registry key of an instance. `tenantId` is part of the key only on ops.
 * @param surface surface
 * @param baseUrl base URL
 * @param tenantId ops tenant
 * @returns `surface|baseUrl|tenant`
 */
export function instanceKey(surface: Surface, baseUrl: string, tenantId?: string | null): string {
  const tenant = surface === 'ops' && tenantId ? tenantId : '';
  return `${surface}|${normalizeBaseUrl(baseUrl)}|${tenant}`;
}

/**
 * Builds the generated management namespace over a pipeline.
 * @param surface surface
 * @param client pipeline
 */
function managementOf<S extends Surface>(surface: S, client: HttpClient): ManagementOf<S> {
  const ns = surface === 'dev' ? createDev(client.call) : surface === 'tenant' ? createTenant(client.call) : createOps(client.call);
  return ns as ManagementOf<S>;
}

/**
 * Picks the engine. No wasm build exists yet: `auto` → ts (fallback), `wasm` → 9012.
 * @param choice requested engine
 * @returns engine and whether it is a fallback
 */
function resolveEngine(choice: EngineChoice): { engine: 'ts'; fallback: boolean } {
  if (choice === 'wasm') throw localError(LOCAL_ERROR_CODES.SurfaceDisabled, { engine: 'wasm', reason: 'wasm_build_unavailable' });
  return { engine: 'ts', fallback: choice === 'auto' };
}

/**
 * Creates one instance (no registry interaction).
 * @param o options
 */
function createInstance<S extends Surface>(o: ConsoleSdkOptions & { surface: S }): ConsoleSdk<S> {
  const { engine, fallback } = resolveEngine(o.engine ?? 'auto');
  const surface = o.surface;
  const baseUrl = normalizeBaseUrl(o.baseUrl);
  let key = instanceKey(surface, baseUrl, o.tenantId);
  let disposed = false;
  const client = new HttpClient({
    surface,
    baseUrl,
    credential: o.credential,
    tenantId: surface === 'ops' ? (o.tenantId ?? null) : null,
    instanceKey: key,
    ...(o.locale === undefined ? {} : { locale: o.locale }),
    ...(o.fetch === undefined ? {} : { fetch: o.fetch }),
    ...(o.logger === undefined ? {} : { logger: o.logger }),
    ...(o.onUnauthorized === undefined ? {} : { onUnauthorized: o.onUnauthorized }),
    ...(o.onEvent === undefined ? {} : { onEvent: o.onEvent }),
  });
  const sdk: ConsoleSdk<S> = {
    surface,
    engine,
    baseUrl,
    get key() {
      return key;
    },
    get tenantId() {
      return client.tenantId;
    },
    management: managementOf(surface, client),
    realtime: undefined,
    readiness: () => ({ engine, foundation: disposed ? 'disposed' : 'ready', management: client.authState(), realtime: undefined }),
    setTenant(tenantId) {
      if (surface !== 'ops') throw localError(LOCAL_ERROR_CODES.SurfaceDisabled, { surface, reason: 'set_tenant_ops_only' });
      const next = instanceKey(surface, baseUrl, tenantId);
      if (next === key) return;
      const other = instances.get(next);
      if (other && other !== (sdk as ConsoleSdk<Surface>)) throw localError(1001, { reason: 'instance_exists', key: next });
      if (instances.get(key) === (sdk as ConsoleSdk<Surface>)) instances.delete(key);
      client.setTenant(tenantId);
      key = next;
      if (!disposed) instances.set(key, sdk as ConsoleSdk<Surface>);
    },
    on: (l) => client.on(l),
    rateLimit: () => client.rateLimit(),
    async dispose() {
      if (disposed) return;
      disposed = true;
      if (instances.get(key) === (sdk as ConsoleSdk<Surface>)) instances.delete(key);
      client.dispose();
    },
  };
  if (fallback) client.emitFallback({ surface, requested: o.engine ?? 'auto', reason: 'wasm_build_unavailable' });
  return sdk;
}

/**
 * Creates (or returns the registered) SDK instance for `(surface, baseUrl, tenantId?)`. Concurrent calls with the
 * same key share one initialization.
 * @param o options
 * @returns the instance
 * @throws ConsoleSdkError 9012 for `engine:'wasm'` (no wasm build yet)
 */
export async function initConsoleSdk<S extends Surface>(o: ConsoleSdkOptions & { surface: S }): Promise<ConsoleSdk<S>> {
  const key = instanceKey(o.surface, o.baseUrl, o.tenantId);
  const existing = instances.get(key);
  if (existing) return existing as unknown as ConsoleSdk<S>;
  const inflight = pending.get(key);
  if (inflight) return (await inflight) as unknown as ConsoleSdk<S>;
  const p = Promise.resolve().then(() => createInstance(o) as unknown as ConsoleSdk<Surface>);
  pending.set(key, p);
  try {
    const sdk = await p;
    instances.set(key, sdk);
    return sdk as unknown as ConsoleSdk<S>;
  } finally {
    pending.delete(key);
  }
}

/**
 * Looks up a registered instance.
 * @param surface surface
 * @param baseUrl base URL
 * @param tenantId ops tenant
 */
export function getConsoleSdk(surface: Surface, baseUrl: string, tenantId?: string | null): ConsoleSdk<Surface> | undefined {
  return instances.get(instanceKey(surface, baseUrl, tenantId));
}

/** All registered instances. */
export function listConsoleSdks(): ConsoleSdk<Surface>[] {
  return [...instances.values()];
}

/** Disposes every registered instance (logout of all environments, tests). */
export async function disposeAllConsoleSdks(): Promise<void> {
  await Promise.all([...instances.values()].map((s) => s.dispose()));
  instances.clear();
}
