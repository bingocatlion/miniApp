import type { MessageAttachment, ReadAttachmentRange } from './contracts';

const workerPath = '/im-push-worker.js';
const imWorkerScope = '/im/';
const maxRangeBytes = 1024 * 1024;
const maximumBytes = 32 * 1024 * 1024;
const startupTimeoutMs = 4000;
const rangeRetryDelayMs = 200;

export interface AttachmentMediaSource {
  url: string;
  close(): void;
}

/** Recognizes the file gateway's explicit visibility denial. */
export function attachmentUnavailable(error: unknown): boolean {
  return !!error && typeof error === 'object' && 'apiCode' in error && error.apiCode === 404
    && 'message' in error && typeof error.message === 'string'
    && /\bATTACHMENT_NOT_AVAILABLE\b/.test(error.message);
}

/** Retries one byte-for-byte read after a temporary failure from the file host. */
async function readPlaybackRange(
  request: () => ReturnType<ReadAttachmentRange>, signal: AbortSignal,
): ReturnType<ReadAttachmentRange> {
  try {
    return await request();
  } catch (error) {
    if (signal.aborted || !error || typeof error !== 'object' || !('apiCode' in error) || error.apiCode !== 503) {
      throw error;
    }
  }

  await new Promise<void>((resolve) => {
    const timer = setTimeout(finish, rangeRetryDelayMs);
    /** Clears the pending wait when the request is cancelled or the retry becomes due. */
    function finish() {
      clearTimeout(timer);
      signal.removeEventListener('abort', finish);
      resolve();
    }
    signal.addEventListener('abort', finish, { once: true });
    if (signal.aborted) finish();
  });
  signal.throwIfAborted();
  return request();
}

/** Installs media support using an available scope that covers the current IM page. */
async function registerMediaWorker(workers: ServiceWorkerContainer, script: string) {
  // Same-document navigation changes the address bar without changing the URL used for Worker control.
  const navigationUrl = performance.getEntriesByType('navigation')[0]?.name ?? location.href;
  const scope = new URL(navigationUrl).pathname.startsWith(imWorkerScope) ? imWorkerScope : '/';
  const scopeUrl = new URL(scope, location.origin).href;
  const registration = await workers.getRegistration(scopeUrl);
  if (registration?.scope === scopeUrl) {
    const candidates = [registration.active, registration.waiting, registration.installing].filter(Boolean);
    if (!candidates.length || candidates.some((candidate) => candidate?.scriptURL !== script)) {
      throw new Error('The IM worker scope is unavailable');
    }
  }
  await workers.register(workerPath, { scope });
}

/** Resolves when the independent IM worker controls this document or the attempt expires. */
function waitForMediaController(workers: ServiceWorkerContainer, signal: AbortSignal,
  script: string, previous?: ServiceWorker): Promise<ServiceWorker | undefined> {
  return new Promise((resolve) => {
    /** Removes the startup listeners after reaching a decision. */
    function finish(controller?: ServiceWorker) {
      workers.removeEventListener('controllerchange', check);
      signal.removeEventListener('abort', check);
      resolve(controller);
    }
    /** Checks the actual controller identity instead of waiting for any worker registration. */
    function check() {
      const controller = workers.controller;
      if (signal.aborted) finish();
      else if (controller?.scriptURL === script && controller !== previous) finish(controller);
    }
    workers.addEventListener('controllerchange', check);
    signal.addEventListener('abort', check);
    if (signal.aborted || (!previous && workers.controller?.scriptURL === script)) check();
    else void registerMediaWorker(workers, script).then(check, () => finish());
  });
}

/** Binds an opaque media URL to this document and the current conversation's authenticated reader. */
export async function openAttachmentMedia(attachment: MessageAttachment, readRange: ReadAttachmentRange,
  signal: AbortSignal, onUnavailable: (url: string) => void): Promise<AttachmentMediaSource | undefined> {
  const size = Number(attachment.sizeBytes);
  if (!globalThis.isSecureContext || !navigator.serviceWorker
    || !Number.isSafeInteger(size) || size < 1 || size > maximumBytes || signal.aborted) return;

  const workers = navigator.serviceWorker;
  const startup = new AbortController();
  const timer = setTimeout(() => startup.abort(), startupTimeoutMs);
  const abortStartup = () => startup.abort();
  signal.addEventListener('abort', abortStartup, { once: true });
  const token = crypto.randomUUID();
  const script = new URL(workerPath, location.origin).href;
  const url = new URL(`/im/media/${token}`, location.origin).href;
  const readers = new Set<() => void>();

  /** Stops and releases every outstanding range response owned by this preview. */
  function close() {
    workers.removeEventListener('message', accept);
    for (const release of readers) release();
  }

  /** Services the requesting controller over a port dedicated to one HTTP response. */
  function accept(event: MessageEvent) {
    const port = event.ports[0];
    if (event.source !== workers.controller || event.data?.type !== 'mp-im-media-open'
      || event.data.token !== token || !port) return;
    const transfer = new AbortController();
    let reading = false;
    /** Explicitly settles any Worker read before closing the port. */
    function release() {
      readers.delete(release);
      transfer.abort();
      port.postMessage(null);
      port.close();
    }
    readers.add(release);
    port.onmessage = async ({ data }) => {
      if (data?.type === 'close') { release(); return; }
      const start = data?.start;
      const end = data?.end;
      if (data?.type !== 'read' || reading || !Number.isSafeInteger(start) || !Number.isSafeInteger(end)
        || start < 0 || end < start || end >= size || end - start >= maxRangeBytes) { release(); return; }
      reading = true;
      try {
        const range = { start: String(start), end: String(end) };
        const bytes = await readPlaybackRange(() => readRange(attachment, range, transfer.signal), transfer.signal);
        if (transfer.signal.aborted) return;
        if (bytes.byteLength !== end - start + 1) throw new Error('Unexpected attachment range size');
        const { buffer } = new Uint8Array(bytes);
        port.postMessage(buffer, [buffer]);
      } catch (error) {
        if (transfer.signal.aborted) return;
        if (attachmentUnavailable(error)) {
          close();
          onUnavailable(url);
        } else {
          port.postMessage({ failed: true });
          release();
        }
      } finally {
        reading = false;
      }
    };
    port.postMessage({ size, mime: attachment.mimeType, maxRangeBytes });
  }

  let ready = false;
  try {
    const controller = await waitForMediaController(workers, startup.signal, script);
    if (!controller) return;
    workers.addEventListener('message', accept);
    /** Confirms that the controlling worker can serve this preview before starting the native player. */
    async function checkResponse() {
      const response = await fetch(url, { method: 'HEAD', cache: 'no-store', signal: startup.signal });
      return response.ok && response.headers.get('accept-ranges') === 'bytes'
        && response.headers.get('content-length') === String(size)
        && response.headers.get('content-type') === attachment.mimeType;
    }
    ready = await checkResponse();
    if (!ready && await waitForMediaController(workers, startup.signal, script, controller)) ready = await checkResponse();
    if (ready && !signal.aborted) return { url, close };
  } catch {
    // Older workers and browsers without range transport can use the whole-file preview.
  } finally {
    clearTimeout(timer);
    signal.removeEventListener('abort', abortStartup);
    if (!ready || signal.aborted) close();
  }
}
