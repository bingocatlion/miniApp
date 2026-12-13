import { expect, it, vi } from 'vitest';
import { ImSessionService } from './ImSessionService';
import type { ConfirmedImScope, ImRuntime } from './ImSessionService';
import type { AuthenticatedDeviceSession } from '../auth/identityHost';

const session: AuthenticatedDeviceSession = {
  deviceId: 'browser-device', deviceKeyRef: 'fixture-device-key', deviceSession: 'mpdv_fixture', expiresIn: 60, userRef: 'mp_usr_alice',
  signer: { publicKey: new Uint8Array(32), sign: async () => new Uint8Array(64) }, noisePrivateKey: new Uint8Array(32),
};

it('should_prevent_chat_from_becoming_ready_when_native_authority_was_revoked_during_initial_connection', async () => {
  // given: the SDK confirms the Wire2 scope, but its native device session is no longer authorized.
  const runtime = {
    getConfirmedScope: async () => ({ appId: '901', userId: '42', deviceRef: 'device' }),
    checkAuthorization: vi.fn(async () => false),
    subscribeAuthorizationLoss: vi.fn(),
    close: vi.fn(async () => {}),
  };
  const service = new ImSessionService(async () => runtime);
  const phases: string[] = [];
  service.subscribe(() => phases.push(service.getSnapshot().phase));

  // when
  await service.connect(session);

  // then
  expect(phases).toEqual(['connecting', 'expired']);
  expect(service.getRuntime()).toBeNull();
  expect(runtime.checkAuthorization).toHaveBeenCalledOnce();
  expect(runtime.subscribeAuthorizationLoss).not.toHaveBeenCalled();
  expect(runtime.close).toHaveBeenCalledOnce();
  await service.close();
});

it('should_wait_for_initial_authority_and_discard_its_result_when_the_account_signs_out', async () => {
  // given
  const began = deferred<void>();
  const authority = deferred<boolean>();
  const runtime = {
    getConfirmedScope: async () => ({ appId: '901', userId: '42', deviceRef: 'device' }),
    checkAuthorization: () => { began.resolve(); return authority.promise; },
    subscribeAuthorizationLoss: vi.fn(),
    close: vi.fn(async () => {}),
  };
  const service = new ImSessionService(async () => runtime);
  const phases: string[] = [];
  service.subscribe(() => phases.push(service.getSnapshot().phase));
  const connecting = service.connect(session);
  await began.promise;
  expect(service.getRuntime()).toBeNull();

  // when
  const closing = service.close();
  authority.resolve(true);
  await Promise.all([connecting, closing]);

  // then
  expect(phases).toEqual(['connecting', 'signed-out']);
  expect(runtime.close).toHaveBeenCalledOnce();
  expect(runtime.subscribeAuthorizationLoss).not.toHaveBeenCalled();
});

it('should_allow_the_same_account_to_retry_when_initial_authority_is_temporarily_unavailable', async () => {
  // given: failure to reach Auth is neither permission nor a definitive revocation.
  const confirmed = { appId: '901', userId: '42', deviceRef: 'device' };
  const first = {
    getConfirmedScope: async () => confirmed,
    checkAuthorization: vi.fn(async () => { throw new Error('temporary transport failure'); }),
    close: vi.fn(async () => {}),
  };
  const second = {
    getConfirmedScope: async () => confirmed,
    checkAuthorization: vi.fn(async () => true),
    close: vi.fn(async () => {}),
  };
  const service = new ImSessionService(vi.fn().mockResolvedValueOnce(first).mockResolvedValueOnce(second));
  await service.connect(session);
  expect(service.getSnapshot()).toEqual({ phase: 'failed', message: 'IM 连接失败，请重试。' });
  expect(service.getRuntime()).toBeNull();
  expect(first.close).toHaveBeenCalledOnce();

  // when
  await service.connect(session);

  // then
  expect(service.getSnapshot()).toEqual({ phase: 'ready', scope: confirmed });
  expect(service.getRuntime()).toBe(second);
  await service.close();
  expect(second.close).toHaveBeenCalledOnce();
});

it('should_clear_the_ready_runtime_and_close_it_when_its_authority_is_revoked', async () => {
  let revoke = () => {};
  const stop = vi.fn();
  const runtime: ImRuntime = {
    getConfirmedScope: async () => ({appId:'901',userId:'42',deviceRef:'device'}),close:vi.fn(async () => {}),
    subscribeAuthorizationLoss: (listener) => { revoke = listener; return stop; },
  };
  const service = new ImSessionService(async () => runtime);
  await service.connect(session);
  // when
  revoke();
  // then
  expect(service.getSnapshot()).toEqual({phase:'expired',message:'登录状态已失效，请重新登录。'});
  expect(service.getRuntime()).toBeNull();
  expect(stop).toHaveBeenCalledOnce();
  expect(runtime.close).toHaveBeenCalledOnce();
  await service.close();
});

it('should_never_publish_ready_when_authority_loss_is_reported_during_observer_registration', async () => {
  const stop = vi.fn();
  const runtime: ImRuntime = {getConfirmedScope:async()=>({appId:'901',userId:'42',deviceRef:'device'}),close:vi.fn(async()=>{}),
    subscribeAuthorizationLoss: (listener) => { listener(); return stop; }};
  const service = new ImSessionService(async()=>runtime);
  const phases: string[] = [];
  service.subscribe(() => phases.push(service.getSnapshot().phase));
  await service.connect(session);
  expect(phases).toEqual(['connecting','expired']);
  expect(stop).toHaveBeenCalledOnce();
  expect(service.getRuntime()).toBeNull();
  await service.close();
});

