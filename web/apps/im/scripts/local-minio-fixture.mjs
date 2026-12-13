import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { promisify } from 'node:util';
import { inspectLocalEnvironment, LocalStorageError, recheckLocalStorage } from './preflight.mjs';

const run = promisify(execFile);

/** Reads storage settings only from the labeled running loopback MinIO container. */
async function localMinio() {
  const container = process.env.MP_TEST_ENV_MINIO_CONTAINER ?? 'standalone-web-im-minio';
  const { stdout } = await run('docker', ['inspect', '--format', '{{json .}}', container], { timeout: 5_000 });
  const inspect = JSON.parse(stdout);
  const [binding, ...extraBindings] = inspect.NetworkSettings?.Ports?.['9000/tcp'] ?? [];
  assert.equal(inspect.Config?.Labels?.['mp.test-env'], '1', 'object store must be a labeled test fixture');
  assert.ok(inspect.State?.Running && binding?.HostIp === '127.0.0.1' && !extraBindings.length,
    'object storage must be running with one loopback binding');
  assert.match(binding.HostPort, /^\d{1,5}$/);
  const settings = new Map(inspect.Config.Env.map((entry) => {
    const delimiter = entry.indexOf('=');
    return [entry.slice(0, delimiter), entry.slice(delimiter + 1)];
  }));
  const access = settings.get('MINIO_ROOT_USER');
  const secret = settings.get('MINIO_ROOT_PASSWORD');
  const validCredentials = [access, secret].every((value) => typeof value === 'string' && /^[A-Za-z0-9_-]+$/.test(value));
  assert.ok(validCredentials, 'fixture credentials are missing or invalid');
  const endpoint = `http://127.0.0.1:${binding.HostPort}`;
  return { endpoint, access, secret };
}

/** Lists only attachment acceptance buckets when verifying local startup and cleanup. */
export async function listLocalAttachmentBuckets() {
  const { endpoint, access, secret } = await localMinio();
  const listing = await signedRequest(`${endpoint}/`, 'GET', access, secret);
  return new Set([...listing.toString('utf8').matchAll(/<Name>(web-im-attach-[0-9a-f]{32})<\/Name>/g)].map(([, name]) => name));
}

/** Provides a private bucket in the labeled loopback fixture and removes only that bucket. */
export async function withLocalMinioBucket(test) {
  const preflight = await inspectLocalEnvironment({ requireLocalSocket: true });
  if (!preflight.ok) throw new LocalStorageError(preflight);
  const { endpoint, access, secret } = await localMinio();
  const bucket = `web-im-attach-${randomUUID().replaceAll('-', '')}`;
  const request = (method, suffix = '') => signedRequest(`${endpoint}/${bucket}${suffix}`, method, access, secret);
  const listKeys = async () => {
    const listing = (await request('GET', '?list-type=2')).toString('utf8');
    assert.match(listing, /<IsTruncated>false<\/IsTruncated>/);
    return [...listing.matchAll(/<Key>([^<]+)<\/Key>/g)].map(([, key]) => {
      assert.match(key, /^(?:im-attachments|im-attachment-staging)\/[0-9a-f-]{36}\/\d+\/[0-9a-f-]{36}$/);
      return key;
    });
  };
  const listUploads = async () => {
    const listing = (await request('GET', '?uploads=')).toString('utf8');
    assert.match(listing, /<IsTruncated>false<\/IsTruncated>/);
    return [...listing.matchAll(/<Upload>(.*?)<\/Upload>/gs)].map(([, upload]) => {
      const key = /<Key>(im-attachment-staging\/[0-9a-f-]{36}\/\d+\/[0-9a-f-]{36})<\/Key>/.exec(upload)?.[1];
      const id = /<UploadId>([\w+/.=-]+)<\/UploadId>/.exec(upload)?.[1];
      assert.ok(key && id, 'Unfinished upload must belong to the attachment staging namespace');
      return { key, id };
    });
  };
  /** Reads only a committed object in the isolated bucket for byte-for-byte storage verification. */
  const readCommittedObject = async (key) => {
    assert.match(key, /^im-attachments\/[0-9a-f-]{36}\/\d+\/[0-9a-f-]{36}$/);
    return request('GET', `/${key}`);
  };

  const storage = await recheckLocalStorage(preflight);
  if (!storage.ok) throw new LocalStorageError(storage);
  await request('PUT');
  try {
    await test({
      MP_TEST_ATTACHMENT_S3_ENDPOINT: endpoint,
      MP_TEST_ATTACHMENT_S3_BUCKET: bucket,
      MP_TEST_ATTACHMENT_S3_ACCESS_KEY: access,
      MP_TEST_ATTACHMENT_S3_SECRET_KEY: secret,
    }, { listKeys, listUploads, readCommittedObject });
  } finally {
    for (const { key, id } of await listUploads()) {
      await request('DELETE', `/${key}?uploadId=${encodeURIComponent(id)}`);
    }
    for (const key of await listKeys()) {
      await request('DELETE', `/${key}`);
    }
    await request('DELETE');
  }
}

/** Uses curl's SigV4 implementation with credentials confined to stdin. */
async function signedRequest(url, method, access, secret) {
  const child = spawn('curl', [
    '--noproxy', '*', '--silent', '--show-error', '--fail', '--max-time', '8',
    '--config', '-', '--request', method, '--url', url,
  ], { stdio: ['pipe', 'pipe', 'ignore'] });
  const output = [];
  child.stdout.on('data', (chunk) => { output.push(chunk); });
  child.stdin.end(`user = "${access}:${secret}"\naws-sigv4 = "aws:amz:us-east-1:s3"\n`);
  const [status] = await once(child, 'close');
  assert.equal(status, 0, `loopback S3 ${method} failed`);
  return Buffer.concat(output);
}
