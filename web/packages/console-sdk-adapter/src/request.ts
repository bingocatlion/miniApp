import { ConsoleSdkError, initConsoleSdk, isConsoleSdkError, isPendingApproval, localError } from '@mp/console-sdk';
import type { ConsoleSdk, ConsoleSdkOptions, CredentialProvider, PendingApproval, Surface } from '@mp/console-sdk';
import { mapSdkError, type MpFlatError } from './sdk-error';

export type FlatResult<T> =
  | { data: T; error: null; pendingApproval?: never }
  | { data: null; error: MpFlatError; pendingApproval?: never }
  | { data: null; error: null; pendingApproval: Pick<PendingApproval, 'approval_id'> };

export interface CreateMpApiOptions<S extends Surface> extends Omit<ConsoleSdkOptions, 'surface' | 'credential' | 'onUnauthorized'>, CredentialProvider {
  surface: S;
  logoutCodes?: readonly number[];
  modalLogoutCodes?: readonly number[];
  onLogout?: () => void;
  /** Displays the host's logout dialog and resolves when it closes. */
  onModalLogout?: (error: MpFlatError) => Promise<void>;
  isOnline?: () => boolean;
}

export interface MpApi<S extends Surface> {
  sdk: ConsoleSdk<S>;
  api: ConsoleSdk<S>['management'];
  flat<T>(call: () => Promise<T>): Promise<FlatResult<T>>;
}

const adapters = new WeakMap<ConsoleSdk<Surface>, MpApi<Surface>>();
const surfacePrefix = { dev: 'dev', tenant: 'tenant', ops: 'admin' };

/** Validates the configured gateway and removes the matching API surface suffix when present. */
function gatewayBaseUrl(input: string, surface: Surface): string {
  let url: URL;
  try {
    url = new URL(input.trim(), globalThis.location?.origin);
  } catch {
    throw localError(1001, { reason: 'invalid_console_api_base_url' });
  }
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password || url.search || url.hash) {
    throw localError(1001, { reason: 'invalid_console_api_base_url' });
  }

  const path = url.pathname.replace(/\/+$/, '');
  const apiSuffix = path.match(/\/api\/v1\/(dev|tenant|admin)$/);
  if (apiSuffix?.[1] && apiSuffix[1] !== surfacePrefix[surface]) {
    throw localError(1001, { reason: 'console_api_surface_mismatch', surface });
  }
  return url.origin + (apiSuffix ? path.slice(0, -apiSuffix[0].length) : path);
}

/** Normalizes expiry after the SDK has exhausted its refresh handling for a wrapped call. */
function terminalError(error: unknown): unknown {
  if (!isConsoleSdkError(error) || error.code !== 1101) return error;
  return new ConsoleSdkError({ code: 1102, requestId: error.requestId, httpStatus: error.httpStatus, cause: error });
}

/** Creates or reuses the adapter and auth effects belonging to the SDK instance. */
export async function createMpApi<S extends Surface>(options: CreateMpApiOptions<S>): Promise<MpApi<S>> {
  const {
    surface, baseUrl, getAccessToken, refresh, clear, onLogout, onModalLogout, isOnline,
    logoutCodes = [1102], modalLogoutCodes = [1200, 1301, 1303], ...sdkOptions
  } = options;
  const dialogs = new Set<number>();
  let signedOutToken: string | null | undefined;
  let refreshTokenAtStart: string | null = null;

  /** Invokes silent logout once for the credential that failed. */
  function signOut(token: string | null) {
    if (token === signedOutToken) return;
    signedOutToken = token;
    try {
      onLogout?.();
    } catch {
      // Keep the transport result available and allow another attempt to notify the host.
      signedOutToken = undefined;
    }
  }

  const sdk = await initConsoleSdk({
    ...sdkOptions,
    surface,
    baseUrl: gatewayBaseUrl(baseUrl, surface),
    credential: {
      getAccessToken,
      refresh() {
        refreshTokenAtStart = getAccessToken();
        return refresh();
      },
      clear
    },
    onUnauthorized() {
      const current = getAccessToken();
      if (current === refreshTokenAtStart || (current === null && signedOutToken !== refreshTokenAtStart)) {
        signOut(current);
      }
    }
  });
  const registered = adapters.get(sdk) as MpApi<S> | undefined;
  if (registered) return registered;

  /** Prevents repeat dialogs while the host displays a notice. */
  function showLogoutDialog(error: MpFlatError, token: string | null) {
    if (!onModalLogout || dialogs.has(error.code)) return;
    const { code } = error;
    dialogs.add(code);
    void Promise.resolve()
      .then(() => onModalLogout(error))
      .then(() => {
        if (getAccessToken() === token) signOut(token);
      })
      .finally(() => dialogs.delete(code))
      .catch(() => undefined);
  }

  /** Presents a generated SDK call as data, a localized error, or a pending approval. */
  async function flat<T>(call: () => Promise<T>): Promise<FlatResult<T>> {
    const token = getAccessToken();
    try {
      const data = await call();
      if (isPendingApproval(data)) {
        return { data: null, error: null, pendingApproval: { approval_id: data.approval_id } };
      }
      return { data, error: null };
    } catch (cause) {
      const error = mapSdkError(terminalError(cause), isOnline?.());
      if (token === getAccessToken() && error.code !== 1100) {
        if (logoutCodes.includes(error.code)) signOut(token);
        else if (modalLogoutCodes.includes(error.code)) showLogoutDialog(error, token);
      }
      return { data: null, error };
    }
  }

  const adapter = { sdk, api: sdk.management, flat };
  adapters.set(sdk, adapter);
  return adapter;
}
