import { execFile, spawn } from 'node:child_process';
import { closeSync, openSync } from 'node:fs';
import { chmod, readFile } from 'node:fs/promises';
import { createHash, createPrivateKey, createPublicKey, randomBytes, randomUUID, X509Certificate } from 'node:crypto';
import { get } from 'node:https';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { stopProcess, waitForReady } from './local-auth-runtime.mjs';

const run = promisify(execFile);
const root = fileURLToPath(new URL('../../../..', import.meta.url));

/** Publishes the local Auth device-certificate issuer in the disposable IM database. */
export async function installLocalDeviceCertificateIssuer(runtime, sql) {
  const key = createPrivateKey({
    key: Buffer.concat([Buffer.from('302e020100300506032b657004220420', 'hex'), runtime.keys.deviceCertKey]),
    format: 'der', type: 'pkcs8',
  });
  const jwk = createPublicKey(key).export({ format: 'jwk' });
  if (!/^[A-Za-z0-9_-]{43}$/.test(jwk.x)) throw new Error('invalid fixture signing public key');
  const digest = createHash('sha256').update(Buffer.from(jwk.x, 'base64url')).digest();
  const first80Bits = BigInt(`0x${digest.subarray(0, 10).toString('hex')}`);
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';
  const kid = Array.from({ length: 16 }, (_, index) => alphabet[Number(first80Bits >> BigInt(75 - 5 * index) & 31n)]).join('');
  await sql(`INSERT INTO mp_auth.signing_key (kid, alg, public_jwk, kms_ref, state, activated_at)
    VALUES ('${kid}', 'Ed25519', '${JSON.stringify({ ...jwk, kid, alg: 'Ed25519', use: 'sig' })}',
    'fixture:web-im-mailbox', 'current', CURRENT_TIMESTAMP);`);
}

