import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { randomBytes, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import { closeSync, openSync } from 'node:fs';
import { createServer } from 'node:net';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { freeLoopbackPort, stopProcess, waitForReady } from './local-auth-runtime.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

const root = fileURLToPath(new URL('../../../..', import.meta.url));

/** Captures acknowledged SMTP envelopes on loopback without persisting their contents. */
async function startSmtpReceiver() {
  const delivered = [];
  const connections = new Set();
  const server = createServer((socket) => {
    connections.add(socket);
    socket.once('close', () => connections.delete(socket));
    socket.on('error', () => socket.destroy());
    const lines = createInterface({ input: socket, crlfDelay: Infinity });
    let recipient;
    let message = null;
    socket.write('220 im-browser-test ESMTP\r\n');
    lines.on('line', (line) => {
      if (message !== null) {
        if (line === '.') {
          delivered.push({ recipient, message });
          message = null;
          recipient = undefined;
          socket.write('250 Message accepted\r\n');
        } else {
          message += `${line}\r\n`;
          if (message.length > 64 * 1024) socket.destroy();
        }
      } else if (line === 'QUIT') socket.end('221 Bye\r\n');
      else if (line === 'DATA' && recipient) {
        message = '';
        socket.write('354 Send message\r\n');
      } else if (line === 'NOOP' || line.startsWith('EHLO ') || line.startsWith('MAIL FROM:')) {
        socket.write('250 OK\r\n');
      } else if (/^RCPT TO:<[^<>]+>$/.test(line)) {
        recipient = line.slice('RCPT TO:<'.length, -1);
        socket.write('250 OK\r\n');
      } else socket.write('500 Unsupported test command\r\n');
    });
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  return {
    origin: `smtp://127.0.0.1:${server.address().port}`,
    /** Consumes the oldest delivered code for this recipient without exposing the email body. */
    async codeFor(recipient) {
      for (let attempt = 0; attempt < 150; attempt += 1) {
        const index = delivered.findIndex((mail) => mail.recipient === recipient);
        if (index >= 0) {
          const [{ message }] = delivered.splice(index, 1);
          const bodyStart = message.indexOf('\r\n\r\n');
          assert.notEqual(bodyStart, -1, 'SMTP message must include a body');
          const quoted = message.slice(bodyStart + 4).replace(/=\r\n/g, '');
          const plain = Buffer.from(quoted.replace(/=([0-9a-f]{2})/gi, (_, hex) =>
            String.fromCharCode(Number.parseInt(hex, 16))), 'latin1').toString('utf8');
          const codes = plain.match(/(?<![0-9])[0-9]{6}(?![0-9])/g);
          assert.equal(codes?.length, 1, 'SMTP message must include one six-digit code');
          return codes[0];
        }
        await delay(100);
      }
      throw new Error('No matching email delivered by the local worker');
    },
    /** Stops all connections before releasing the loopback listener. */
    async stop() {
      for (const socket of connections) socket.destroy();
      await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
      delivered.length = 0;
    },
  };
}

/** Starts the production mail worker with the same restricted roles as its native contract test. */
export async function startMailGatewayRuntime(args) {
  const { databaseUrl, runtime, sql } = args;
  const role = `web_im_mail_${randomUUID().replaceAll('-', '')}`;
  const restricted = new URL(databaseUrl);
  assert.equal(restricted.hostname, '127.0.0.1');
  const relay = await startSmtpReceiver();
  restricted.username = role;
  restricted.password = randomBytes(24).toString('hex');
  let child;
  let gateway;
  /** Stops owned services before dropping the worker's isolated database role. */
  const stop = async () => {
    try { await Promise.all([stopProcess(child), gateway?.stop()]); }
    finally {
      try { await relay.stop(); }
      finally { await sql(`DROP ROLE IF EXISTS ${role}`); }
    }
  };
  try {
    await sql(`CREATE ROLE ${role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD '${restricted.password}';
      GRANT mp_platform_app,mp_notify_worker TO ${role};`);
    const port = await freeLoopbackPort();
    const project = path.join(root, 'crates/mp-server');
    const logPath = path.join(runtime.directory, 'mail-worker.log');
    const output = openSync(logPath, 'wx', 0o600);
    try {
      child = spawn(process.env.IM_LOCAL_SERVER_BIN ?? path.join(root, 'target/debug/mp-server'),
        ['serve', '--host', '127.0.0.1', '--port', String(port), '--workers', '1'], {
          cwd: project, stdio: ['ignore', output, output], env: {
            RUN_MODE: 'development', MP_ROLE: 'worker', DATABASE_URL: restricted.href,
            MAIL_TRANSPORT: 'smtp', SMTP_URL: relay.origin, MAIL_FROM_DOMAIN: 'example.invalid',
            LOG_FILE_ENABLED: 'false', AUDIT_BACKEND: 'none', STORAGE_BACKEND: 'local',
            CASBIN_MODEL_PATH: path.join(project, 'casbin/model.conf'),
            FS_LOCAL_BASE_PATH: path.join(runtime.directory, 'mail-worker-files'),
          },
        });
    } finally { closeSync(output); }
    await waitForReady(child, `http://127.0.0.1:${port}/api/v1/health/live`, logPath);
    gateway = await startLocalGatewayRuntime(args);
    return { ...gateway, codeFor: relay.codeFor, sql, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}
