import { execFile, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { readFile, readdir, realpath } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { requireBrowserDockerMatrixSdkExports } from './browser-sdk-requirements.mjs';
import { browserAssetPath, deliveryDocuments } from './docker-acceptance-web.mjs';

const run = promisify(execFile);
const archivedBindings = 'sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js';
const archivedBinary = 'sdk/bindings-wasm/pkg-web/mp_sdk_wasm_bg.wasm';
const sdk = new URL('../../../../sdk/bindings-wasm/pkg-web/', import.meta.url);
const workspace = new URL('../../../../', import.meta.url);
const digest = (bytes) => createHash('sha256').update(bytes).digest('hex');
const reviewedDeliveryFiles = [
  { output: 'TWEB_SOURCES.md', label: ' tweb 来源记录', source: 'web/apps/im/third_party/tweb/SOURCES.md' },
  { output: 'LICENSE', label: ' GPL 许可文本', source: 'web/apps/im/LICENSE', additionalMember: 'web/apps/im/public/LICENSE' },
  { output: 'CAPABILITIES.md', label: '能力台账', source: 'docs/architecture/standalone-web-im-capabilities.md' },
];
const upstreamRuntime = /(?:telegram\.(?:org|me|dog)|(?<![\w.])t\.me\/|tg:\/\/|(?:^|\W)(?:mtproto|telegram-mtproto|telegram-web-app)(?:\W|$)|VITE_(?:TELEGRAM_[A-Z_]+|MTPROTO_[A-Z_]+|API_(?:ID|HASH))|TELEGRAM_API_(?:ID|HASH))/i;

/** Rejects upstream protocol, default endpoints and account configuration in servable browser artifacts. */
function requireIndependentRuntime(file, bytes) {
  if (upstreamRuntime.test(bytes.toString('latin1'))) throw new Error(`浏览器资产包含 Telegram 运行配置 ${file}`);
}

/** Compares the delivered and archived documents with their reviewed worktree sources. */
async function verifyReviewedDeliveryFiles(dist, archive) {
  const { stdout } = await run('tar', ['-tzf', archive], { encoding: 'utf8', timeout: 10_000, maxBuffer: 1024 * 1024 });
  const entries = stdout.trimEnd().split('\n');
  for (const { output, source, label, additionalMember } of reviewedDeliveryFiles) {
    const [reviewed, emitted] = await Promise.all([
      readFile(new URL(source, workspace)), readFile(path.join(dist, output)),
    ]);
    if (!emitted.equals(reviewed)) throw new Error(`交付的${label}与受检源码不一致 ${output}`);
    for (const member of additionalMember ? [source, additionalMember] : [source]) {
      if (entries.filter((entry) => entry === member).length !== 1) throw new Error(`静态源码包需要唯一的${label} ${member}`);
      const { stdout: saved } = await run('tar', ['-xOzf', archive, '--', member], {
        encoding: 'buffer', timeout: 10_000, maxBuffer: 1024 * 1024,
      });
      if (!saved.equals(reviewed)) throw new Error(`源码包中的${label}与受检源码不一致 ${member}`);
    }
  }
}

/** Verifies the probed SDK and the browser and delivery files to be served by the matrix. */
export async function verifyStaticSdk(dist) {
  const inventory = await readFile(path.join(dist, 'SHA256SUMS'), 'utf8');
  const entries = [...inventory.matchAll(/^([a-f0-9]{64})  (assets\/[\w.-]+\.wasm)$/gm)];
  if (entries.length !== 1) throw new Error('Docker 浏览器矩阵需要清单中有唯一一份 WASM');
  const [[, listed, asset]] = entries;
  const source = new URL('mp_sdk_wasm_bg.wasm', sdk);
  const [emittedWasm, currentWasm] = await Promise.all([readFile(path.join(dist, asset)), readFile(source)]);
  if (digest(emittedWasm) !== listed || digest(currentWasm) !== listed) throw new Error('静态产物与受检 Web SDK 的 WASM 不一致');
  requireIndependentRuntime(asset, emittedWasm);

  const archives = [...inventory.matchAll(/^([a-f0-9]{64})  WEB-IM-SOURCES\.tar\.gz$/gm)];
  if (archives.length !== 1) throw new Error('Docker 浏览器矩阵需要清单中有唯一一份 Web 源码包');
  const archive = path.join(dist, 'WEB-IM-SOURCES.tar.gz');
  if (digest(await readFile(archive)) !== archives[0][1]) throw new Error('静态 Web 源码包与校验清单不一致');
  const { stdout: archived } = await run('tar', ['-xOzf', archive, '--', archivedBindings], {
    encoding: 'buffer', timeout: 10_000, maxBuffer: 4 * 1024 * 1024,
  });
  const current = await readFile(new URL('mp_sdk_wasm.js', sdk));
  if (!archived.equals(current)) throw new Error('静态源码包中的 Web SDK JavaScript 绑定与受检包不一致');
  const { stdout: archivedWasm } = await run('tar', ['-xOzf', archive, '--', archivedBinary], {
    encoding: 'buffer', timeout: 10_000, maxBuffer: 64 * 1024 * 1024,
  });
  if (digest(archivedWasm) !== listed) throw new Error('静态源码包中的 WASM 与受检 Web SDK 不一致');

  const inventoryFiles = [...inventory.matchAll(/^([a-f0-9]{64})  (.+)$/gm)];
  const browserFiles = inventoryFiles.filter(([, , file]) =>
    file === 'index.html' || file === 'im-push-worker.js' || browserAssetPath.test(`/${file}`));
  const files = new Set(browserFiles.map(([, , file]) => file));
  const hasAppScript = browserFiles.some(([, , file]) => file.startsWith('assets/') && file.endsWith('.js'));
  if (!files.has('index.html') || !files.has('im-push-worker.js') || !hasAppScript || files.size !== browserFiles.length) {
    throw new Error('Docker 浏览器矩阵需要校验清单中的页面入口、Worker 和浏览器脚本');
  }
  for (const name of await readdir(path.join(dist, 'assets'))) {
    const file = `assets/${name}`;
    if (browserAssetPath.test(`/${file}`) && !files.has(file)) throw new Error(`浏览器资产未列入校验清单 ${file}`);
  }
  for (const [, hash, file] of browserFiles) {
    if (file === asset) continue;
    const bytes = await readFile(path.join(dist, file));
    if (digest(bytes) !== hash) throw new Error(`浏览器入口或脚本与校验清单不一致 ${file}`);
    requireIndependentRuntime(file, bytes);
  }
  for (const file of deliveryDocuments) {
    const records = inventoryFiles.filter(([, , name]) => name === file);
    if (records.length !== 1) throw new Error(`校验清单须包含唯一交付文件条目 ${file}`);
    if (digest(await readFile(path.join(dist, file))) !== records[0][1]) {
      throw new Error(`交付文件与校验清单不一致 ${file}`);
    }
  }
  await verifyReviewedDeliveryFiles(dist, archive);
}

/** Runs each requirement against an independently owned Compose project. */
async function main() {
  const engines = ['chromium', 'webkit'];
  const requestedEngine = process.env.MP_BROWSER_ENGINE;
  if (requestedEngine !== undefined && !engines.includes(requestedEngine)) {
    throw new Error(`Docker 浏览器矩阵不支持浏览器引擎 ${requestedEngine}`);
  }
  await requireBrowserDockerMatrixSdkExports();
  const dist = await realpath(process.env.IM_DOCKER_WEB_DIST ?? fileURLToPath(new URL('../dist', import.meta.url)));
  await verifyStaticSdk(dist);
  const cwd = fileURLToPath(new URL('..', import.meta.url));
  const env = { ...process.env, IM_DOCKER_WEB_DIST: dist, IM_VERIFY_DOCKER_CONTENT: '1',
    IM_VERIFY_DOCKER_DEVICES: '1', IM_DOCKER_WEB_PUSH: '1' };
  delete env.NODE_TEST_CONTEXT;
  const args = ['--test', '--test-concurrency=1',
    'scripts/docker-acceptance.integration.test.mjs', 'scripts/browser-group-lifecycle.integration.test.mjs',
    'scripts/browser-attachment-writes.integration.test.mjs', 'scripts/browser-message-operations.integration.test.mjs',
    'scripts/browser-call-wire2.integration.test.mjs'];
  for (const engine of requestedEngine === undefined ? engines : [requestedEngine]) {
    process.stdout.write(`Docker 浏览器矩阵运行 ${engine}\n`);
    const child = spawn(process.execPath, args, {
      cwd, stdio: 'inherit', env: { ...env, MP_BROWSER_ENGINE: engine },
    });
    const [code, signal] = await once(child, 'exit');
    if (code !== 0) {
      process.stderr.write(`Docker 浏览器矩阵 ${engine} 未通过${signal ? ` (${signal})` : ''}\n`);
      process.exitCode = code ?? 1;
      return;
    }
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try { await main(); }
  catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
  }
}
