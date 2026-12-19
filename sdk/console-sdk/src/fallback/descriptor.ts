/**
 * Method descriptors: the only input the pipeline needs about a call (f8 design D1). Generated namespaces pass a
 * `MethodRef` (f1 `gen-sdk.mjs`); `revisioned` / `upload` are optional until the generator emits them.
 */
import { localError, LOCAL_ERROR_CODES } from '../errors.js';
import type { MethodRef } from '../generated/dev.js';

/** Console surface of an instance. `ops` talks to `/api/v1/admin` (console-sdk.md §11). */
export type Surface = 'dev' | 'tenant' | 'ops';

/** Path prefix of each surface (api-conventions.md §1). */
export const SURFACE_PREFIX: Readonly<Record<Surface, string>> = {
  dev: '/api/v1/dev',
  tenant: '/api/v1/tenant',
  ops: '/api/v1/admin',
};

/** Anonymous public prefix, callable from every surface. */
const PUBLIC_PREFIX = '/api/v1/public';
const API_ROOT = '/api/v1/';

/** A generated `MethodRef` plus the catalog flags the pipeline acts on. */
export interface MethodDescriptor extends MethodRef {
  /** catalog `revisioned`: mutations must carry `expected_revision` (pipeline step 3) */
  revisioned?: boolean;
  /** upload call: 10 min timeout instead of 30 s (multipart bodies are detected without this flag) */
  upload?: boolean;
}

/** Query values accepted in `opts.query`. */
export type QueryValue = string | number | boolean | undefined;

/**
 * True for methods that change state (every non-GET method; api-conventions.md §4 accepts `request_id` on all
 * of them).
 * @param d descriptor
 */
export function isMutation(d: Pick<MethodRef, 'method'>): boolean {
  return d.method !== 'GET';
}

/**
 * Resolves the absolute API path of a descriptor for a surface. Generated paths are already absolute
 * (`/api/v1/<surface>/…`); catalog-relative paths (`/apps`) get the surface prefix.
 * @param surface instance surface
 * @param d descriptor
 * @returns absolute path template
 * @throws ConsoleSdkError 9012 when the path belongs to another surface
 */
export function resolvePathTemplate(surface: Surface, d: Pick<MethodRef, 'path' | 'id'>): string {
  if (!d.path.startsWith(API_ROOT)) return `${SURFACE_PREFIX[surface]}${d.path.startsWith('/') ? '' : '/'}${d.path}`;
  const own = SURFACE_PREFIX[surface];
  const inside = (prefix: string): boolean => d.path === prefix || d.path.startsWith(`${prefix}/`);
  if (inside(own) || inside(PUBLIC_PREFIX)) return d.path;
  throw localError(LOCAL_ERROR_CODES.SurfaceDisabled, { method_id: d.id, surface });
}

/**
 * Builds the request URL: `baseUrl + /api/v1/{dev|tenant|admin} + path` with encoded path arguments and query.
 * @param baseUrl instance base URL (may carry a path prefix)
 * @param surface instance surface
 * @param d descriptor
 * @param pathArgs positional path arguments, in template order
 * @param query optional query parameters; undefined values are left out
 * @returns the URL
 * @throws ConsoleSdkError 1001 on a path argument count mismatch, 9012 on a foreign surface path
 */
export function buildUrl(
  baseUrl: string,
  surface: Surface,
  d: Pick<MethodRef, 'path' | 'id'>,
  pathArgs: readonly string[],
  query?: Readonly<Record<string, QueryValue>>,
): URL {
  const template = resolvePathTemplate(surface, d);
  const slots = template.match(/\{[A-Za-z_][A-Za-z0-9_]*\}/g) ?? [];
  if (slots.length !== pathArgs.length) {
    throw localError(1001, { method_id: d.id, expected_path_args: slots.length, got: pathArgs.length });
  }
  let i = 0;
  const path = template.replace(/\{[A-Za-z_][A-Za-z0-9_]*\}/g, () => encodeURIComponent(pathArgs[i++] ?? ''));
  const url = new URL(baseUrl.replace(/\/+$/, '') + path);
  for (const [k, v] of Object.entries(query ?? {})) if (v !== undefined) url.searchParams.append(k, String(v));
  return url;
}
