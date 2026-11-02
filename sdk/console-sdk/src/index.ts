/**
 * `@mp/console-sdk`: Owl console management SDK. Instances, errors and types; the generated namespaces are reached
 * through `sdk.management` (console-sdk.md §2).
 */
export { disposeAllConsoleSdks, getConsoleSdk, initConsoleSdk, instanceKey, listConsoleSdks } from './instance';
export type { ConsoleSdk, ConsoleSdkOptions, EngineChoice, ManagementOf, ReadinessSnapshot } from './instance';
export type { CredentialProvider } from './credential';
export { ConsoleSdkError, isConsoleSdkError, isPendingApproval, LOCAL_ERROR_CODES, localError, retryClassOf, toUserMessage } from './errors';
export type { ConsoleSdkErrorInit, PendingApproval, RetryClass } from './errors';
export type { SdkEvent, SdkEventListener, SdkEventName } from './events';
export { noopLogger, redactHeaders } from './logger';
export type { LogFields, SdkLogger } from './logger';
export { uuidv7 } from './ids';
export { SDK_VERSION } from './version';
export type { Surface } from './fallback/descriptor';
export type { ConsoleCallOptions } from './fallback/http-client';
export type { RateLimitSnapshot } from './fallback/rate-limit';
export { ERROR_CODES } from './generated/error-codes';
export { PERM, ALL_PERMISSION_CODES } from './generated/permissions';
export type { PermissionCode } from './generated/permissions';
