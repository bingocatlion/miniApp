import { expect, it, vi } from 'vitest';
import { acquireBrowserSessionLease } from './browserSessionLease';

it('should_keep_the_device_lock_until_its_owner_releases_it', async () => {
  // given: only the browser Web Locks boundary is replaced.
  let closed = false;
  const request = vi.fn(async (_name, _options, action) => {
    try { await action({ name: 'device-lock', mode: 'exclusive' }); } finally { closed = true; }
  });
  const locks = { request } as unknown as LockManager;
  // when
  const lease = await acquireBrowserSessionLease('device-fixture', locks);
  // then
  expect(closed).toBe(false);
  await lease.release();
  expect(closed).toBe(true);
  expect(request).toHaveBeenCalledWith('mp-im-active-device-v1:device-fixture', { mode: 'exclusive', ifAvailable: true }, expect.any(Function));
});

it('should_reject_immediately_when_another_tab_owns_the_device_without_waiting_or_stealing', async () => {
  const locks = { request: vi.fn(async (_name, _options, action) => action(null)) } as unknown as LockManager;
  await expect(acquireBrowserSessionLease('device-fixture', locks)).rejects.toThrow('消息已在同一浏览器的其他标签页打开，请先在该页面退出。');
});