/** Starts the independently linked local Wire2 service with restricted SQL and a pinned loopback certificate. */
export async function startLocalGatewayRuntime({ runtime, gatewayPort, databaseUrl, redisUrl, sql, signal,
  attachmentStorage, attachmentDirectUpload = false, reuseCertificate = false, webPush, turn,
  listenHost = '127.0.0.1',
  gatewayBinary = process.env.IM_LOCAL_GATEWAY_BIN ?? path.join(root, 'target/debug/mp-im-gateway') }) {
  signal?.throwIfAborted();
  const { directory, keys, receipt, redisKeyPrefix } = runtime;
  const tenant = await sql(`SELECT id::text FROM public.tenants WHERE tenant_ref='${receipt.tenant_ref}';`);
  if (!/^[0-9a-f-]{36}$/.test(tenant)) throw new Error('local gateway tenant is missing');
  const certPath = path.join(directory, 'gateway-cert.pem');
  const tlsKey = path.join(directory, 'gateway-tls.key');
  if (!reuseCertificate) {
    await run('openssl', ['req', '-new', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1',
      '-subj', '/CN=127.0.0.1', '-addext', 'subjectAltName=IP:127.0.0.1',
      '-addext', 'basicConstraints=critical,CA:FALSE', '-out', certPath, '-keyout', tlsKey], { timeout: 10_000, signal });
    await chmod(tlsKey, 0o600);
  }
  const certificate = await readFile(certPath);
  const spki = createHash('sha256').update(new X509Certificate(certificate).publicKey.export({ type: 'spki', format: 'der' })).digest('base64');
  const role = `web_im_gateway_${randomUUID().replaceAll('-', '')}`;
  const password = randomBytes(24).toString('hex');
  await sql(`CREATE ROLE ${role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD '${password}';
    GRANT ab_im_app TO ${role}; GRANT ab_im_worker TO ${role} WITH INHERIT FALSE, SET TRUE;`);
  let child;
  try {
    signal?.throwIfAborted();
    const database = new URL(databaseUrl);
    database.username = role;
    database.password = password;
    database.searchParams.set('options', '-c role=ab_im_app -c search_path=ab_im,public');
    // libpq URI options use percent-encoded spaces; form-encoded '+' is a literal plus.
    database.search = database.search.replaceAll('+', '%20');
    const logPath = path.join(directory, `${role}.log`);
    const log = openSync(logPath, 'wx', 0o600);
    try {
      child = spawn(gatewayBinary, [], { cwd: directory, stdio: ['ignore', log, log], env: {
        RUN_MODE: 'development', RUST_LOG: 'warn', IM_RPC_RATE_LIMIT_MAX_REQUESTS: '1000', SERVER_HOST: listenHost, SERVER_PORT: String(gatewayPort),
        APP_TLS_ENABLED: 'true', TLS_CERT_PATH: certPath, TLS_KEY_PATH: tlsKey,
        IM_JWT_KEY_FILE: path.join(directory, 'im-jwt'), DATABASE_URL: database.href,
        REDIS_URL: redisUrl, REDIS_KEY_PREFIX: redisKeyPrefix, MP_IM_POD_UID: randomUUID(),
        UPDATES_CLUSTER_TOTAL_SHARDS: '2', MP_WIRE2_SERVER_STATIC_KEYS: keys.noisePrivateKey.toString('hex'),
        MP_WIRE2_SIGNED_KEYSET: path.join(directory, 'wire-keyset.json'),
        MP_WIRE2_ENVELOPE_V2_HOSTS: JSON.stringify([{ app_ref: receipt.host_ref, app_id: receipt.app_id, tenant_id: tenant }]),
        EXTERNAL_PUSH_RETRY_WORKER_ENABLED: String(webPush?.exerciseRetry ?? false),
        ...(turn && {
          P2P_CALL_TURN_URLS: turn.turnUrls.join(','),
          P2P_CALL_TURN_USERNAME: turn.turnUsername,
          P2P_CALL_TURN_CREDENTIAL: turn.turnCredential,
          P2P_CALL_ICE_TTL_SECONDS: '60',
        }),
        ...(webPush && {
          IM_WEB_PUSH_VAPID_KEY_FILE: webPush.vapidKeyFile,
          IM_WEB_PUSH_STORAGE_KEY_FILE: webPush.storageKeyFile,
          IM_WEB_PUSH_SUBJECT: webPush.subject,
          IM_WEB_PUSH_ORIGINS: webPush.origins.join(','),
          ...(webPush.caFile && { IM_WEB_PUSH_CA_FILE: webPush.caFile }),
          ...(webPush.exerciseRetry && { EXTERNAL_PUSH_RETRY_WORKER_INTERVAL_SECONDS: '1',
            EXTERNAL_PUSH_RETRY_WORKER_BASE_BACKOFF_SECONDS: '1' }),
        }),
        ...(attachmentStorage && {
          IM_ATTACHMENT_S3_ENDPOINT: attachmentStorage.MP_TEST_ATTACHMENT_S3_ENDPOINT,
          IM_ATTACHMENT_S3_BUCKET: attachmentStorage.MP_TEST_ATTACHMENT_S3_BUCKET,
          IM_ATTACHMENT_S3_REGION: 'us-east-1',
          IM_ATTACHMENT_S3_ACCESS_KEY: attachmentStorage.MP_TEST_ATTACHMENT_S3_ACCESS_KEY,
          IM_ATTACHMENT_S3_SECRET_KEY: attachmentStorage.MP_TEST_ATTACHMENT_S3_SECRET_KEY,
          IM_ATTACHMENT_S3_DIRECT_UPLOAD: String(attachmentDirectUpload),
        }),
      } });
    } finally { closeSync(log); }
    const origin = `https://127.0.0.1:${gatewayPort}`;
    await waitForReady(child, `${origin}/api/v1/health/ready`, logPath, (url, options) => new Promise((resolve, reject) => {
      const request = get(url, { ca: certificate, signal: options.signal }, (response) => {
        response.resume();
        resolve({ ok: response.statusCode === 200 });
      });
      request.on('error', (error) => {
        if (error.code === 'ECONNREFUSED') resolve({ ok: false });
        else reject(error);
      });
    }), signal);
    return { origin, browserArgs: [`--ignore-certificate-errors-spki-list=${spki}`],
      ...(webPush && { webPushGatewayOrigin: origin, webPushGatewayCa: certificate }),
      async stop() { await stopProcess(child); await sql(`DROP ROLE ${role};`); },
    };
  } catch (error) {
    await stopProcess(child);
    await sql(`DROP ROLE ${role};`);
    throw error;
  }
}
