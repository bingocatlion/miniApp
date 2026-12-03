/**
 * `@mp/console-sdk`: Owl console management SDK. Instances, errors and types; the generated namespaces are reached
 * through `sdk.management` (console-sdk.md §2).
 */
export { disposeAllConsoleSdks, getConsoleSdk, initConsoleSdk, instanceKey, listConsoleSdks } from './instance.js';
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
