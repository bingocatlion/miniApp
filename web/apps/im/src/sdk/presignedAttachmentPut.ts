import type { Wire2AttachmentMultipartPutGrant } from '../../../../../sdk/bindings-wasm/types/wire2-outbox';

/** An upload grant to stage one object before the SDK confirms it. */
export interface AttachmentPutGrant {
  fileId: string;
  url: string;
  method: string;
  expiresAt: number;
  headers: Record<string, string>;
}

/** PUTs the authorized file slice and requires the corresponding storage ETag. */
export async function putPresignedAttachmentPart(
  origin: string, file: Blob, signal: AbortSignal, grant: Wire2AttachmentMultipartPutGrant,
): Promise<string> {
  signal.throwIfAborted();
  const url = stagingUrl(origin, grant);
  const end = grant.offset + grant.length;
  const partNumbers = url.searchParams.getAll('partNumber');
  const uploadIds = url.searchParams.getAll('uploadId');
  if (!Number.isSafeInteger(grant.offset) || grant.offset < 0
    || !Number.isSafeInteger(grant.length) || grant.length < 1 || end > file.size
    || !Number.isSafeInteger(grant.partNumber) || grant.partNumber < 1
    || partNumbers.length !== 1 || partNumbers[0] !== String(grant.partNumber)
    || uploadIds.length !== 1 || !uploadIds[0]) throw invalidGrant();
  const response = await putObject(url, file.slice(grant.offset, end), signal);
  if (!response.ok) throw new Error('Attachment storage rejected the part');
  const etag = response.headers.get('etag');
  if (!etag) throw new Error('Attachment storage did not expose the part ETag');
  return etag;
}

/** Stages the granted file in browser object storage. */
export async function putPresignedAttachment(
  origin: string, file: Blob, signal: AbortSignal, grant: AttachmentPutGrant,
): Promise<string | null> {
  signal.throwIfAborted();
  const url = stagingUrl(origin, grant);
  if (grant.method !== 'PUT' || url.searchParams.has('partNumber') || url.searchParams.has('uploadId')) throw invalidGrant();
  const signed = grant.headers;
  if (!signed || signed['content-length'] !== String(file.size)
    || signed['content-type'] !== 'application/octet-stream' || signed['if-none-match'] !== '*'
    || typeof signed['x-amz-checksum-sha256'] !== 'string' || !signed['x-amz-checksum-sha256']) {
    throw invalidGrant();
  }
  const headers = new Headers();
  for (const [name, value] of Object.entries(signed)) {
    if (name === 'content-length') continue;
    if (!['content-type', 'if-none-match', 'x-amz-checksum-sha256', 'content-md5'].includes(name)
      || typeof value !== 'string' || !value || /[\r\n]/.test(value)) throw invalidGrant();
    headers.set(name, value);
  }
  const response = await putObject(url, file, signal, headers);
  // A retry can encounter the object from a previous PUT whose HTTP receipt was lost.
  if (response.status === 412) return null;
  if (!response.ok) throw new Error('Attachment storage rejected the upload');
  return response.headers.get('etag');
}

/** Keeps both upload modes on the configured origin and immutable attachment staging namespace. */
function stagingUrl(origin: string, grant: Pick<AttachmentPutGrant, 'url' | 'fileId' | 'expiresAt'>): URL {
  let url: URL;
  try { url = new URL(grant.url); }
  catch { throw invalidGrant(); }
  const loopback = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname);
  const path = url.pathname.match(/^\/[a-z0-9-]+\/im-attachment-staging\/[a-f0-9-]{36}\/[1-9][0-9]*\/([a-f0-9-]{36})$/);
  if (url.origin !== origin || (url.protocol !== 'https:' && !(url.protocol === 'http:' && loopback))
    || url.username || url.password || url.hash || !url.search || !path || path[1] !== grant.fileId
    || !Number.isSafeInteger(grant.expiresAt) || grant.expiresAt * 1_000 <= Date.now()) throw invalidGrant();
  return url;
}

/** Sends browser-managed bytes without account credentials or redirects. */
async function putObject(url: URL, body: Blob, signal: AbortSignal, headers?: Headers): Promise<Response> {
  let response: Response;
  try {
    response = await fetch(url.href, {
      method: 'PUT', headers, body, signal, mode: 'cors',
      credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer', cache: 'no-store',
    });
  } catch {
    signal.throwIfAborted();
    throw new Error('Attachment storage connection interrupted');
  }
  signal.throwIfAborted();
  return response;
}

/** Avoids returning signed storage addresses in errors or logs. */
function invalidGrant(): Error { return new Error('Invalid attachment PUT grant'); }