it('should_ignore_old_authority_callbacks_after_logout_and_another_account_has_connected', async () => {
  let oldRevoke = () => {};
  const previous: ImRuntime = {getConfirmedScope:async()=>({appId:'901',userId:'42',deviceRef:'device'}),close:vi.fn(async()=>{}),
    subscribeAuthorizationLoss: (listener) => { oldRevoke = listener; return () => {}; }};
  const current: ImRuntime = {getConfirmedScope:async()=>({appId:'901',userId:'43',deviceRef:'device'}),close:vi.fn(async()=>{})};
  const factory = vi.fn().mockResolvedValueOnce(previous).mockResolvedValueOnce(current);
  const service = new ImSessionService(factory);
  await service.connect(session); await service.close(); await service.connect({...session,userRef:'mp_usr_carol'});
  oldRevoke();
  expect(service.getSnapshot()).toEqual({phase:'ready',scope:{appId:'901',userId:'43',deviceRef:'device'}});
  expect(current.close).not.toHaveBeenCalled();
  await service.close();
});

it('should_wait_for_revoked_runtime_teardown_before_completing_account_cleanup', async () => {
  let revoke = () => {};
  const teardown = deferred<void>();
  const runtime: ImRuntime = {getConfirmedScope:async()=>({appId:'901',userId:'42',deviceRef:'device'}),close:vi.fn(()=>teardown.promise),
    subscribeAuthorizationLoss: (listener) => { revoke = listener; return () => {}; }};
  const service = new ImSessionService(async()=>runtime);
  await service.connect(session); revoke();
  let finished = false;
  const closing = service.close().then(() => { finished = true; });
  await Promise.resolve();
  expect(finished).toBe(false);
  teardown.resolve(); await closing;
  expect(finished).toBe(true);
  expect(runtime.close).toHaveBeenCalledOnce();
});

it('should_close_the_runtime_and_fail_safely_when_authority_observation_cannot_start', async () => {
  const runtime: ImRuntime = {getConfirmedScope:async()=>({appId:'901',userId:'42',deviceRef:'device'}),close:vi.fn(async()=>{}),
    subscribeAuthorizationLoss: () => { throw new Error('private observer failure'); }};
  const service = new ImSessionService(async()=>runtime);
  await expect(service.connect(session)).resolves.toBeUndefined();
  expect(service.getSnapshot()).toEqual({phase:'failed',message:'IM 连接失败，请重试。'});
  expect(service.getRuntime()).toBeNull();
  expect(runtime.close).toHaveBeenCalledOnce();
  await service.close();
});

/** Gives tests explicit control over the asynchronous SDK boundary. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

it('should_show_ready_only_after_the_sdk_confirms_the_complete_scope', async () => {
  // given
  const scope = deferred<ConfirmedImScope | null>();
  const runtime: ImRuntime = { getConfirmedScope: () => scope.promise, close: vi.fn(async () => {}) };
  const service = new ImSessionService(async () => runtime);
  // when
  const connecting = service.connect(session);
  // then
  expect(service.getSnapshot()).toEqual({ phase: 'connecting' });
  scope.resolve({ appId: '901', userId: '9007199254740993', deviceRef: 'device_confirmed' });
  await connecting;
  expect(service.getSnapshot()).toEqual({ phase: 'ready', scope: { appId: '901', userId: '9007199254740993', deviceRef: 'device_confirmed' } });
});

it('should_discard_and_close_an_opening_that_finishes_after_logout', async () => {
  // given
  const opening = deferred<ImRuntime>();
  const runtime: ImRuntime = { getConfirmedScope: async () => ({ appId: '901', userId: '42', deviceRef: 'device_confirmed' }), close: vi.fn(async () => {}) };
  const service = new ImSessionService(() => opening.promise);
  const connecting = service.connect(session);
  // when
  const closing = service.close();
  opening.resolve(runtime);
  await Promise.all([closing, connecting]);
  // then
  expect(service.getSnapshot()).toEqual({ phase: 'signed-out' });
  expect(runtime.close).toHaveBeenCalledOnce();
});

it('should_fail_closed_when_the_sdk_has_no_authenticated_scope', async () => {
  // given
  const runtime: ImRuntime = { getConfirmedScope: async () => null, close: vi.fn(async () => {}) };
  const service = new ImSessionService(async () => runtime);
  // when
  await service.connect(session);
  // then
  expect(service.getSnapshot()).toEqual({ phase: 'failed', message: 'IM 连接失败，请重试。' });
  expect(runtime.close).toHaveBeenCalledOnce();
});

it('should_publish_a_safe_failure_when_the_sdk_rejects_connection', async () => {
  // given
  const service = new ImSessionService(async () => { throw new Error('mpdv_private_fixture'); });
  // when
  await service.connect(session);
  // then
  expect(service.getSnapshot()).toEqual({ phase: 'failed', message: 'IM 连接失败，请重试。' });
  await service.close();
  expect(service.getSnapshot()).toEqual({ phase: 'signed-out' });
});

it('should_notify_views_of_connection_and_logout_then_allow_unsubscription', async () => {
  // given
  const runtime: ImRuntime = { getConfirmedScope: async () => ({ appId: '901', userId: '42', deviceRef: 'device_confirmed' }), close: vi.fn(async () => {}) };
  const service = new ImSessionService(async () => runtime);
  const phases: string[] = [];
  const unsubscribe = service.subscribe(() => phases.push(service.getSnapshot().phase));
  // when
  await service.connect(session);
  await service.close();
  unsubscribe();
  await service.close();
  // then
  expect(phases).toEqual(['connecting', 'ready', 'signed-out']);
});
