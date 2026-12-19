import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { releaseId } from '../../scripts/contract/release-id.mjs';

const versionPath = '/api/v1/version';
const root = new URL('../../', import.meta.url);

/** Embeds the same release identifier as the server, using the server's dev default locally. */
export function contractVersionPlugin(releaseBuild) {
  const { contract_hash: hash } = JSON.parse(readFileSync(new URL('docs/contracts/catalog.json', root), 'utf8'));
  if (!/^[0-9a-f]{8}$/.test(hash)) throw new Error('Missing valid contract_hash in the API catalog.');
  const explicit = process.env.MP_CONTRACT_RELEASE_ID?.trim();
  const version = explicit || (releaseBuild ? releaseId(fileURLToPath(root)) : `dev-${hash}`);
  if (!/^[A-Za-z0-9][A-Za-z0-9._+-]*$/.test(version) || !version.endsWith(`-${hash}`)) {
    throw new Error(`MP_CONTRACT_RELEASE_ID must be a valid identifier ending in -${hash}.`);
  }
  return {
    name: 'console-contract-version',
    transformIndexHtml() {
      return [{ tag: 'meta', attrs: { name: 'contract_release_id', content: version }, injectTo: 'head' }];
    }
  };
}

/** Proxies the same-origin version read to the console's configured gateway during development. */
export function contractVersionProxy(baseUrl) {
  const target = new URL(baseUrl);
  target.pathname = target.pathname.replace(/\/api\/v1\/(dev|tenant|admin)\/*$/, '').replace(/\/+$/, '');
  return { [versionPath]: { target: target.href, changeOrigin: true } };
}
