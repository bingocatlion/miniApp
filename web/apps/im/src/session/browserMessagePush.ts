import type { BrowserPushRequest, BrowserPushState, NativeSessionInspection } from '../auth/httpAuthDeviceSessionHost';
import { AuthHostError } from '../auth/identityHost';

const pushCache = 'mp-im-push-v1';
const subscriptionLock = `${pushCache}:subscription`;
const bindingUrl = () => new URL('/im/push-binding', location.origin).href;
const workerScope = '/im/';

export interface PreparedBrowserPush {
  enabled: boolean;
  enable(): Promise<void>;
  disable(): Promise<void>;
}

export interface BrowserMessagePush {
  prepare(): Promise<PreparedBrowserPush>;
}

/** Indicates that the browser declined the Push API subscription request. */
export class BrowserPushPermissionDenied extends Error {}

interface StoredPushBinding { version: string; expiresAt: number }

/** Opens an existing binding cache without creating it during login. */
async function bindingCache(): Promise<Cache | null> {
  return await caches.has(pushCache) ? caches.open(pushCache) : null;
}

/** Serializes Web Push work that needs the same browser resource across tabs. */
async function withPushLock<T>(update: () => Promise<T>, lock = pushCache): Promise<T> {
  return navigator.locks ? await navigator.locks.request(lock, update) : update();
}

/** Reads only the locally stored version and authorization expiry. */
async function readBinding(cache: Cache | null): Promise<StoredPushBinding | null> {
  try {
    const data = await (await cache?.match(bindingUrl()))?.json() as Partial<StoredPushBinding> | undefined;
    return typeof data?.version === 'string' && typeof data.expiresAt === 'number' ? { version: data.version, expiresAt: data.expiresAt } : null;
  } catch { return null; }
}

/** Applies a notification click under the same lock used to arm and disarm its subscription. */
export async function handleCurrentPush(version: string, apply: () => boolean): Promise<boolean> {
  if (!('caches' in globalThis)) return false;
  try {
    return await withPushLock(async () => {
      const local = await readBinding(await bindingCache());
      return !!local && local.version === version && Number.isFinite(local.expiresAt)
        && local.expiresAt > Date.now() && apply();
    });
  } catch { return false; }
}

/** Rejects changes to a binding that another tab has replaced. */
async function cacheForVersion(version: string): Promise<Cache | null> {
  const cache = await bindingCache();
  const local = await readBinding(cache);
  if (local && local.version !== version) throw new AuthHostError('Browser subscription changed', 409);
  return cache;
}

/** Reports genuine closed-page push support before the runtime presents the opt-in. */
export function supportsBrowserPush(): boolean {
  return globalThis.isSecureContext && 'serviceWorker' in navigator && 'PushManager' in globalThis && 'caches' in globalThis;
}

/** Disarms delayed notifications for an explicit logout or observed loss of authorization. */
export async function disarmBrowserPush(): Promise<void> {
  if (!supportsBrowserPush()) return;
  await withPushLock(async () => {
    const cache = await bindingCache();
    if (!cache) return;
    await cache.delete(bindingUrl());
    await closePushNotifications(await navigator.serviceWorker.getRegistration(workerScope));
  });
}

/** Closes notifications created by the independent IM worker. */
async function closePushNotifications(registration?: ServiceWorkerRegistration, version?: string): Promise<void> {
  const tag = version ? `im-push:${version}` : undefined;
  for (const notification of await registration?.getNotifications(tag ? { tag } : undefined) ?? []) {
    if (tag ? notification.tag === tag : notification.tag.startsWith('im-push:')) notification.close();
  }
}

/** Waits for the particular worker registration without depending on the current page's scope. */
async function readyWorker(): Promise<ServiceWorkerRegistration> {
  const registration = await navigator.serviceWorker.register('/im-push-worker.js', { scope: workerScope });
  if (registration.active?.state === 'activated') return registration;
  const candidate = registration.installing ?? registration.waiting ?? registration.active;
  if (!candidate) throw new Error('Browser notification worker is unavailable');
  await new Promise<void>((resolve, reject) => {
    const timer = setTimeout(() => finish(new Error('Browser notification worker timed out')), 5000);
    /** Releases the registration observer when it reaches a final state. */
    function finish(error?: Error): void {
      clearTimeout(timer);
      candidate?.removeEventListener('statechange', update);
      if (error) reject(error);
      else resolve();
    }
    /** Resolves after an active worker can handle PushEvent. */
    function update(): void {
      if (candidate?.state === 'activated') finish();
      if (candidate?.state === 'redundant') finish(new Error('Browser notification worker failed'));
    }
    candidate.addEventListener('statechange', update);
    update();
  });
  return registration;
}

/** Converts the server's unpadded base64url VAPID point into a PushManager application key. */
function applicationServerKey(publicKey: string): ArrayBuffer {
  return Uint8Array.from(atob(publicKey.replaceAll('-', '+').replaceAll('_', '/')), (byte) => byte.charCodeAt(0)).buffer;
}

