import { createServer } from 'node:http';
import { readFile, realpath } from 'node:fs/promises';
import path from 'node:path';

/** Matches the built assets that the acceptance HTTP server can serve. */
export const browserAssetPath = /^\/assets\/[a-zA-Z0-9_-][a-zA-Z0-9._-]*\.(?:js|css|wasm)$/;
const appPage = /^(?:\/|\/im\/?|\/login|\/im\/c\/conv_[0-9a-f]{64})$/;
/** Notices and instructions shipped alongside the compiled application and its source archive. */
export const deliveryDocuments = Object.freeze([
  'LICENSE', 'THIRD_PARTY_NOTICES.md', 'THIRD_PARTY_LICENSES.json', 'SDK-WASM-LICENSE', 'UUID-LICENSE',
  'DEPLOYMENT.md', 'CAPABILITIES.md', 'TWEB_SOURCES.md', 'SDK-WASM-RUST-LICENSES.json', 'SDK-WASM-RUST-COPYRIGHT.html.gz',
]);
const publicFiles = new Set(['/SHA256SUMS', '/WEB-IM-SOURCES.tar.gz', '/im-push-worker.js',
  ...deliveryDocuments.map((file) => `/${file}`)]);
const types = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8', '.wasm': 'application/wasm', '.json': 'application/json; charset=utf-8',
  '.gz': 'application/gzip' };

/** Accepts one CSP-safe origin from the local deployment configuration. */
function connectionOrigin(value, gateway) {
  let address;
  try { address = new URL(value); }
  catch { throw new Error('Expected an exact connection origin'); }
  const loopback = ['localhost', '127.0.0.1', '[::1]'].includes(address.hostname);
  const allowedScheme = gateway ? address.protocol === 'wss:' : address.protocol === 'https:' || (loopback && address.protocol === 'http:');
  if (!allowedScheme || address.origin !== value || !/^(?:[a-z0-9.-]+|\[[a-f0-9:]+\])$/.test(address.hostname)) {
    throw new Error('Expected an exact connection origin');
  }
  return address.origin;
}

/** Restricts connections to Auth on the page origin and the configured IM endpoints. */
function contentSecurityPolicy({ gatewayOrigin, attachmentUploadOrigin }) {
  const connections = ["'self'"];
  if (gatewayOrigin !== undefined) connections.push(connectionOrigin(gatewayOrigin, true));
  if (attachmentUploadOrigin !== undefined) connections.push(connectionOrigin(attachmentUploadOrigin, false));
  return ["default-src 'self'", `connect-src ${connections.join(' ')}`, "script-src 'self' 'wasm-unsafe-eval'",
    "style-src 'self' 'unsafe-inline'", "img-src 'self' blob:", "media-src 'self' blob:",
    "worker-src 'self'", "object-src 'none'", "base-uri 'none'", "form-action 'self'"].join('; ');
}

/** Serves only the built IM application and the existing same-origin Auth routes. */
export async function createDockerAcceptanceWeb(directory, authHost, origins = {}) {
  const policy = contentSecurityPolicy(origins);
  const release = path.resolve(directory);
  await readFile(path.join(release, 'index.html'));
  return createServer(async (request, response) => {
    let pathname;
    try { pathname = new URL(request.url, 'http://127.0.0.1').pathname; }
    catch { response.writeHead(400).end(); return; }
    if (pathname.startsWith('/api/im-auth/') || pathname === '/oauth2/im:credentials') {
      authHost.emit('request', request, response);
      return;
    }
    if (request.method !== 'GET' && request.method !== 'HEAD') {
      response.writeHead(405, { allow: 'GET, HEAD' }).end();
      return;
    }
    const file = appPage.test(pathname) ? '/index.html' : pathname;
    if (file !== '/index.html' && !browserAssetPath.test(file) && !publicFiles.has(file)) {
      response.writeHead(404).end();
      return;
    }
    try {
      // An atomic release switch applies to the next request. Resolve the root once for this response.
      const dist = await realpath(release);
      const source = await realpath(path.join(dist, file));
      if (!source.startsWith(dist + path.sep)) {
        response.writeHead(404).end();
        return;
      }
      const data = await readFile(source);
      response.writeHead(200, {
        'content-type': types[path.extname(file)] ?? 'text/plain; charset=utf-8',
        'content-length': data.byteLength,
        'cache-control': 'no-store',
        'x-content-type-options': 'nosniff',
        ...((file === '/index.html' || file === '/im-push-worker.js') && { 'content-security-policy': policy }),
      });
      response.end(request.method === 'HEAD' ? undefined : data);
    } catch {
      response.writeHead(404).end();
    }
  });
}
