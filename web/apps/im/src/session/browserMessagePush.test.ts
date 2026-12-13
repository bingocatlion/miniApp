import { expect, it, onTestFinished, vi } from 'vitest';
import { AuthHostError } from '../auth/identityHost';
import { createBrowserMessagePush } from './browserMessagePush';

it('should pause the stale worker binding and reuse its version for explicit enrollment after reopening', async () => {
  const previous = '12345678-1234-4234-8234-123456789012';
  const expiresAt = new Date(Date.now() + 60_000).toISOString();
  let binding: { version: string; expiresAt: number } | null = { version: previous, expiresAt: Date.parse(expiresAt) };
  const closedNotification = vi.fn();
  const register = vi.fn();
  const workerProperty = Object.getOwnPropertyDescriptor(navigator, 'serviceWorker');
  Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: {
    register, getRegistration: vi.fn().mockResolvedValue({
      active: { state: 'activated' },
      pushManager: { subscribe: vi.fn().mockResolvedValue({ endpoint: 'https://push.example.test/reopened',
        toJSON: () => ({ keys: { p256dh: 'key', auth: 'secret' } }) }) },
      getNotifications: vi.fn().mockResolvedValue([{ tag: `im-push:${previous}`, close: closedNotification }]),
    }),
  } });
  vi.stubGlobal('isSecureContext', true);
  vi.stubGlobal('PushManager', class {});
  vi.stubGlobal('Notification', { permission: 'granted' });
  vi.stubGlobal('caches', { has: async () => true, open: async () => ({
    match: async () => binding ? Response.json(binding) : undefined,
    delete: async () => { binding = null; },
    put: async (_key: string, response: Response) => { binding = await response.json(); },
  }) });
  onTestFinished(() => {
    if (workerProperty) Object.defineProperty(navigator, 'serviceWorker', workerProperty);
    else Reflect.deleteProperty(navigator, 'serviceWorker');
    vi.unstubAllGlobals();
  });
  const publicKey = `B${'A'.repeat(86)}`;
  const request = vi.fn(async (operation) => {
    if (operation.action === 'status') return { publicKey, version: null, enabled: false };
    if (operation.previous !== previous) throw new AuthHostError('An earlier session still owns the subscription', 409);
    return { publicKey, version: operation.version, enabled: true };
  });
  const push = createBrowserMessagePush(request, async () => ({ deviceKeyRef: 'device', expiresAt }), () => true, 'reopen');

  expect((await push.prepare()).enabled).toBe(false);
  expect(binding).toEqual({ version: previous, expiresAt: 0 });
  expect(closedNotification).toHaveBeenCalled();
  const reopenedAgain = await push.prepare();
  expect(request.mock.calls.map(([operation]) => operation.action)).toEqual(['status', 'status']);
  expect(register).not.toHaveBeenCalled();

  await reopenedAgain.enable();

  const firstAttempt = request.mock.calls[2]![0];
  const retried = request.mock.calls[3]![0];
  expect(firstAttempt.previous).toBeNull();
  expect(retried).toEqual({ ...firstAttempt, previous });
  expect(binding).toEqual({ version: retried.version, expiresAt: Date.parse(expiresAt) });
});

