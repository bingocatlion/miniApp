import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { pathToFileURL } from 'node:url';
import { createMockAuth } from './auth.mjs';

const catalog = JSON.parse(readFileSync(new URL('../../../docs/contracts/catalog.json', import.meta.url), 'utf8'));
const errors = JSON.parse(readFileSync(new URL('../../../docs/contracts/error-codes.json', import.meta.url), 'utf8'));
const codes = new Map(errors.codes.map(entry => [entry.code, entry]));
const routes = new Map(catalog.methods
  .filter(({ id }) => id.startsWith('auth.') || id === 'public.tenant_branding.get')
  .flatMap(({ id, routes }) => routes.map(({ surface, method, path }) => [`${method} ${path}`, { id, surface }])));
const branding = {
  tenant_ref: 'mp_tnt_0000000000000000000000000A', name: 'Mock Tenant', primary_color: '#0a7cff',
  logo_url: '', auth_issuer: '', locales: ['en-US', 'zh-CN', 'ja-JP']
};

/** Parses an optional JSON object within the fixture's request size limit. */
async function requestBody(req) {
  const chunks = [];
  let bytes = 0;
  for await (const chunk of req) {
    bytes += chunk.length;
    if (bytes > 8192) return null;
    chunks.push(chunk);
  }
  if (!bytes) return {};
  try {
    const body = JSON.parse(Buffer.concat(chunks));
    return body && typeof body === 'object' && !Array.isArray(body) ? body : null;
  } catch {
    return null;
  }
}

/** Sends a response using the catalog status and error key. */
function envelope(res, { code = 0, data, details }) {
  const { http, name, i18n_key } = codes.get(code);
  res.writeHead(http, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
  res.end(JSON.stringify({ code, message: name, data, details, error_key: code ? i18n_key : undefined }));
}

/** Starts the console contract fixture on IPv4 loopback with disposable credentials. */
export async function startConsoleMock({ port = 0, now = Date.now } = {}) {
  const authenticate = createMockAuth(now);
  const server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url, 'http://127.0.0.1');
      if (req.method === 'GET' && url.pathname === '/api/v1/version') {
        res.writeHead(200, { 'Content-Type': 'application/json', 'Cache-Control': 'no-store' });
        res.end(JSON.stringify({ build: 'mock', contract_release_id: `dev-${catalog.contract_hash}`, min_sdk_version: '0.1.0' }));
        return;
      }
      const route = routes.get(`${req.method} ${url.pathname}`);
      if (!route) return envelope(res, { code: 1002 });
      if (route.surface === 'public') return envelope(res, { data: branding });
      const body = await requestBody(req);
      if (body === null) return envelope(res, { code: 1001 });
      const bearer = req.headers.authorization?.match(/^Bearer (\S+)$/)?.[1];
      return envelope(res, authenticate(route.id, route.surface, body, bearer));
    } catch {
      if (!res.headersSent) return envelope(res, { code: 1000 });
      res.end();
    }
  });
  server.listen(port, '127.0.0.1');
  await once(server, 'listening');
  return {
    origin: `http://127.0.0.1:${server.address().port}`,
    async close() {
      const closed = once(server, 'close');
      server.close();
      server.closeAllConnections();
      await closed;
    }
  };
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const { origin } = await startConsoleMock({ port: Number(process.env.MP_CONSOLE_MOCK_PORT ?? 8081) });
  console.log(`Console mock listening at ${origin}`);
}
