import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createDecipheriv, generateKeyPairSync, hkdfSync, randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { chmod, readFile, writeFile } from 'node:fs/promises';
import { createServer } from 'node:https';
import { join } from 'node:path';
import { promisify } from 'node:util';

const run = promisify(execFile);
export const chromiumVendorOrigin = 'https://fcm.googleapis.com';

/** Creates per-run VAPID and subscription-storage keys for the selected provider. */
export async function createLocalPushSettings(directory, origin, caFile) {
  const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'prime256v1' });
  const vapidKeyFile = join(directory, 'push-vapid.der');
  const storageKeyFile = join(directory, 'push-storage');
  await writeFile(vapidKeyFile, privateKey.export({ format: 'der', type: 'pkcs8' }), { mode: 0o600 });
  await writeFile(storageKeyFile, randomBytes(32), { mode: 0o600 });
  const publicJwk = publicKey.export({ format: 'jwk' });
  return {
    webPush: { vapidKeyFile, storageKeyFile, subject: 'mailto:push@example.test', origins: [origin],
      caFile, exerciseRetry: !!caFile },
    vapidPublicKey: Buffer.concat([Buffer.of(4), Buffer.from(publicJwk.x, 'base64url'),
      Buffer.from(publicJwk.y, 'base64url')]).toString('base64url'),
  };
}

/** Gives the real gateway a locally trusted HTTPS provider and records only its wire requests. */
export async function startPushProvider(directory, status = (_request, count) => count === 1 ? 503 : count === 3 ? 410 : 201, record) {
  const keyFile = join(directory, 'web-push-provider.key');
  const caFile = join(directory, 'web-push-provider.pem');
  await run('openssl', ['req', '-new', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
    '-subj', '/CN=localhost', '-addext', 'subjectAltName=DNS:localhost',
    '-addext', 'basicConstraints=critical,CA:FALSE', '-out', caFile, '-keyout', keyFile]);
  await chmod(keyFile, 0o600);
  const posts = [];
  const server = createServer({ key: await readFile(keyFile), cert: await readFile(caFile) }, async (request, response) => {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const post = { method: request.method, url: request.url, headers: request.headers, body: Buffer.concat(chunks) };
    posts.push(post);
    try {
      const outcome = await status(post, posts.length);
      await record?.(post, outcome);
      response.writeHead(outcome);
    } catch {
      response.writeHead(500);
    }
    response.end();
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return { posts, caFile, origin: `https://localhost:${server.address().port}`, stop: () => new Promise((resolve) => server.close(resolve)) };
}

/** Opens the RFC 8291 record using only the subscription receiver key and secret. */
export function openPush(request, receiver, auth) {
  assert.equal(request.method, 'POST');
  assert.equal(request.headers['content-encoding'], 'aes128gcm');
  assert.match(request.headers.authorization, /^vapid t=/);
  assert.equal(request.headers.ttl, '60');
  const salt = request.body.subarray(0, 16);
  assert.equal(request.body[20], 65);
  const sender = request.body.subarray(21, 86);
  const data = request.body.subarray(86);
  const info = Buffer.concat([Buffer.from('WebPush: info\0'), receiver.getPublicKey(), sender]);
  const ikm = hkdfSync('sha256', receiver.computeSecret(sender), auth, info, 32);
  const cipher = createDecipheriv('aes-128-gcm', hkdfSync('sha256', ikm, salt, 'Content-Encoding: aes128gcm\0', 16),
    hkdfSync('sha256', ikm, salt, 'Content-Encoding: nonce\0', 12));
  cipher.setAuthTag(data.subarray(-16));
  const plaintext = Buffer.concat([cipher.update(data.subarray(0, -16)), cipher.final()]);
  assert.equal(plaintext.at(-1), 2);
  return JSON.parse(plaintext.subarray(0, -1));
}
