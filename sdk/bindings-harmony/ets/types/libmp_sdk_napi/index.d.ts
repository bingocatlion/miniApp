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
 * Runs on the ArkTS thread while an SDK blocking-pool thread awaits the result.
 * Return a JSON string, null / undefined, or a Promise resolving to one of those values.
 * A thrown error or Promise rejection with a numeric `code` is returned to the SDK.
 * Ports include secure_storage.*, path.resolve, path.to_virtual, device.sign and auth.consent.
 */
export type PortValue = string | null | undefined;
export type PortHandler = (port: string, reqJson: string) => PortValue | Promise<PortValue>;

/** One SDK instance (wraps an `MpSdkHandle*`). */
export interface NativeSdk {
  /** Routes one bridge call; resolves with the result JSON. `platformAppId` is cross-checked (1302). */
  bridgeInvoke(module: string, event: string, dataJson: string, platformAppId?: string): Promise<string>;
  /** Launch preparation; resolves with LaunchPlan JSON. */
  prepareLaunch(appId: string): Promise<string>;
  /** Binds a host account; resolves with the opaque app-session ID in JSON. */
  bindApp(appId: string, optionsJson: string): Promise<string>;
  /** Reads a live app-session snapshot; throws when the handle is no longer valid. */
  appSessionJson(sessionId: string): string;
  /** Invokes an IM command for an admitted host session. */
  appImInvoke(sessionId: string, requestJson: string): Promise<string>;
  /** Opens its committed message stream and returns a native subscription ID. */
  appImSubscribe(sessionId: string, callback: (eventJson: string) => void): number;
  /** Invokes a P2P command for an admitted host session. */
  appP2pInvoke(sessionId: string, requestJson: string): Promise<string>;
  /** Watches its application peer directory and returns a native subscription ID. */
  appP2pSubscribe(sessionId: string, callback: (eventJson: string) => void): number;
  /** Ends all bindings for this canonical app and optionally preserves local data. */
  unbindApp(appId: string, keepData: boolean): Promise<string>;
  /** Revokes the current host account's application bindings. */
  onHostLogout(): Promise<string>;
  /** Runs an authenticated native-account request for the current host instance. */
  nativeAccountInvoke(requestJson: string): Promise<string>;
  updateHostUserToken(token: string): Promise<string>;
  /** Stops the instance (idempotent); resolves with "{}". */
  shutdown(): Promise<string>;
  /** Subscribes to module events for a ticket; returns sub id, 0 when refused. */
  bridgeSubscribe(module: string, ticket: string, callback: (eventJson: string) => void): number;
  /** Idempotent; no event is delivered after it returns. */
  unsubscribe(subId: number): void;
  /** 0, 1302 (mismatch), 1001 (bad args) or 9010 (stopped). */
  verifyLaunchTicket(ticket: string, appId: string): number;
  /** Revokes exactly this ticket; returns 0 or a numeric SDK error. */
  closeLaunchTicket(ticket: string, appId: string): number;
  /** Current launch ticket of appId, or undefined. */
  ticketOf(appId: string): string | undefined;
  /** Readiness vector JSON. */
  readinessJson(): string;
  /** Releases the native instance (also done by GC finalization). */
  free(): void;
}

/** Creates an instance; throws NativeSdkError (code 1001, failJson = {code, error_key, ...}) on bad config. */
export const create: (configJson: string, portHandler?: PortHandler) => NativeSdk;
