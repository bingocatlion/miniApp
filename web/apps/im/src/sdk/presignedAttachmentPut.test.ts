import { afterEach, expect, it, vi } from 'vitest';
import { putPresignedAttachment, putPresignedAttachmentPart } from './presignedAttachmentPut';

const id = '7f68b841-9d19-4773-8dd3-d2117967f4e9';
const origin = 'https://uploads.example.test';
const url = `${origin}/private/im-attachment-staging/${id}/41/${id}?X-Amz-Signature=fixture`;
const file = new Blob(['three'], { type: 'text/plain' });

/** Fixture with the same signed fields as the gateway's standalone PUT contract. */
function grant() {
  return { fileId: id, method: 'PUT', url, expiresAt: Math.floor(Date.now() / 1000) + 60,
    headers: { 'content-length': '5', 'content-type': 'application/octet-stream', 'if-none-match': '*',
      'x-amz-checksum-sha256': 'dGVzdC1maXh0dXJl' } };
}

afterEach(() => { vi.unstubAllGlobals(); });

it('should upload only the granted file slice with browser-controlled headers and return its ETag', async () => {
  const fetch = vi.fn<(url: string, request: RequestInit) => Promise<Response>>()
    .mockResolvedValue(new Response(null, { headers: { etag: '"part-receipt"' } }));
  vi.stubGlobal('fetch', fetch);
  const { signal } = new AbortController();
  const part = { fileId: id, url: `${url}&uploadId=sample&partNumber=2`, partNumber: 2,
    expiresAt: Math.floor(Date.now() / 1000) + 60, offset: 2, length: 2 };
  await expect(putPresignedAttachmentPart(origin, file, signal, part)).resolves.toBe('"part-receipt"');
  expect(fetch).toHaveBeenCalledExactlyOnceWith(part.url, expect.objectContaining({
    method: 'PUT', credentials: 'omit', redirect: 'error', referrerPolicy: 'no-referrer', signal,
  }));
  const [, options] = fetch.mock.calls[0]!;
  expect(new Headers(options.headers).has('content-length')).toBe(false);
  const slice = options.body as Blob;
  await expect(new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error);
    reader.readAsText(slice);
  })).resolves.toBe('re');
});

it('should reject a mismatched multipart query and refuse to confirm a part without an ETag', async () => {
  const fetch = vi.fn().mockResolvedValueOnce(new Response(null))
    .mockResolvedValueOnce(new Response(null, { status: 412 }));
  vi.stubGlobal('fetch', fetch);
  const { signal } = new AbortController();
  const part = { fileId: id, url: `${url}&uploadId=sample&partNumber=2`, partNumber: 2,
    expiresAt: Math.floor(Date.now() / 1000) + 60, offset: 2, length: 2 };
  for (const changed of [
    { ...part, partNumber: 1 },
    { ...part, url: `${part.url}&partNumber=1` },
    { ...part, url: part.url.replace('uploadId=sample', 'uploadId=') },
    { ...part, offset: file.size },
  ]) {
    await expect(putPresignedAttachmentPart(origin, file, signal, changed)).rejects.toThrow('Invalid attachment PUT grant');
  }
  expect(fetch).not.toHaveBeenCalled();
  await expect(putPresignedAttachmentPart(origin, file, signal, part)).rejects.toThrow('Attachment storage did not expose the part ETag');
  await expect(putPresignedAttachmentPart(origin, file, signal, part)).rejects.toThrow('Attachment storage rejected the part');
});

it('should use the original bytes, browser-managed length and scoped PUT without credentials or redirects', async () => {
  const fetch = vi.fn(async () => new Response(null, { headers: { etag: '"saved"' } }));
  vi.stubGlobal('fetch', fetch);
  const { signal } = new AbortController();
  await expect(putPresignedAttachment(origin, file, signal, grant())).resolves.toBe('"saved"');
  expect(fetch).toHaveBeenCalledExactlyOnceWith(url, expect.objectContaining({
    method: 'PUT', body: file, mode: 'cors', credentials: 'omit', redirect: 'error',
    referrerPolicy: 'no-referrer', signal,
  }));
  const headers = (fetch.mock.calls as unknown as Array<[string, RequestInit]>)[0][1].headers as Headers;
  expect(headers.has('content-length')).toBe(false);
  expect(headers.get('content-type')).toBe('application/octet-stream');
  expect(headers.get('if-none-match')).toBe('*');
  expect(headers.get('x-amz-checksum-sha256')).toBe(grant().headers['x-amz-checksum-sha256']);
});

it('should confirm a previous conditional PUT and leave other HTTP failures retryable', async () => {
  const fetch = vi.fn().mockResolvedValueOnce(new Response(null, { status: 412 }))
    .mockResolvedValueOnce(new Response(null, { status: 403 }));
  vi.stubGlobal('fetch', fetch);
  const { signal } = new AbortController();
  await expect(putPresignedAttachment(origin, file, signal, grant())).resolves.toBeNull();
  await expect(putPresignedAttachment(origin, file, signal, grant())).rejects.toThrow('Attachment storage rejected the upload');
});

it('should reject altered grants, mismatched storage and a cancelled upload before issuing PUT', async () => {
  const fetch = vi.fn();
  vi.stubGlobal('fetch', fetch);
  const controller = new AbortController();
  const signed = grant();
  for (const changed of [
    { ...signed, url: url.replace(origin, 'https://different.example.test') },
    { ...signed, url: url.replace('/im-attachment-staging/', '/im-attachments/') },
    { ...signed, url: url.replace('https://', 'https://someone@') },
    { ...signed, expiresAt: 1 },
    { ...signed, method: 'POST' },
    { ...signed, headers: { ...signed.headers, 'content-length': '6' } },
    { ...signed, headers: { ...signed.headers, authorization: 'ineligible header' } },
  ]) {
    await expect(putPresignedAttachment(origin, file, controller.signal, changed)).rejects.toThrow('Invalid attachment PUT grant');
  }
  controller.abort();
  await expect(putPresignedAttachment(origin, file, controller.signal, signed)).rejects.toMatchObject({ name: 'AbortError' });
  expect(fetch).not.toHaveBeenCalled();
});
