import { spawn } from 'node:child_process';
import { closeSync, openSync } from 'node:fs';
import { createServer, request as requestHttp } from 'node:http';
import { randomBytes, randomUUID } from 'node:crypto';
import { once } from 'node:events';
import path from 'node:path';
import { freeLoopbackPort, stopProcess, waitForReady } from './local-auth-runtime.mjs';
import { startLocalGatewayRuntime } from './local-gateway-runtime.mjs';

const managedPaths = new Set(['/oauth2/session/devices', '/oauth2/session/devices:logout']);

/** Routes two real Auth endpoints from the scoped native fixture, leaving the existing Auth issuer intact. */
function splitAuthListener(authOrigin, managedOrigin) {
  return createServer((incoming, response) => {
    const route = new URL(incoming.url, authOrigin);
    const upstreamUrl = new URL(managedPaths.has(route.pathname) ? managedOrigin : authOrigin);
    upstreamUrl.pathname = route.pathname;
    upstreamUrl.search = route.search;
    const upstream = requestHttp(upstreamUrl, { method: incoming.method, headers: incoming.headers }, (reply) => {
      response.writeHead(reply.statusCode, reply.headers);
      reply.pipe(response);
    });
    upstream.on('error', () => {
      if (response.headersSent) response.destroy();
      else response.writeHead(502).end();
    });
    upstream.setTimeout(5_000, () => upstream.destroy());
    incoming.pipe(upstream);
  });
}

/** Runs the normal Wire2 fixture, optionally pairing its Auth binary with current worktree device routes. */
export async function startLocalManagedDeviceGateway(options) {
  const gateway = await startLocalGatewayRuntime(options);
  const binary = process.env.IM_LOCAL_MANAGED_DEVICE_AUTH_BIN;
  if (!binary) return gateway;
  const { runtime, databaseUrl, sql } = options;
  const role = `web_im_device_auth_${randomUUID().replaceAll('-', '')}`;
  const password = randomBytes(24).toString('hex');
  let child;
  let proxy;
  let roleCreated = false;
  /** Releases only the resources created for this device-management acceptance run. */
  const stop = async () => {
    const failures = [];
    for (const clean of [
      () => proxy?.listening && new Promise((resolve) => proxy.close(resolve)),
      () => stopProcess(child),
      () => gateway.stop(),
      () => roleCreated && sql(`DROP ROLE ${role};`),
    ]) {
      try { await clean(); } catch (error) { failures.push(error); }
    }
    if (failures.length) throw new AggregateError(failures, 'Managed device fixture cleanup failed');
  };
  try {
    await sql(`CREATE ROLE ${role} LOGIN NOSUPERUSER NOBYPASSRLS PASSWORD '${password}'; GRANT mp_auth_app TO ${role};`);
    roleCreated = true;
    const database = new URL(databaseUrl);
    database.username = role;
    database.password = password;
    const port = await freeLoopbackPort();
    const managedOrigin = `http://127.0.0.1:${port}`;
    const logPath = path.join(runtime.directory, 'managed-device-auth.log');
    const output = openSync(logPath, 'wx', 0o600);
    try {
      child = spawn(binary, [], { cwd: runtime.directory, stdio: ['ignore', output, output],
        env: { WEB_IM_AUTH_LISTEN: `127.0.0.1:${port}`, WEB_IM_AUTH_DATABASE_URL: database.href } });
    } finally { closeSync(output); }
    await waitForReady(child, `${managedOrigin}/api/v1/health/live`, logPath);
    proxy = splitAuthListener(runtime.origin, managedOrigin).listen(0, '127.0.0.1');
    await once(proxy, 'listening');
    return { ...gateway, authOrigin: `http://127.0.0.1:${proxy.address().port}`, stop };
  } catch (error) {
    await stop();
    throw error;
  }
}