it('should keep a newer local binding when an older push status response arrives late', async () => {
  const version = '12345678-1234-4234-8234-123456789012';
  const expiresAt = Date.now() + 60_000;
  const publicKey = `B${'A'.repeat(86)}`;
  let binding: { version: string; expiresAt: number } | null = null;
  const update = vi.fn(async (_key: string, response: Response) => { binding = await response.json(); });
  const close = vi.fn();
  const workerProperty = Object.getOwnPropertyDescriptor(navigator, 'serviceWorker');
  Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: {
    getRegistration: vi.fn().mockResolvedValue({
      pushManager: { getSubscription: vi.fn().mockResolvedValue({ endpoint: 'https://push.example.test/reopened' }) },
      getNotifications: vi.fn().mockResolvedValue([{ tag: `im-push:${version}`, close }]),
    }),
  } });
  vi.stubGlobal('caches', { has: async () => true, open: async () => ({
    match: async () => binding ? Response.json(binding) : undefined,
    delete: async () => { binding = null; },
    put: update,
  }) });
  onTestFinished(() => {
    if (workerProperty) Object.defineProperty(navigator, 'serviceWorker', workerProperty);
    else Reflect.deleteProperty(navigator, 'serviceWorker');
    vi.unstubAllGlobals();
  });
  let finishOldStatus!: () => void;
  const oldStatus = new Promise<{ publicKey: string; version: null; enabled: false }>((resolve) => {
    finishOldStatus = () => resolve({ publicKey, version: null, enabled: false });
  });
  const request = vi.fn().mockReturnValueOnce(oldStatus).mockResolvedValue({ publicKey, version, enabled: true });
  const push = createBrowserMessagePush(request, async () => null, () => true, 'late-status');

  const preparing = push.prepare();
  await vi.waitFor(() => expect(request).toHaveBeenCalledOnce());
  binding = { version, expiresAt };
  finishOldStatus();

  const prepared = await preparing;
  expect(binding).toEqual({ version, expiresAt });
  expect(prepared.enabled).toBe(true);
  expect(request.mock.calls).toEqual([[{ action: 'status' }], [{ action: 'status' }]]);
  expect(update).not.toHaveBeenCalled();
  expect(close).not.toHaveBeenCalled();
});

it('should keep a newer subscription when an earlier disable receipt arrives late', async () => {
  const oldVersion = '12345678-1234-4234-8234-123456789012';
  const newVersion = '22345678-1234-4234-8234-123456789012';
  const expiresAt = Date.now() + 60_000;
  const publicKey = `B${'A'.repeat(86)}`;
  let binding: { version: string; expiresAt: number } | null = { version: oldVersion, expiresAt };
  const unsubscribe = vi.fn().mockResolvedValue(true);
  const closeOld = vi.fn();
  const closeNew = vi.fn();
  const workerProperty = Object.getOwnPropertyDescriptor(navigator, 'serviceWorker');
  Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: {
    getRegistration: vi.fn().mockResolvedValue({
      pushManager: { getSubscription: vi.fn().mockResolvedValue({ unsubscribe }) },
      getNotifications: vi.fn().mockResolvedValue([{ tag: `im-push:${oldVersion}`, close: closeOld },
        { tag: `im-push:${newVersion}`, close: closeNew }]),
    }),
  } });
  vi.stubGlobal('isSecureContext', true);
  vi.stubGlobal('PushManager', class {});
  vi.stubGlobal('caches', { has: async () => true, open: async () => ({
    match: async () => binding ? Response.json(binding) : undefined,
    delete: async () => { binding = null; },
  }) });
  onTestFinished(() => {
    localStorage.removeItem('mp-im-push-opt-out:late-disable');
    if (workerProperty) Object.defineProperty(navigator, 'serviceWorker', workerProperty);
    else Reflect.deleteProperty(navigator, 'serviceWorker');
    vi.unstubAllGlobals();
  });
  let confirmDisable!: () => void;
  const receipt = new Promise<{ publicKey: string; version: string; enabled: boolean }>((resolve) => {
    confirmDisable = () => resolve({ publicKey, version: oldVersion, enabled: false });
  });
  const request = vi.fn().mockResolvedValueOnce({ publicKey, version: oldVersion, enabled: true }).mockReturnValueOnce(receipt);
  const current = await createBrowserMessagePush(request, async () => null, () => true, 'late-disable').prepare();

  const disabling = current.disable().catch((error: unknown) => error);
  await vi.waitFor(() => expect(request).toHaveBeenLastCalledWith({ action: 'disable', version: oldVersion }));
  binding = { version: newVersion, expiresAt };
  confirmDisable();

  const outcome = await disabling;
  expect(unsubscribe).not.toHaveBeenCalled();
  expect(binding).toEqual({ version: newVersion, expiresAt });
  expect(closeOld).toHaveBeenCalledOnce();
  expect(closeNew).not.toHaveBeenCalled();
  expect(outcome).toMatchObject({ status: 409 });
});

