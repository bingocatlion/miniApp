import type { AuthenticatedDeviceSession } from '../auth/identityHost';
import type { ConfirmedImScope, CurrentDeviceSession, DeviceManagement } from './scope';
import type { PrivateMessagingPort } from '../chat/contracts';
import type { BrowserMessagePush } from './browserMessagePush';
import type { BrowserCallAccess } from '../sdk/browserCallAccess';
export type { ConfirmedImScope } from './scope';

export interface ImRuntime {
  readonly privateMessaging?: PrivateMessagingPort;
  readCurrentDevice?(): Promise<CurrentDeviceSession | null>;
  readonly deviceManagement?: DeviceManagement;
  readonly browserPush?: BrowserMessagePush;
  readonly calls?: BrowserCallAccess;
  /** Rechecks the native account binding before exposing a newly opened runtime. */
  checkAuthorization?(): Promise<boolean>;
  /** Observes explicit authority loss when supplied by the account's runtime adapter. */
  subscribeAuthorizationLoss?(listener: () => void): () => void;
  /** Observes transient Wire2 connectivity for the already admitted account and device. */
  subscribeConnectivity?(scope: ConfirmedImScope, listener: (connected: boolean) => void): () => void;
  getConfirmedScope(): Promise<ConfirmedImScope | null>;
  close(): Promise<void>;
}

export type ImRuntimeFactory = (session: AuthenticatedDeviceSession) => Promise<ImRuntime>;
export type ImSessionSnapshot =
  | { phase: 'signed-out' | 'connecting' }
  | { phase: 'ready'; scope: ConfirmedImScope }
  | { phase: 'failed' | 'expired'; message: string };

/** Owns one browser account's authenticated IM runtime and observable connection state. */
export class ImSessionService {
  private snapshot: ImSessionSnapshot = { phase: 'signed-out' };
  private readonly listeners = new Set<() => void>();
  private generation = 0;
  private runtime: ImRuntime | null = null;
  private opening: Promise<void> | null = null;
  private stopAuthorization: (() => void) | null = null;
  private retiring: Promise<void> | null = null;
  /** Accepts the public SDK adapter as the session boundary. */
  constructor(private readonly factory: ImRuntimeFactory) {}

  /** Observes immutable state changes and returns an unsubscribe callback. */
  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  /** Reads the current immutable view snapshot. */
  getSnapshot = (): ImSessionSnapshot => this.snapshot;

  /** Provides application ports only while this account has a confirmed ready runtime. */
  getRuntime(): ImRuntime | null { return this.snapshot.phase === 'ready' ? this.runtime : null; }

  /** Publishes a complete state transition to registered views. */
  private publish(snapshot: ImSessionSnapshot): void {
    this.snapshot = snapshot;
    for (const listener of this.listeners) listener();
  }

  /** Opens IM and waits for the server-confirmed scope before showing ready. */
  connect(session: AuthenticatedDeviceSession): Promise<void> {
    const generation = ++this.generation;
    this.publish({ phase: 'connecting' });
    this.opening = this.open(session, generation);
    return this.opening;
  }

  /** Finishes only the opening that still owns this account generation. */
  private async open(session: AuthenticatedDeviceSession, generation: number): Promise<void> {
    let runtime: ImRuntime | undefined;
    let scope: ConfirmedImScope | null;
    let authorized = true;
    try {
      runtime = await this.factory(session);
      scope = await runtime.getConfirmedScope();
      if (scope && generation === this.generation && runtime.checkAuthorization) {
        authorized = await runtime.checkAuthorization();
      }
    } catch {
      await this.fail(runtime, generation);
      return;
    }
    if (generation !== this.generation) { await runtime.close(); return; }
    if (!scope) {
      await this.fail(runtime, generation);
      return;
    }
    const confirmedRuntime = runtime;
    this.runtime = confirmedRuntime;
    if (!authorized) {
      this.expire(confirmedRuntime, generation);
      return;
    }
    try {
      const stop = confirmedRuntime.subscribeAuthorizationLoss?.(() => this.expire(confirmedRuntime, generation));
      if (generation !== this.generation || this.runtime !== confirmedRuntime) { stop?.(); return; }
      this.stopAuthorization = stop ?? null;
    } catch {
      if (generation === this.generation && this.runtime === confirmedRuntime) {
        this.runtime = null;
        await this.fail(confirmedRuntime, generation);
      }
      return;
    }
    this.publish({ phase: 'ready', scope });
  }

  /** Removes account ports immediately and closes a runtime whose Auth authority is no longer valid. */
  private expire(runtime: ImRuntime, generation: number): void {
    if (generation !== this.generation || runtime !== this.runtime) return;
    ++this.generation;
    this.stopAuthorization?.(); this.stopAuthorization = null;
    this.runtime = null;
    this.publish({ phase: 'expired', message: '登录状态已失效，请重新登录。' });
    this.retiring = runtime.close();
    void this.retiring.catch(() => console.debug('im_expired_runtime_cleanup_failed'));
  }

  /** Releases failed resources and publishes a credential-free error for the current account. */
  private async fail(runtime: ImRuntime | undefined, generation: number): Promise<void> {
    try { await runtime?.close(); }
    finally {
      if (generation === this.generation) this.publish({ phase: 'failed', message: 'IM 连接失败，请重试。' });
    }
  }

  /** Closes this account and prevents a pending opening from becoming visible. */
  async close(): Promise<void> {
    ++this.generation;
    this.stopAuthorization?.(); this.stopAuthorization = null;
    this.publish({ phase: 'signed-out' });
    const runtime = this.runtime;
    this.runtime = null;
    await this.opening;
    await this.retiring;
    await runtime?.close();
    this.retiring = null;
    this.opening = null;
  }
}
