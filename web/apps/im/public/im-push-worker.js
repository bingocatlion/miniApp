/* Worker for independent IM notifications and private media URLs. */
const bindingUrl = new URL('/im/push-binding', self.location.origin).href;
const clickDeliveryTimeoutMs = 1500;
const imPath = /^(?:\/im\/?|\/im\/c\/conv_[0-9a-f]{64})$/;
const sharedEntryPath = /^(?:\/|\/login)$/;
const mediaPath = /^\/im\/media\/([0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})$/;
const mediaChunkBytes = 256 * 1024;
const mediaBatchBytes = 4 * mediaChunkBytes;
const maximumMediaBytes = 32 * 1024 * 1024;

/** Creates the private response headers shared by all results for a media URL. */
function mediaHeaders() {
  return new Headers({ 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff' });
}

/** Resolves the one inclusive byte range requested by the browser. */
function mediaRange(header, size) {
  if (header === null) return { start: 0, end: size - 1 };
  const match = /^bytes=(\d{0,20})-(\d{0,20})$/i.exec(header);
  if (!match || (!match[1] && !match[2])) return null;
  if (!match[1]) {
    const suffix = Number(match[2]);
    return suffix ? { start: Math.max(0, size - suffix), end: size - 1 } : null;
  }
  const start = Number(match[1]);
  const end = match[2] ? Math.min(Number(match[2]), size - 1) : size - 1;
  return start <= end ? { start, end } : null;
}

/** Connects one HTTP response to the exact window that requested it. */
function mediaPipe(client, token, signal) {
  const { port1: port, port2: remote } = new MessageChannel();
  let settle;
  let closed = false;
  /** Cancels the file reader and settles any unfinished exchange. */
  function close() {
    if (closed) return;
    closed = true;
    signal.removeEventListener('abort', close);
    settle?.(null);
    port.postMessage({ type: 'close' });
    port.close();
  }
  /** Gives each sequential exchange a finite lifetime even if the window disappears. */
  function exchange(send, timeout) {
    if (closed) return Promise.resolve(null);
    return new Promise((resolve) => {
      const timer = setTimeout(() => { close(); }, timeout);
      settle = (result) => {
        clearTimeout(timer);
        settle = undefined;
        resolve(result);
      };
      try { send(); } catch { close(); }
    });
  }
  port.onmessage = ({ data }) => settle?.(data);
  signal.addEventListener('abort', close, { once: true });
  if (signal.aborted) close();
  const metadata = exchange(() => client.postMessage({ type: 'mp-im-media-open', token }, [remote]), 1200);
  return {
    metadata,
    close,
    read: (start, end) => exchange(() => port.postMessage({ type: 'read', start, end }), 30000),
  };
}

/** Serves authorized media without caching bytes or giving the Worker access to SDK credentials. */
async function serveMedia(event, token) {
  const { request } = event;
  const headers = mediaHeaders();
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    headers.set('Allow', 'GET, HEAD');
    return new Response(null, { status: 405, headers });
  }
  const client = event.clientId && await self.clients.get(event.clientId);
  const owner = client?.type === 'window' ? new URL(client.url) : null;
  if (owner?.origin !== self.location.origin
    || (!imPath.test(owner.pathname) && !sharedEntryPath.test(owner.pathname))) {
    return new Response(null, { status: 404, headers });
  }
  const pipe = mediaPipe(client, token, request.signal);
  const metadata = await pipe.metadata;
  if (!Number.isSafeInteger(metadata?.size) || metadata.size < 1 || metadata.size > maximumMediaBytes
    || typeof metadata.mime !== 'string' || !/^(audio|video)\/[a-z0-9.+-]{1,32}$/.test(metadata.mime)) {
    pipe.close();
    return new Response(null, { status: 404, headers });
  }
  const { size, mime } = metadata;
  const rangeHeader = request.method === 'GET' ? request.headers.get('Range') : null;
  const range = mediaRange(rangeHeader, size);
  headers.set('Accept-Ranges', 'bytes');
  if (!range) {
    pipe.close();
    headers.set('Content-Range', `bytes */${size}`);
    return new Response(null, { status: 416, headers });
  }
  const { start, end } = range;
  const status = rangeHeader === null ? 200 : 206;
  if (request.method === 'HEAD') {
    pipe.close();
    headers.set('Content-Type', mime);
    headers.set('Content-Length', String(size));
    return new Response(null, { status, headers });
  }

  let next = start;
  const advertisedBytes = metadata.maxRangeBytes;
  const batchSize = Number.isSafeInteger(advertisedBytes) && advertisedBytes > mediaChunkBytes
    ? Math.min(advertisedBytes, mediaBatchBytes) : mediaChunkBytes;
  /** Reads an SDK interval and validates the page's exact response length. */
  async function readChunk(bytesPerRead) {
    const last = Math.min(next + bytesPerRead - 1, end);
    const bytes = await pipe.read(next, last);
    if (bytes instanceof ArrayBuffer && bytes.byteLength === last - next + 1) {
      next = last + 1;
      return bytes;
    }
    return bytes === null ? null : undefined;
  }
  let initial = await readChunk(mediaChunkBytes);
  if (!initial) {
    pipe.close();
    return new Response(null, { status: initial === null ? 404 : 502, headers });
  }
  headers.set('Content-Type', mime);
  headers.set('Content-Length', String(end - start + 1));
  if (status === 206) headers.set('Content-Range', `bytes ${start}-${end}/${size}`);
  const body = new ReadableStream({
    async pull(controller) {
      const bytes = initial ?? await readChunk(batchSize);
      initial = null;
      if (!bytes) {
        pipe.close();
        controller.error(new Error('Media read interrupted'));
        return;
      }
      controller.enqueue(new Uint8Array(bytes));
      if (next > end) {
        pipe.close();
        controller.close();
      }
    },
    cancel() { pipe.close(); },
  }, { highWaterMark: 0 });
  return new Response(body, { status, headers });
}

/** Accepts only the notification address and exact signed-in subscription version. */
function notificationData(value) {
  if (!value || typeof value.version !== 'string' || !/^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value.version)
    || typeof value.conversationLink !== 'string' || !/^conv_[a-f0-9]{64}$/.test(value.conversationLink)
    || typeof value.sequence !== 'string' || !/^[1-9][0-9]{0,18}$/.test(value.sequence)
    || BigInt(value.sequence) > 9223372036854775807n) return null;
  return { version: value.version, conversationLink: value.conversationLink, sequence: value.sequence };
}