it('should leave an inactive enrollment untouched without starting the service worker', async () => {
  const register = vi.fn().mockResolvedValue({
    active: { state: 'activated' },
    pushManager: { getSubscription: vi.fn().mockResolvedValue(null) },
  });
  const workerProperty = Object.getOwnPropertyDescriptor(navigator, 'serviceWorker');
  Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: { register } });
  vi.stubGlobal('caches', {
    has: vi.fn().mockResolvedValue(false),
    open: vi.fn().mockResolvedValue({ match: vi.fn().mockResolvedValue(undefined) }),
  });
  onTestFinished(() => {
    if (workerProperty) Object.defineProperty(navigator, 'serviceWorker', workerProperty);
    else Reflect.deleteProperty(navigator, 'serviceWorker');
    vi.unstubAllGlobals();
  });
  const request = vi.fn().mockResolvedValue({ publicKey: `B${'A'.repeat(86)}`, version: null, enabled: false });

  const prepared = await createBrowserMessagePush(request, async () => null, () => true, 'inactive').prepare();

  expect(prepared.enabled).toBe(false);
  await prepared.disable();
  expect(request).toHaveBeenCalledExactlyOnceWith({ action: 'status' });
  expect(register).not.toHaveBeenCalled();
});

it('should keep the failed opt-out scoped to its browser account and reuse it after a new session', async () => {
  const version = '12345678-1234-4234-8234-123456789012';
  const publicKey = `B${'A'.repeat(86)}`;
  const unsubscribe = vi.fn().mockResolvedValue(true);
  const workerProperty = Object.getOwnPropertyDescriptor(navigator, 'serviceWorker');
  Object.defineProperty(navigator, 'serviceWorker', { configurable: true, value: {
    getRegistration: vi.fn().mockResolvedValue({
      getNotifications: async () => [],
      pushManager: { getSubscription: async () => ({ unsubscribe }) },
    }),
  } });
  vi.stubGlobal('caches', { has: async () => true, open: async () => ({
    match: async () => undefined, delete: async () => false,
  }) });
  onTestFinished(() => {
    localStorage.removeItem('mp-im-push-opt-out:original-account');
    if (workerProperty) Object.defineProperty(navigator, 'serviceWorker', workerProperty);
    else Reflect.deleteProperty(navigator, 'serviceWorker');
    vi.unstubAllGlobals();
  });
  const original = vi.fn().mockResolvedValueOnce({ publicKey, version, enabled: true }).mockRejectedValueOnce(new Error('lost receipt'));
  const inactive = { publicKey, version: null, enabled: false };
  const replacement = vi.fn().mockResolvedValue(inactive);
  const newSession = vi.fn().mockResolvedValueOnce(inactive).mockResolvedValueOnce({ publicKey, version, enabled: false });
  const first = await createBrowserMessagePush(original, async () => null, () => true, 'original-account').prepare();

  await expect(first.disable()).rejects.toThrow('lost receipt');
  const differentAccount = await createBrowserMessagePush(replacement, async () => null, () => true, 'other-account').prepare();
  await differentAccount.disable();
  expect(replacement).toHaveBeenCalledExactlyOnceWith({ action: 'status' });
  expect(unsubscribe).not.toHaveBeenCalled();

  const reopened = await createBrowserMessagePush(newSession, async () => null, () => true, 'original-account').prepare();
  await reopened.disable();
  expect(newSession).toHaveBeenLastCalledWith({ action: 'disable', version });
  expect(unsubscribe).toHaveBeenCalledOnce();
  const afterRetry = vi.fn().mockResolvedValue(inactive);
  const refreshed = await createBrowserMessagePush(afterRetry, async () => null, () => true, 'original-account').prepare();
  await refreshed.disable();
  expect(afterRetry).toHaveBeenCalledExactlyOnceWith({ action: 'status' });
});
