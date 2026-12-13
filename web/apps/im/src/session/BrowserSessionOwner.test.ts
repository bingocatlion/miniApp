import { expect, it, vi } from 'vitest';
import { BrowserSessionOwner } from './BrowserSessionOwner';

/** Controls a browser-boundary completion without timers or sleeps. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

it('should_acquire_ownership_before_authentication_and_hold_it_until_the_owner_has_closed_im', async () => {
  // given
  const events: string[] = [];
  const release = vi.fn(async () => { events.push('released'); });
  const owner = new BrowserSessionOwner(async (id) => { events.push(`lease:${id}`); return { release }; });
  // when
  const value = await owner.authenticate('device', async () => { events.push('authenticated'); return 'session'; });
  // then
  expect(value).toBe('session');
  expect(events).toEqual(['lease:device','authenticated']);
  await owner.release();
  expect(events).toEqual(['lease:device','authenticated','released']);
});

it('should_cancel_authentication_and_release_a_lease_that_arrives_after_the_page_has_closed', async () => {
  const acquired = deferred<{ release(): Promise<void> }>();
  const release = vi.fn(async () => {});
  const authenticate = vi.fn(async () => 'session');
  const owner = new BrowserSessionOwner(() => acquired.promise);
  const opening = owner.authenticate('device', authenticate);
  const cancelled = expect(opening).rejects.toThrow('登录已取消，请重试。');
  // when
  const closing = owner.release();
  acquired.resolve({ release });
  // then
  await cancelled; await closing;
  expect(authenticate).not.toHaveBeenCalled();
  expect(release).toHaveBeenCalledOnce();
});

it('should_release_ownership_after_failed_authentication_and_allow_a_retry', async () => {
  const release = vi.fn(async () => {});
  const acquire = vi.fn(async () => ({ release }));
  const owner = new BrowserSessionOwner(acquire);
  await expect(owner.authenticate('device', async () => { throw new Error('invalid credentials'); })).rejects.toThrow('invalid credentials');
  expect(release).toHaveBeenCalledOnce();
  expect(await owner.authenticate('device', async () => 'retried')).toBe('retried');
  await owner.release();
  expect(release).toHaveBeenCalledTimes(2);
});

it('should_reject_a_second_login_in_the_same_page_without_starting_another_authentication', async () => {
  const result = deferred<string>();
  const entered = deferred<void>();
  const release = vi.fn(async () => {});
  const acquire = vi.fn(async () => ({ release }));
  const owner = new BrowserSessionOwner(acquire);
  const opening = owner.authenticate('device', async () => { entered.resolve(); return result.promise; });
  await entered.promise;
  const second = vi.fn(async () => 'other session');
  await expect(owner.authenticate('device', second)).rejects.toThrow('当前页面已有登录或会话，请先退出。');
  expect(second).not.toHaveBeenCalled();
  expect(acquire).toHaveBeenCalledOnce();
  result.resolve('session'); await opening;
  await expect(owner.authenticate('device', second)).rejects.toThrow('当前页面已有登录或会话，请先退出。');
  await owner.release();
});

it('should_not_start_a_new_login_until_an_in_progress_release_has_finished', async () => {
  const owner = new BrowserSessionOwner(async () => ({ release: async () => {} }));
  const closing = owner.release();
  await expect(owner.authenticate('device', async () => 'session')).rejects.toThrow('登录正在结束，请稍后重试。');
  await closing;
  expect(await owner.authenticate('device', async () => 'session')).toBe('session');
  await owner.release();
});

it('should_wait_for_in_flight_authentication_before_releasing_and_discard_its_late_result', async () => {
  const result = deferred<string>();
  const entered = deferred<void>();
  const release = vi.fn(async () => {});
  const owner = new BrowserSessionOwner(async () => ({ release }));
  const opening = owner.authenticate('device', async () => { entered.resolve(); return result.promise; });
  await entered.promise;
  const cancelled = expect(opening).rejects.toThrow('登录已取消，请重试。');
  const closing = owner.release();
  expect(release).not.toHaveBeenCalled();
  result.resolve('late-session');
  await cancelled; await closing;
  expect(release).toHaveBeenCalledOnce();
});

it('should_not_contact_auth_when_lease_acquisition_fails_and_allow_a_later_retry', async () => {
  const release = vi.fn(async () => {});
  const acquire = vi.fn(async () => ({ release })).mockRejectedValueOnce(new Error('owned elsewhere'));
  const owner = new BrowserSessionOwner(acquire);
  const authenticate = vi.fn(async () => 'session');
  await expect(owner.authenticate('device', authenticate)).rejects.toThrow('owned elsewhere');
  expect(authenticate).not.toHaveBeenCalled();
  expect(release).not.toHaveBeenCalled();
  expect(await owner.authenticate('device', authenticate)).toBe('session');
  await owner.release();
  expect(release).toHaveBeenCalledOnce();
});

it('should_keep_the_device_after_a_rejected_registration_step_and_drain_a_later_step_before_release', async () => {
  const release = vi.fn(async () => {});
  const owner = new BrowserSessionOwner(async () => ({ release }));
  const unavailable = vi.fn(async () => 'unsupported');
  await expect(owner.continueAuthentication(unavailable)).rejects.toThrow('当前注册会话不可用');
  expect(unavailable).not.toHaveBeenCalled();
  await owner.authenticate('signup-device', async () => 'code queued');

  await expect(owner.continueAuthentication(async () => { throw new Error('wrong code'); })).rejects.toThrow('wrong code');
  expect(release).not.toHaveBeenCalled();
  const completed = deferred<string>();
  const started = deferred<void>();
  const next = owner.continueAuthentication(async () => { started.resolve(); return completed.promise; });
  await started.promise;
  const cancelled = expect(next).rejects.toThrow('登录已取消，请重试。');
  const closing = owner.release();
  expect(release).not.toHaveBeenCalled();
  completed.resolve('late registered session');
  await cancelled;
  await closing;
  expect(release).toHaveBeenCalledOnce();
});