/** Allows only a version still opted in on this browser and within its Auth expiry. */
async function armed(version) {
  try {
    const binding = await (await caches.match(bindingUrl, { cacheName: 'mp-im-push-v1' }))?.json();
    return binding?.version === version && Number.isFinite(binding.expiresAt) && binding.expiresAt > Date.now();
  } catch { return false; }
}

/** Displays one generic notification per browser subscription. */
async function show(event) {
  let payload;
  try { payload = notificationData(event.data?.json()); }
  catch { return; }
  if (!payload || !await armed(payload.version)) return;
  const tag = `im-push:${payload.version}`;
  await self.registration.showNotification('你有一条新消息', { tag, data: payload });
  if (await armed(payload.version)) return;
  for (const notification of await self.registration.getNotifications({ tag })) {
    if (notification.tag === tag) notification.close();
  }
}

/** Distinguishes a page's decision from an unavailable or unresponsive window. */
function deliverAddress(client, url, version) {
  const channel = new MessageChannel();
  return new Promise((resolve) => {
    const timeout = setTimeout(() => finish('unresponsive'), clickDeliveryTimeoutMs);
    function finish(result) {
      clearTimeout(timeout);
      channel.port1.close();
      resolve(result);
    }
    channel.port1.onmessage = (event) => {
      if (event.data === 'mp-im-push-open-received') finish('received');
      if (event.data === 'mp-im-push-open-declined') finish('declined');
    };
    try {
      client.postMessage({ type: 'mp-im-push-open', path: url.pathname + url.hash, version }, [channel.port2]);
    } catch {
      channel.port2.close();
      finish('unresponsive');
    }
  });
}

/** Opens the authenticated application route or asks its existing page to handle the same address. */
async function open(event) {
  const payload = notificationData(event.notification.data);
  if (!payload || !await armed(payload.version)) return;
  const url = new URL(`/im/c/${payload.conversationLink}#message=${payload.sequence}`, self.location.origin);
  const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
  const candidates = windows.map((client) => ({ client, address: new URL(client.url) }))
    .filter(({ address }) => address.origin === url.origin);
  const im = candidates.find(({ address }) => imPath.test(address.pathname))?.client;
  const existing = im ?? candidates.find(({ address }) => sharedEntryPath.test(address.pathname))?.client;
  if (existing) {
    if (!await armed(payload.version)) return;
    try {
      const client = im ? (await im.focus()) ?? im : existing;
      const address = new URL(client.url);
      const expectedPath = im ? imPath : sharedEntryPath;
      if (address.origin === url.origin && expectedPath.test(address.pathname)) {
        if (!await armed(payload.version)) return;
        const delivery = await deliverAddress(client, url, payload.version);
        if (delivery === 'declined' || !await armed(payload.version)) return;
        if (delivery === 'received') {
          if (!im) await client.focus();
          return;
        }
        if (im) {
          // The original WindowClient can still refer to the page that received the message.
          const current = await self.clients.get(client.id);
          if (!await armed(payload.version)) return;
          const currentAddress = current?.type === 'window' ? new URL(current.url) : null;
          if (currentAddress?.origin === url.origin && imPath.test(currentAddress.pathname)
            && await current.navigate(url.href)) return;
        }
      }
    } catch { /* A closed window cannot acknowledge or navigate to the route. */ }
  }
  if (await armed(payload.version)) await self.clients.openWindow(url.href);
}

self.addEventListener('push', (event) => { event.waitUntil(show(event)); });
self.addEventListener('install', (event) => { event.waitUntil(self.skipWaiting()); });
self.addEventListener('activate', (event) => { event.waitUntil(self.clients.claim()); });
self.addEventListener('fetch', (event) => {
  const url = new URL(event.request.url);
  const token = url.origin === self.location.origin && !url.search && mediaPath.exec(url.pathname)?.[1];
  if (token) event.respondWith(serveMedia(event, token));
});
self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  event.waitUntil(open(event));
});
