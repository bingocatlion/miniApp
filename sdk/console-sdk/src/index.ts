/**
 * `@mp/console-sdk`: Owl console management SDK. Instances, errors and types; the generated namespaces are reached
 * through `sdk.management` (console-sdk.md §2).
 */
import { createDev } from './generated/dev.js';
import { createTenant } from './generated/tenant.js';
import { createOps } from './generated/ops.js';
import { initSurface } from './instance.js';
import type { ConsoleSdkOptions, ManagementFactory } from './instance.js';
import type { Surface } from './fallback/descriptor.js';

const factories: { [S in Surface]: ManagementFactory<S> } = { dev: createDev, tenant: createTenant, ops: createOps };

/** Initializes the selected management surface using the shared registry. */
export function initConsoleSdk<S extends Surface>(options: ConsoleSdkOptions & { surface: S }) {
  return initSurface<S>(options, factories[options.surface]);
}

export { disposeAllConsoleSdks, getConsoleSdk, instanceKey, listConsoleSdks } from './instance.js';
export type { ConsoleSdk, ConsoleSdkOptions, EngineChoice, ManagementOf, ReadinessSnapshot } from './instance.js';
export type { CredentialProvider } from './credential.js';
export { ConsoleSdkError, isConsoleSdkError, isPendingApproval, LOCAL_ERROR_CODES, localError, retryClassOf, toUserMessage } from './errors.js';
export type { ConsoleSdkErrorInit, PendingApproval, RetryClass } from './errors.js';
export type { SdkEvent, SdkEventListener, SdkEventName } from './events.js';
export { noopLogger, redactHeaders } from './logger.js';
export type { LogFields, SdkLogger } from './logger.js';
export { uuidv7 } from './ids.js';
export { SDK_VERSION } from './version.js';
export type { Surface } from './fallback/descriptor.js';
export type { ConsoleCallOptions } from './fallback/http-client.js';
export type { RateLimitSnapshot } from './fallback/rate-limit.js';
export { ERROR_CODES } from './generated/error-codes.js';
export { PERM, ALL_PERMISSION_CODES } from './generated/permissions.js';
export type { PermissionCode } from './generated/permissions.js';
export type * from './generated/types.js';
export { readConsoleAccessToken, readConsoleMfaSetup, readConsoleTokens } from './console-auth.js';
export type { ConsoleLoginInput, ConsoleMfaChallenge, ConsoleMfaProof, ConsoleMfaSetup, ConsoleProfile, ConsoleSessionTokens } from './console-auth.js';
export { mapSdkError } from './sdk-error.js';
export type { MpErrorState, MpFlatError } from './sdk-error.js';