/** Reads enrollment without starting a worker until the user chooses to enable notifications. */
export function createBrowserMessagePush(
  request: (operation: BrowserPushRequest) => Promise<BrowserPushState>,
  inspect: () => Promise<NativeSessionInspection | null>,
  running: () => boolean,
  scopeKey: string,
): BrowserMessagePush {
  const retryKey = `mp-im-push-opt-out:${scopeKey}`;

  /** Recovers the opted-out version after the browser has obtained a fresh Auth session. */
  function pendingOptOut(): string | null {
    try { return localStorage.getItem(retryKey); }
    catch { return null; }
  }

  /** Saves only the version, scoped to the app, account and browser device key. */
  function persistOptOut(version: string | null): void {
    try {
      if (version) localStorage.setItem(retryKey, version);
      else localStorage.removeItem(retryKey);
    } catch { console.debug('im_push_opt_out_version_unavailable'); }
  }

  /** Rechecks status when the shared binding changes during the request. */
  async function readEnrollment() {
    while (running()) {
      const observed = await readBinding(await bindingCache());
      const state = await request({ action: 'status' });
      const enrollment = await withPushLock(async () => {
        const cache = await bindingCache();
        const local = await readBinding(cache);
        if (!running()) throw new Error('The browser session ended');
        const armed = state.enabled && !!local && state.version === local.version && local.expiresAt > Date.now();
        if (!armed && (observed?.version !== local?.version || observed?.expiresAt !== local?.expiresAt)) return null;
        const priorVersion = state.version === null ? local?.version : undefined;
        if (cache && local && !armed) {
          if (priorVersion) await cache.put(bindingUrl(), Response.json({ version: priorVersion, expiresAt: 0 }));
          else await cache.delete(bindingUrl());
        }
        return { state, armed, priorVersion, staleVersion: armed ? undefined : local?.version, hasCache: !!cache };
      });
      if (enrollment) return enrollment;
    }
    throw new Error('The browser session ended');
  }

  return {
    async prepare(): Promise<PreparedBrowserPush> {
      const { state: current, armed, priorVersion, staleVersion, hasCache } = await readEnrollment();
      let state = current;
      let attempt: string | null = null;
      let registration = hasCache ? await navigator.serviceWorker.getRegistration(workerScope) : undefined;
      if (staleVersion) await closePushNotifications(registration, staleVersion);
      const native = armed ? await registration?.pushManager.getSubscription() : null;
      return {
        enabled: !!native && armed,
        async enable() {
          if (!running()) throw new Error('The browser session ended');
          if (Notification.permission === 'default' && await Notification.requestPermission() !== 'granted') {
            throw new Error('Browser notifications were not allowed');
          }
          const worker = registration?.active?.state === 'activated' ? registration : await readyWorker();
          registration = worker;
          await withPushLock(async () => {
            if (!running()) throw new Error('The browser session ended');
            const subscription = await worker.pushManager.subscribe({
              userVisibleOnly: true, applicationServerKey: applicationServerKey(state.publicKey),
            }).catch((error: unknown) => {
              if (error instanceof DOMException && error.name === 'NotAllowedError') {
                throw new BrowserPushPermissionDenied('Browser push was not allowed', { cause: error });
              }
              throw error;
            });
            const subscriptionKeys = subscription.toJSON().keys;
            const authority = await inspect();
            if (!running() || !authority || !subscriptionKeys?.p256dh || !subscriptionKeys.auth) throw new Error('Browser subscription is unavailable');
            const expiresAt = Date.parse(authority.expiresAt);
            if (!(expiresAt > Date.now())) throw new Error('The browser session ended');
            const version = attempt ??= crypto.randomUUID();
            const operation = { action: 'enable', previous: state.version, version,
              endpoint: subscription.endpoint, p256dh: subscriptionKeys.p256dh, auth: subscriptionKeys.auth } as const;
            const receipt = await request(operation).catch((error) => {
              const previous = pendingOptOut() ?? priorVersion;
              if (!running() || state.version !== null || !previous || !(error instanceof AuthHostError) || error.status !== 409) throw error;
              return request({ ...operation, previous });
            });
            if (!running() || !receipt.enabled || receipt.version !== version) throw new Error('Browser subscription was not enabled');
            await withPushLock(async () => {
              const cache = await caches.open(pushCache);
              if (!running()) throw new Error('The browser session ended');
              await cache.put(bindingUrl(), Response.json({ version, expiresAt }));
              if (!running()) {
                if ((await readBinding(cache))?.version === version) await cache.delete(bindingUrl());
                throw new Error('The browser session ended');
              }
              persistOptOut(null);
            });
            state = receipt;
            attempt = null;
          }, subscriptionLock);
        },
        /** Disarms the recorded version and releases its native subscription after confirmation. */
        async disable() {
          if (!running()) throw new Error('The browser session ended');
          const version = pendingOptOut() ?? state.version;
          if (!version) return;
          await withPushLock(async () => {
            const cache = await cacheForVersion(version);
            persistOptOut(version);
            await cache?.delete(bindingUrl());
          });
          await closePushNotifications(registration, version);
          const receipt = await request({ action: 'disable', version });
          if (receipt.enabled || receipt.version !== version) throw new Error('Browser subscription was not disabled');
          await withPushLock(async () => {
            await withPushLock(() => cacheForVersion(version));
            if (!running()) throw new Error('The browser session ended');
            const current = await registration?.pushManager.getSubscription();
            await current?.unsubscribe();
            if (pendingOptOut() === version) persistOptOut(null);
            state = receipt;
            attempt = null;
          }, subscriptionLock);
        },
      };
    },
  };
}
