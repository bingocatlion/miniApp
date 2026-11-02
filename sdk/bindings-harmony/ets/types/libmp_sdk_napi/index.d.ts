/**
 * Owl SDK NAPI module `libmp_sdk_napi.so` (sdk/bindings-harmony/napi/mp_sdk_napi.cpp).
 *
 * All JSON is UTF-8 text. Async methods return immediately; their Promise settles on the ArkTS
 * thread. Rejections are `NativeSdkError`.
 */

/** Rejection / throw value: numeric SDK code plus the SDK error body (bridge fail body for bridgeInvoke). */
export interface NativeSdkError extends Error {
  code: number;
  failJson: string;
}

/**
 * Synchronous host Port handler, called on the ArkTS thread while an SDK blocking-pool thread waits.
 * Return a JSON string, or null / undefined for "no value". Throw an Error with numeric `code` to fail.
 * Ports: secure_storage.get | secure_storage.put | secure_storage.delete | path.resolve | path.to_virtual.
 */
export type PortHandler = (port: string, reqJson: string) => string | null | undefined;

/** One SDK instance (wraps an `MpSdkHandle*`). */
export interface NativeSdk {
  /** Routes one bridge call; resolves with the result JSON. `platformAppId` is cross-checked (1302). */
  bridgeInvoke(module: string, event: string, dataJson: string, platformAppId?: string): Promise<string>;
  /** Launch preparation; resolves with LaunchPlan JSON. */
  prepareLaunch(appId: string): Promise<string>;
  /** Stops the instance (idempotent); resolves with "{}". */
  shutdown(): Promise<string>;
  /** Subscribes to module events for a ticket; returns sub id, 0 when refused. */
  bridgeSubscribe(module: string, ticket: string, callback: (eventJson: string) => void): number;
  /** Idempotent; no event is delivered after it returns. */
  unsubscribe(subId: number): void;
  /** 0, 1302 (mismatch), 1001 (bad args) or 9010 (stopped). */
  verifyLaunchTicket(ticket: string, appId: string): number;
  /** Current launch ticket of appId, or undefined. */
  ticketOf(appId: string): string | undefined;
  /** Readiness vector JSON. */
  readinessJson(): string;
  /** Releases the native instance (also done by GC finalization). */
  free(): void;
}

/** Creates an instance; throws NativeSdkError (code 1001, failJson = {code, error_key, ...}) on bad config. */
export const create: (configJson: string, portHandler?: PortHandler) => NativeSdk;
