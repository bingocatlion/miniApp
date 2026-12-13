import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFile, mkdir, mkdtemp, readFile, readdir, realpath, rename, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { promisify } from 'node:util';
import { fileURLToPath } from 'node:url';
import { createDockerAcceptanceWeb, deliveryDocuments } from './docker-acceptance-web.mjs';
import { parseDockerAcceptanceTurn } from './docker-acceptance-turn.mjs';
import { seedFullWidthHistory } from './browser-dm-fixture.mjs';

const run = promisify(execFile);
const compose = fileURLToPath(new URL('../../../../deploy/local/web-im/compose.yml', import.meta.url));
const app = fileURLToPath(new URL('..', import.meta.url));
const capabilityLedger = 'docs/architecture/standalone-web-im-capabilities.md';
const contentSdkMethods = [
  'getCurrentBasicGroup', 'getWire2BasicGroupRoster', 'get_local_dialogs_page', 'getHistory', 'queueWire2Text',
  'createWire2BasicGroup', 'changeWire2BasicGroupMembership', 'editWire2BasicGroupInfo', 'queueWire2TextReply',
  'uploadWire2Attachment', 'queueWire2Attachment', 'downloadWire2Attachment', 'downloadWire2AttachmentRange',
  'abortWire2MultipartAttachment',
  'queueWire2TextEdit', 'queueWire2Reaction', 'queueWire2Forward', 'queueWire2Retract',
  'searchWire2Messages', 'setWire2DialogPinned', 'setWire2DialogUnread', 'setWire2Typing',
];
const matrixSuites = [
  'docker-acceptance', 'browser-group-lifecycle', 'browser-attachment-writes', 'browser-message-operations', 'browser-call-wire2',
];
const callSdkMethods = [
  'registerWire2RelayCallEndpoint', 'subscribeWire2P2pCalls', 'pullWire2P2pMailbox',
  'openWire2P2pCall', 'listWire2CallDevices', 'getWire2TurnGrant',
  'publishWire2CallDeviceKey', 'getWire2CallDeviceKey', 'getWire2OwnCallKeyRevision',
];
const privateMessageSdkMethods = [
  'configureProtocolRuntimeFromPlatform', 'getConfirmedImScope', 'set_update_listener',
  'searchImUsers', 'getImUserProfile', 'getWire2OutboxStatus', 'markRead', 'disconnect',
];
const matrixSdkMethods = [...privateMessageSdkMethods, ...contentSdkMethods, ...callSdkMethods];

test('should select both device logout receipts through the public Docker device command', async () => {
  const { scripts } = JSON.parse(await readFile(path.join(app, 'package.json'), 'utf8'));
  const command = scripts['test:acceptance:docker:devices'];
  assert.match(command, /^IM_VERIFY_DOCKER_DEVICES=1 /);
  const [, pattern] = /--test-name-pattern='([^']+)'/.exec(command);
  const env = { ...process.env, IM_VERIFY_DOCKER_DEVICES: '0' };
  delete env.NODE_TEST_CONTEXT;
  const { stdout } = await run(process.execPath, ['--test', '--test-reporter=tap',
    `--test-name-pattern=${pattern}`, 'scripts/docker-acceptance.integration.test.mjs'], {
    cwd: app, env, timeout: 15000,
  });
  assert.match(stdout, /ok \d+ - should remotely log out only the selected device in a fresh Linux Docker stack # SKIP/);
  assert.match(stdout, /ok \d+ - should reconcile a committed remote device logout with a lost response in a fresh Linux Docker stack # SKIP/);
});

/** Encodes a fixture section length in unsigned LEB128. */
function wasmLength(length) {
  if (length < 128) return [length];
  return [(length & 127) | 128, ...wasmLength(length >>> 7)];
}

/** Exports no-op functions, optionally depending on a JavaScript import from a different binding. */
function matrixFixtureWasm(methods, bridge) {
  const importedFunction = bridge ? 1 : 0;
  const imports = bridge ? [1, ...['browserFixture', bridge].flatMap((name) => {
    const bytes = Buffer.from(name);
    return [...wasmLength(bytes.length), ...bytes];
  }), 0, 0] : [];
  const exports = methods.flatMap((method) => {
    const name = Buffer.from(`messagingclient_${method}`);
    return [...wasmLength(name.length), ...name, 0, importedFunction];
  });
  const exportSection = [...wasmLength(methods.length), ...exports];
  return Buffer.from([
    0, 97, 115, 109, 1, 0, 0, 0,
    1, 4, 1, 0x60, 0, 0,
    ...(bridge ? [2, ...wasmLength(imports.length), ...imports] : []),
    3, 2, 1, 0,
    7, ...wasmLength(exportSection.length), ...exportSection,
    10, 4, 1, 2, 0, 0x0b,
  ]);
}

/** Uses a real WebAssembly instantiation on the minimal binding fixture. */
function matrixFixtureBindings(methods) {
  return `export class MessagingClient { ${methods.map((method) => `${method}() {}`).join('\n')} }
export default async function initialize({ module_or_path }) {
  return new WebAssembly.Instance(module_or_path, { browserFixture: {} }).exports;
}
`;
}

test('should verify a standalone SDK candidate independently of the installed Web SDK', async () => {
  const directory = await mkdtemp(path.join(tmpdir(), 'web-im-sdk-candidate-'));
  try {
    const packageDir = path.join(directory, 'candidate with spaces');
    const scriptDir = path.join(directory, 'scripts');
    await Promise.all([mkdir(packageDir), mkdir(scriptDir)]);
    for (const name of ['verify-standalone-sdk.mjs', 'browser-sdk-export-check.mjs']) {
      await copyFile(path.join(app, 'scripts', name), path.join(scriptDir, name));
    }
    const required = matrixSdkMethods;
    const missingJavaScript = 'publishWire2CallDeviceKey';
    const missingWasm = 'getWire2CallDeviceKey';
    const glue = path.join(packageDir, 'mp_sdk_wasm.js');
    const wasm = path.join(packageDir, 'mp_sdk_wasm_bg.wasm');
    const writeBindings = (methods) => writeFile(glue, matrixFixtureBindings(methods));
    const verify = () => run(process.execPath, [path.join(scriptDir, 'verify-standalone-sdk.mjs'), packageDir], { timeout: 5000 });
    await writeFile(path.join(packageDir, 'package.json'), '{"type":"module"}');
    await writeBindings(required.filter((method) => method !== missingJavaScript));
    await writeFile(wasm, matrixFixtureWasm(required.filter((method) => method !== missingWasm)));
    await assert.rejects(verify(), ({ code, stderr }) => {
      assert.equal(code, 1);
      assert.match(stderr, /JavaScript 方法 publishWire2CallDeviceKey/);
      assert.match(stderr, /WASM 二进制缺少函数导出 getWire2CallDeviceKey/);
      return true;
    });
    await writeFile(wasm, 'invalid candidate wasm');
    await assert.rejects(verify(), ({ code, stderr }) => {
      assert.equal(code, 1);
      assert.match(stderr, /JavaScript 方法 publishWire2CallDeviceKey/);
      assert.match(stderr, /无法读取或解析 WASM 二进制/);
      return true;
    });
    await writeBindings(required.filter((method) => method !== 'searchImUsers'));
    await writeFile(wasm, matrixFixtureWasm(required.filter((method) => method !== 'configureProtocolRuntimeFromPlatform')));
    await assert.rejects(verify(), ({ code, stderr }) => {
      assert.equal(code, 1);
      assert.match(stderr, /JavaScript 方法 searchImUsers/);
      assert.match(stderr, /WASM 二进制缺少函数导出 configureProtocolRuntimeFromPlatform/);
      return true;
    });
    await writeBindings(required);
    await writeFile(wasm, matrixFixtureWasm(required));
    const candidateFiles = await readdir(packageDir);
    const candidateBytes = () => Promise.all(candidateFiles.map((name) => readFile(path.join(packageDir, name))));
    const before = await candidateBytes();
    const { stdout } = await verify();
    assert.match(stdout, /独立 Web IM SDK 导出检查通过/);
    assert.deepEqual(await readdir(packageDir), candidateFiles);
    assert.deepEqual(await candidateBytes(), before);
    assert.deepEqual(await readdir(directory), ['candidate with spaces', 'scripts']);
  } finally { await rm(directory, { recursive: true, force: true }); }
});

/** Exercises the public npm command independently of the real generated SDK version. */
async function withMatrixSdk(methods, check) {
  const directory = await mkdtemp(path.join(tmpdir(), 'web-im-docker-matrix-'));
  try {
    const marker = path.join(directory, 'docker-called');
    const testApp = path.join(directory, 'web/apps/im');
    const sdk = path.join(directory, 'sdk/bindings-wasm/pkg-web');
    await Promise.all([mkdir(path.join(testApp, 'scripts'), { recursive: true }), mkdir(sdk, { recursive: true }),
      mkdir(path.join(testApp, 'dist/assets'), { recursive: true }),
      mkdir(path.join(directory, path.dirname(capabilityLedger)), { recursive: true })]);
    const files = ['package.json', 'scripts/docker-acceptance-matrix.mjs', 'scripts/browser-sdk-requirements.mjs',
      'scripts/browser-sdk-export-check.mjs', 'scripts/docker-acceptance-web.mjs', 'LICENSE', 'public/LICENSE', 'third_party/tweb/SOURCES.md'];
    await Promise.all(['public', 'third_party/tweb'].map((dir) => mkdir(path.join(testApp, dir), { recursive: true })));
    await Promise.all(files.map((file) => copyFile(path.join(app, file), path.join(testApp, file))));
    await copyFile(path.resolve(app, '../../..', capabilityLedger), path.join(directory, capabilityLedger));
    await writeFile(path.join(sdk, 'package.json'), '{"type":"module"}');
    await writeFile(path.join(sdk, 'mp_sdk_wasm.js'), matrixFixtureBindings(methods));
    await writeFile(path.join(sdk, 'mp_sdk_wasm_bg.wasm'), matrixFixtureWasm(methods));
    await writeFile(path.join(directory, 'docker'), '#!/bin/sh\ntouch "$WEB_IM_DOCKER_TEST_MARKER"\nexit 1\n', { mode: 0o755 });
    const invoke = (engine) => {
      const env = { ...process.env, PATH: `${directory}:${process.env.PATH}`,
        IM_DOCKER_WEB_DIST: path.join(testApp, 'dist'), WEB_IM_DOCKER_TEST_MARKER: marker };
      delete env.MP_BROWSER_ENGINE;
      if (engine !== undefined) env.MP_BROWSER_ENGINE = engine;
      return run('npm', ['run', 'test:acceptance:docker:matrix', '--silent'], { cwd: testApp, env });
    };
    await check(invoke, path.join(testApp, 'dist'), sdk, path.join(testApp, 'scripts'));
    await assert.rejects(stat(marker), { code: 'ENOENT' });
  } finally { await rm(directory, { recursive: true, force: true }); }
}

test('should report independent SDK binding and binary gaps before the Docker content matrix starts', async () => {
  await withMatrixSdk(['getHistory', 'queueWire2Text'], async (invoke, _dist, sdk) => {
    await writeFile(path.join(sdk, 'mp_sdk_wasm_bg.wasm'), matrixFixtureWasm(['getHistory', 'createWire2BasicGroup']));
    await assert.rejects(invoke(), ({ stderr }) => {
      const [bindings, binary] = stderr.trim().split('\n');
      assert.match(bindings, /Docker 浏览器矩阵缺少 WASM 导出对应的 JavaScript 方法/);
      assert.match(bindings, /createWire2BasicGroup/);
      assert.doesNotMatch(bindings, /queueWire2Text(?:、|$)/);
      assert.match(binary, /Docker 浏览器矩阵的 WASM 二进制缺少函数导出/);
      assert.match(binary, /queueWire2Text(?:、|$)/);
      assert.doesNotMatch(binary, /createWire2BasicGroup/);
      assert.match(binary, /downloadWire2Attachment/);
      return true;
    });
  });
});

test('should reject missing private messaging bindings and binary exports before probing Docker', async () => {
  await withMatrixSdk(matrixSdkMethods.filter((method) => method !== 'searchImUsers'), async (invoke, _dist, sdk) => {
    await writeFile(path.join(sdk, 'mp_sdk_wasm_bg.wasm'),
      matrixFixtureWasm(matrixSdkMethods.filter((method) => method !== 'configureProtocolRuntimeFromPlatform')));
    await assert.rejects(invoke(), ({ stderr }) => {
      const [bindings, binary] = stderr.trim().split('\n');
      assert.match(bindings, /JavaScript 方法 searchImUsers$/);
      assert.match(binary, /WASM 二进制缺少函数导出 configureProtocolRuntimeFromPlatform$/);
      return true;
    });
  });
});

test('should retain the missing bindings report when the matrix cannot parse its WASM binary', async () => {
  await withMatrixSdk(['getHistory'], async (invoke, _dist, sdk) => {
    await writeFile(path.join(sdk, 'mp_sdk_wasm_bg.wasm'), 'corrupt binary fixture');
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /缺少 WASM 导出对应的 JavaScript 方法 .*queueWire2Text/);
      assert.match(stderr, /无法读取或解析 WASM 二进制/);
      assert.doesNotMatch(stderr, /Docker 浏览器矩阵运行/);
      return true;
    });
  });
});

test('should reject stale static WASM before the Docker matrix starts', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist) => {
    await writeFile(path.join(dist, 'SHA256SUMS'), `${'0'.repeat(64)}  assets/fixture.wasm\n`);
    await writeFile(path.join(dist, 'assets/fixture.wasm'), 'static fixture');
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /静态产物与受检 Web SDK 的 WASM 不一致/);
      return true;
    });
  });
});

/** Creates a minimal static package with independent binary and source archive inputs. */
async function writeMatrixRelease(dist, sdk, { archivedBindings, archivedProvenance, archivedCapabilities } = {}) {
  const archive = 'WEB-IM-SOURCES.tar.gz';
  const sourceRoot = path.join(path.dirname(dist), 'release-source');
  const archivedFile = 'sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js';
  const archivedWasm = 'sdk/bindings-wasm/pkg-web/mp_sdk_wasm_bg.wasm';
  const attribution = 'web/apps/im/third_party/tweb/SOURCES.md';
  const appLicense = 'web/apps/im/LICENSE';
  const publicLicense = 'web/apps/im/public/LICENSE';
  const currentBindings = await readFile(path.join(sdk, 'mp_sdk_wasm.js'));
  const wasm = await readFile(path.join(sdk, 'mp_sdk_wasm_bg.wasm'));
  const provenance = await readFile(path.join(app, 'third_party/tweb/SOURCES.md'));
  const license = await readFile(path.join(app, 'LICENSE'));
  const capabilities = await readFile(path.resolve(app, '../../..', capabilityLedger));
  const archivedFiles = [[archivedFile, archivedBindings ?? currentBindings], [archivedWasm, wasm],
    [attribution, archivedProvenance ?? provenance], [appLicense, license], [publicLicense, license],
    [capabilityLedger, archivedCapabilities ?? capabilities]];
  for (const [file, bytes] of archivedFiles) {
    await mkdir(path.dirname(path.join(sourceRoot, file)), { recursive: true });
    await writeFile(path.join(sourceRoot, file), bytes);
  }
  await run('tar', ['-czf', path.join(dist, archive), '-C', sourceRoot, ...archivedFiles.map(([file]) => file)]);
  await writeFile(path.join(dist, 'assets/fixture.wasm'), wasm);
  await writeFile(path.join(dist, 'assets/fixture.js'), 'export {};');
  await writeFile(path.join(dist, 'im-push-worker.js'), '/* fixture worker */');
  await writeFile(path.join(dist, 'index.html'), '<script type="module" src="/assets/fixture.js"></script>');
  const delivered = new Map([['TWEB_SOURCES.md', provenance], ['LICENSE', license], ['CAPABILITIES.md', capabilities]]);
  await Promise.all(deliveryDocuments.map((file) => writeFile(path.join(dist, file), delivered.get(file) ?? `Fixture ${file}\n`)));
  const sums = await Promise.all([archive, 'assets/fixture.js', 'assets/fixture.wasm', 'im-push-worker.js', 'index.html',
    ...deliveryDocuments].map(async (file) =>
    `${createHash('sha256').update(await readFile(path.join(dist, file))).digest('hex')}  ${file}`));
  await writeFile(path.join(dist, 'SHA256SUMS'), sums.join('\n') + '\n');
}

test('should reject stale archived JavaScript bindings even when the Docker matrix WASM matches', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk) => {
    await writeMatrixRelease(dist, sdk, { archivedBindings: 'export class MessagingClient {}' });
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /静态源码包中的 Web SDK JavaScript 绑定与受检包不一致/);
      return true;
    });
  });
});

test('should reject a replaced browser script alongside an otherwise matching matrix SDK', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk) => {
    await writeMatrixRelease(dist, sdk);
    await writeFile(path.join(dist, 'assets/fixture.js'), '/* script from another release */');
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /浏览器入口或脚本与校验清单不一致 assets\/fixture\.js/);
      return true;
    });
  });
});

test('should reject a loadable browser asset that is absent from the matrix manifest', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeMatrixRelease(dist, sdk);
    const oldEntry = 'assets/previous.js';
    await writeFile(path.join(dist, oldEntry), 'export {};');
    const page = `<script type="module" src="/${oldEntry}"></script>`;
    await writeFile(path.join(dist, 'index.html'), page);
    const sums = path.join(dist, 'SHA256SUMS');
    const inventory = await readFile(sums, 'utf8');
    const pageDigest = createHash('sha256').update(page).digest('hex');
    await writeFile(sums, inventory.replace(/^[a-f0-9]{64}  index\.html$/m, `${pageDigest}  index.html`));
    for (const round of matrixSuites) {
      await writeFile(path.join(scripts, `${round}.integration.test.mjs`), `import { test } from 'node:test'; test('dispatched', () => {});`);
    }
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /浏览器资产未列入校验清单 assets\/previous\.js/);
      return true;
    });
  });
});

test('should reject a replaced tweb source record before dispatching the browser matrix', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeMatrixRelease(dist, sdk);
    const notice = 'TWEB_SOURCES.md';
    await writeFile(path.join(dist, notice), 'Source record from another release');
    for (const round of matrixSuites) {
      await writeFile(path.join(scripts, `${round}.integration.test.mjs`), `import { test } from 'node:test'; test('dispatched', () => {});`);
    }
    await assert.rejects(invoke(), ({ stderr, stdout }) => {
      assert.match(stderr, /交付文件与校验清单不一致 TWEB_SOURCES\.md/);
      assert.doesNotMatch(stdout, /Docker 浏览器矩阵运行/);
      return true;
    });
  });
});

/** Changes a delivered file and its matching inventory line to model a rehashed release. */
async function rehashMatrixArtifact(dist, file, bytes) {
  const inventory = path.join(dist, 'SHA256SUMS');
  const lines = (await readFile(inventory, 'utf8')).split('\n');
  const suffix = `  ${file}`;
  const entry = lines.findIndex((line) => line.endsWith(suffix));
  assert.notEqual(entry, -1);
  lines[entry] = createHash('sha256').update(bytes).digest('hex') + suffix;
  await writeFile(path.join(dist, file), bytes);
  await writeFile(inventory, lines.join('\n'));
}

test('should reject a rehashed displayed tweb record that differs from the source', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk) => {
    await writeMatrixRelease(dist, sdk);
    await rehashMatrixArtifact(dist, 'TWEB_SOURCES.md', 'Another release attribution\n');
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /交付的 tweb 来源记录与受检源码不一致/);
      return true;
    });
  });
});

test('should reject a rehashed archive carrying a different tweb record', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk) => {
    await writeMatrixRelease(dist, sdk, { archivedProvenance: 'Omitted the original tweb file hashes\n' });
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /源码包中的 tweb 来源记录与受检源码不一致/);
      return true;
    });
  });
});

test('should reject a rehashed capability ledger that differs from the reviewed browser release', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    const stale = '频道已开放，网页可直接创建频道。\n';
    for (const round of matrixSuites) {
      await writeFile(path.join(scripts, `${round}.integration.test.mjs`), `import { test } from 'node:test'; test('dispatched', () => {});`);
    }
    await writeMatrixRelease(dist, sdk);
    await rehashMatrixArtifact(dist, 'CAPABILITIES.md', stale);
    await assert.rejects(invoke(), ({ stderr, stdout }) => {
      assert.match(stderr, /交付的能力台账与受检源码不一致 CAPABILITIES\.md/);
      assert.doesNotMatch(stdout, /Docker 浏览器矩阵运行/);
      return true;
    });
    await writeMatrixRelease(dist, sdk, { archivedCapabilities: stale });
    await assert.rejects(invoke(), ({ stderr, stdout }) => {
      assert.match(stderr, /源码包中的能力台账与受检源码不一致/);
      assert.doesNotMatch(stdout, /Docker 浏览器矩阵运行/);
      return true;
    });
  });
});

test('should reject name-complete SDK files that cannot initialize together before starting the Docker matrix', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeFile(path.join(sdk, 'mp_sdk_wasm_bg.wasm'), matrixFixtureWasm(matrixSdkMethods, 'missingBrowserBridge'));
    await writeMatrixRelease(dist, sdk);
    for (const round of matrixSuites) {
      await writeFile(path.join(scripts, `${round}.integration.test.mjs`), `import { test } from 'node:test'; test('dispatched', () => {});`);
    }
    const candidate = run(process.execPath, [path.join(app, 'scripts/verify-standalone-sdk.mjs'), sdk], { timeout: 5000 });
    const matrix = invoke();
    const observed = await Promise.allSettled([candidate, matrix]);
    assert.deepEqual(observed.map(({ status }) => status), ['rejected', 'rejected']);
    for (const { reason } of observed) {
      assert.match(reason.stderr, /JavaScript 与 WASM 无法完成初始化/);
      assert.match(reason.stderr, /missingBrowserBridge/);
      assert.doesNotMatch(reason.stdout, /Docker 浏览器矩阵运行/);
    }
  });
});

test('should reject a Telegram endpoint in a rehashed worker before dispatching the browser matrix', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk) => {
    await writeMatrixRelease(dist, sdk);
    await rehashMatrixArtifact(dist, 'im-push-worker.js', 'const upstream = "https://api.telegram.org/";\n');
    await assert.rejects(invoke(), ({ stderr }) => {
      assert.match(stderr, /浏览器资产包含 Telegram 运行配置 im-push-worker\.js/);
      return true;
    });
  });
});

test('should dispatch the real browser call suite with the content tests for the checked static package', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeMatrixRelease(dist, sdk);
    const verified = await realpath(dist);
    for (const round of matrixSuites) {
      await writeFile(path.join(scripts, `${round}.integration.test.mjs`), `
        import assert from 'node:assert/strict';
        import { test } from 'node:test';
        test('${round} dispatched', () => {
          assert.equal(process.env.IM_VERIFY_DOCKER_CONTENT, '1');
          assert.equal(process.env.IM_VERIFY_DOCKER_DEVICES, '1');
          assert.equal(process.env.IM_DOCKER_WEB_PUSH, '1');
          assert.equal(process.env.IM_DOCKER_WEB_DIST, ${JSON.stringify(verified)});
        });
      `);
    }
    const { stdout } = await invoke();
    for (const round of matrixSuites) assert.ok(stdout.includes(`${round} dispatched`), stdout);
  });
});

test('should require browser call exports in both layers before starting a content-complete matrix', async () => {
  await withMatrixSdk(contentSdkMethods, async (invoke, dist, sdk) => {
    await writeMatrixRelease(dist, sdk);
    await assert.rejects(invoke(), ({ stderr, stdout }) => {
      const [bindings, binary] = stderr.trim().split('\n');
      assert.match(bindings, /缺少 WASM 导出对应的 JavaScript 方法 .*getWire2OwnCallKeyRevision/);
      assert.match(binary, /WASM 二进制缺少函数导出 .*getWire2OwnCallKeyRevision/);
      assert.doesNotMatch(stdout, /Docker 浏览器矩阵运行/);
      return true;
    });
  });
});

test('should run all checked Docker matrix suites on Chromium and WebKit in order by default', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeMatrixRelease(dist, sdk);
    for (const round of matrixSuites) {
      await writeFile(path.join(scripts, `${round}.integration.test.mjs`), `
        import { test } from 'node:test';
        test('matrix suite ${round} engine ' + (process.env.MP_BROWSER_ENGINE ?? 'chromium'), () => {});
      `);
    }

    const { stdout } = await invoke();
    const observed = [...stdout.matchAll(/matrix suite (\S+) engine (chromium|webkit)/g)]
      .map(([, suite, engine]) => [engine, suite]);
    assert.deepEqual(observed.map(([engine]) => engine), ['chromium', 'webkit'].flatMap((engine) => matrixSuites.map(() => engine)));
    for (const engine of ['chromium', 'webkit']) {
      const dispatched = observed.filter(([observedEngine]) => observedEngine === engine).map(([, suite]) => suite);
      assert.deepEqual(dispatched.sort(), [...matrixSuites].sort());
    }
  });
});

test('should keep both Docker matrix engines on the verified release after the active link changes', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeMatrixRelease(dist, sdk);
    const verified = path.join(path.dirname(dist), 'verified-release');
    const unverified = path.join(path.dirname(dist), 'unverified-release');
    const next = path.join(path.dirname(dist), 'next-release');
    await rename(dist, verified);
    const expected = await readFile(path.join(verified, 'index.html'), 'utf8');
    await mkdir(unverified);
    await writeFile(path.join(unverified, 'index.html'), '<title>Unverified release</title>');
    await symlink(verified, dist);
    for (const round of matrixSuites) {
      await writeFile(path.join(scripts, `${round}.integration.test.mjs`), `
        import assert from 'node:assert/strict';
        import { readFile, rename, symlink } from 'node:fs/promises';
        import path from 'node:path';
        import { test } from 'node:test';
        test('${round} verified release ' + process.env.MP_BROWSER_ENGINE, async () => {
          if (${JSON.stringify(round)} !== 'docker-acceptance') return;
          const current = path.join(process.env.IM_DOCKER_WEB_DIST, 'index.html');
          assert.equal(await readFile(current, 'utf8'), ${JSON.stringify(expected)}, 'the engine must use the verified release');
          if (process.env.MP_BROWSER_ENGINE === 'chromium') {
            await symlink(${JSON.stringify(unverified)}, ${JSON.stringify(next)});
            await rename(${JSON.stringify(next)}, ${JSON.stringify(dist)});
          }
        });
      `);
    }
    const { stdout } = await invoke();
    assert.match(stdout, /docker-acceptance verified release chromium/);
    assert.match(stdout, /docker-acceptance verified release webkit/);
    assert.equal(await readFile(path.join(dist, 'index.html'), 'utf8'), '<title>Unverified release</title>');
  });
});

test('should allow an explicit WebKit-only matrix run', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeMatrixRelease(dist, sdk);
    for (const suite of matrixSuites) {
      await writeFile(path.join(scripts, `${suite}.integration.test.mjs`), `
        import assert from 'node:assert/strict';
        import { test } from 'node:test';
        test('WebKit suite', () => assert.equal(process.env.MP_BROWSER_ENGINE, 'webkit'));
      `);
    }
    const { stdout } = await invoke('webkit');
    assert.equal([...stdout.matchAll(/^✔ WebKit suite/gm)].length, matrixSuites.length);
  });
});

test('should fail the matrix when the second browser suite fails', async () => {
  await withMatrixSdk(matrixSdkMethods, async (invoke, dist, sdk, scripts) => {
    await writeMatrixRelease(dist, sdk);
    for (const suite of matrixSuites) {
      await writeFile(path.join(scripts, `${suite}.integration.test.mjs`), `
        import assert from 'node:assert/strict';
        import { test } from 'node:test';
        test('matrix sample', () => assert.notEqual(process.env.MP_BROWSER_ENGINE, 'webkit'));
      `);
    }
    await assert.rejects(invoke(), ({ code, stdout, stderr }) => {
      assert.equal(code, 1);
      assert.ok(stdout.includes(`ℹ pass ${matrixSuites.length}\n`));
      assert.ok(stdout.includes(`ℹ fail ${matrixSuites.length}\n`));
      assert.match(stderr, /Docker 浏览器矩阵 webkit 未通过/);
      return true;
    });
  });
});

test('should reject an unsupported matrix browser before starting acceptance', async () => {
  await withMatrixSdk([], async (invoke) => {
    await assert.rejects(invoke('safari'), ({ code, stderr }) => {
      assert.equal(code, 1);
      assert.match(stderr, /Docker 浏览器矩阵不支持浏览器引擎 safari/);
      return true;
    });
  });
});

/** Supplies capacity only to a test subprocess; it cannot affect actual Docker workloads. */
async function withControlledStorage(check) {
  const directory = await mkdtemp(path.join(tmpdir(), 'web-im-disk-contract-'));
  const preload = path.join(directory, 'storage.mjs');
  const marker = path.join(directory, 'active-compose');
  try {
    await writeFile(preload, `
      import { existsSync } from 'node:fs';
      import fs from 'node:fs/promises';
      import { syncBuiltinESMExports } from 'node:module';
      import { tmpdir } from 'node:os';
      const originalStatfs = fs.statfs;
      fs.statfs = (location, options) => {
        const { IM_PREFLIGHT_WORKSPACE, IM_DOCKER_DATA_PATH, WEB_IM_DOCKER_TEST_LOW_PATH } = process.env;
        if (![IM_PREFLIGHT_WORKSPACE, IM_DOCKER_DATA_PATH, tmpdir()].includes(location)) return originalStatfs(location, options);
        const low = existsSync(process.env.WEB_IM_DOCKER_TEST_MARKER);
        const bavail = WEB_IM_DOCKER_TEST_LOW_PATH
          ? (location === WEB_IM_DOCKER_TEST_LOW_PATH ? (low ? 1n : 4n) : 42n)
          : (low ? 38n : 42n);
        return Promise.resolve({ bsize: 512n * 1024n ** 2n, bavail });
      };
      syncBuiltinESMExports();
    `);
    return await check(directory, preload, { ...process.env, IM_PREFLIGHT_WORKSPACE: directory, IM_DOCKER_DATA_PATH: directory,
      DOCKER_CONTEXT: '', DOCKER_HOST: 'unix:///unavailable-test-docker.sock', WEB_IM_DOCKER_TEST_MARKER: marker });
  } finally { await rm(directory, { recursive: true, force: true }); }
}

test('should expose only browser, Wire2 and object storage on loopback in the standalone Docker project', async () => {
  const { stdout } = await run('docker', ['compose', '-f', compose, 'config', '--format', 'json'], {
    env: { ...process.env, IM_DOCKER_WEB_PORT: '27431', IM_DOCKER_GATEWAY_PORT: '27432',
      IM_DOCKER_S3_PORT: '27433', IM_DOCKER_RECEIPT_DIR: '/tmp', IM_DOCKER_WEB_DIST: '/tmp' },
  });
  const { services } = JSON.parse(stdout);
  assert.deepEqual(Object.keys(services).sort(), ['minio', 'postgres', 'redis', 'runtime']);
  assert.deepEqual(services.runtime.ports.map(({ host_ip, published, target }) => [host_ip, Number(published), target]),
    [[ '127.0.0.1', 27431, 27431 ], [ '127.0.0.1', 27432, 27432 ], [ '127.0.0.1', 27433, 27433 ]]);
  for (const dependency of ['postgres', 'redis', 'minio']) {
    assert.equal(services[dependency].network_mode, 'service:runtime');
    assert.equal(services[dependency].ports, undefined);
  }
});

test('should pass the exact private history seed only to the disposable Docker runtime', async () => {
  const sequence = '9007199254741001';
  const { stdout } = await run('docker', ['compose', '-f', compose, 'config', '--format', 'json'], {
    env: { ...process.env, IM_DOCKER_WEB_PORT: '27431', IM_DOCKER_GATEWAY_PORT: '27432',
      IM_DOCKER_S3_PORT: '27433', IM_DOCKER_RECEIPT_DIR: '/tmp', IM_DOCKER_WEB_DIST: '/tmp',
      IM_DOCKER_PRIVATE_FIRST_SEQUENCE: sequence },
  });
  const { services } = JSON.parse(stdout);
  assert.equal(services.runtime.environment.IM_DOCKER_PRIVATE_FIRST_SEQUENCE, sequence);
  for (const name of ['postgres', 'redis', 'minio']) {
    assert.equal(services[name].environment?.IM_DOCKER_PRIVATE_FIRST_SEQUENCE, undefined);
  }
});

test('should reject an imprecise or invalid private history position before any SQL writes', async () => {
  const written = [];
  const fixture = { receipt: { app_id: 901, users: [{ user_ref: 'a' }, { user_ref: 'b' }] },
    sql: async (statement) => written.push(statement) };
  for (const position of [9_007_199_254_741_001, '9223372036854775807', '1; SELECT 0']) {
    await assert.rejects(seedFullWidthHistory(fixture, position), { name: 'AssertionError' });
  }
  assert.deepEqual(written, []);
});

test('should serve built WASM and forward only the existing Auth routes while containing file reads within dist', async () => {
  const base = await mkdtemp(path.join(tmpdir(), 'web-im-static-test-'));
  const dist = path.join(base, 'dist');
  const calls = [];
  let web;
  try {
    await mkdir(path.join(dist, 'assets'), { recursive: true });
    await writeFile(path.join(dist, 'index.html'), '<title>IM</title>');
    await writeFile(path.join(dist, 'im-push-worker.js'), '');
    const wasm = Buffer.from([0, 97, 115, 109, 1, 0, 0, 0]);
    await writeFile(path.join(dist, 'assets', 'fixture.wasm'), wasm);
    await writeFile(path.join(base, 'private.js'), 'fixture should stay private');
    await symlink(path.join(base, 'private.js'), path.join(dist, 'assets', 'symlink.js'));
    const auth = createServer((request, response) => {
      calls.push([request.method, request.url]);
      response.writeHead(201).end('auth');
    });
    web = await createDockerAcceptanceWeb(dist, auth, {
      gatewayOrigin: 'wss://127.0.0.1:4182', attachmentUploadOrigin: 'http://127.0.0.1:9000',
    });
    web.listen(0, '127.0.0.1');
    await once(web, 'listening');
    const origin = `http://127.0.0.1:${web.address().port}`;
    const appShell = await fetch(`${origin}/im/c/conv_${'a'.repeat(64)}`);
    assert.equal(appShell.status, 200, 'Refreshing an opaque conversation URL must serve the login-capable application shell');
    const policy = appShell.headers.get('content-security-policy');
    assert.ok(policy, 'The application shell must enforce its allowed connection origins');
    assert.ok(policy.split('; ').includes("connect-src 'self' wss://127.0.0.1:4182 http://127.0.0.1:9000"));
    assert.ok(policy.split('; ').includes("script-src 'self' 'wasm-unsafe-eval'"));
    assert.equal((await fetch(`${origin}/im-push-worker.js`)).headers.get('content-security-policy'), policy);
    assert.equal(await appShell.text(), '<title>IM</title>');
    assert.equal((await fetch(`${origin}/im`)).status, 200);
    const scopeHome = await fetch(`${origin}/im/`);
    assert.equal(scopeHome.status, 200, 'The IM Worker scope root must render the application shell');
    assert.equal(scopeHome.headers.get('content-security-policy'), policy);
    assert.equal(await scopeHome.text(), '<title>IM</title>');
    assert.equal((await fetch(`${origin}/im/media/50a9c2db-1096-44f9-b622-bdb4e98df98c`)).status, 404);
    assert.equal((await fetch(`${origin}/login`)).status, 200);
    assert.equal((await fetch(`${origin}/im/c/dm:41:42`)).status, 404);
    const payload = await fetch(`${origin}/assets/fixture.wasm`);
    assert.equal(payload.headers.get('content-type'), 'application/wasm');
    assert.deepEqual(Buffer.from(await payload.arrayBuffer()), wasm);
    const authResponse = await fetch(`${origin}/oauth2/im:credentials`, { method: 'POST' });
    assert.equal(authResponse.status, 201);
    assert.deepEqual(calls, [['POST', '/oauth2/im:credentials']]);
    assert.equal((await fetch(`${origin}/assets/symlink.js`)).status, 404);
    assert.equal((await fetch(`${origin}/assets/fixture.wasm`, { method: 'POST' })).status, 405);
    for (const options of [
      { gatewayOrigin: 'wss://*.example.test' },
      { gatewayOrigin: 'wss://127.0.0.1:4182/ws/integrated' },
      { attachmentUploadOrigin: 'https://uploads.example.test;connect-src' },
      { attachmentUploadOrigin: 'http://uploads.example.test' },
    ]) {
      await assert.rejects(createDockerAcceptanceWeb(dist, auth, options), /exact connection origin/);
    }
  } finally {
    if (web) await new Promise((resolve) => web.close(resolve));
    await rm(base, { recursive: true, force: true });
  }
});

test('should serve the active release after an atomic directory switch and rollback without restarting HTTP', async () => {
  const base = await mkdtemp(path.join(tmpdir(), 'web-im-static-switch-'));
  const active = path.join(base, 'active');
  const next = path.join(base, 'next');
  let web;
  try {
    for (const version of ['previous', 'current']) {
      const directory = path.join(base, version);
      const asset = `assets/im-${version}.js`;
      const files = [['index.html', `<title>${version}</title><script type="module" src="/${asset}"></script>`],
        ['im-push-worker.js', `// ${version} worker\n`], [asset, `export default '${version}';\n`]];
      await mkdir(path.join(directory, 'assets'), { recursive: true });
      await Promise.all(files.map(([name, bytes]) => writeFile(path.join(directory, name), bytes)));
      await writeFile(path.join(directory, 'SHA256SUMS'), files.map(([name, bytes]) =>
        `${createHash('sha256').update(bytes).digest('hex')}  ${name}\n`).join(''));
    }
    await symlink('previous', active);
    web = await createDockerAcceptanceWeb(active, createServer());
    web.listen(0, '127.0.0.1');
    await once(web, 'listening');
    const origin = `http://127.0.0.1:${web.address().port}`;

    /** Checks that the same origin publishes a coherent shell, worker and script for the active release. */
    async function verify(version) {
      const shell = await fetch(`${origin}/im/c/conv_${'a'.repeat(64)}`);
      assert.equal(shell.status, 200);
      assert.match(await shell.text(), new RegExp(`<title>${version}</title>`), 'the live shell must follow the published release');
      const manifest = await fetch(`${origin}/SHA256SUMS`);
      assert.equal(manifest.status, 200);
      const contents = await manifest.text();
      assert.match(contents, new RegExp(`assets/im-${version}\\.js`));
      for (const entry of contents.trimEnd().split('\n')) {
        const [digest, file] = entry.split('  ');
        const response = await fetch(`${origin}/${file}`);
        assert.equal(response.status, 200, file);
        assert.equal(createHash('sha256').update(Buffer.from(await response.arrayBuffer())).digest('hex'), digest, file);
      }
    }

    await verify('previous');
    await symlink('current', next);
    await rename(next, active);
    await verify('current');
    await symlink('previous', next);
    await rename(next, active);
    await verify('previous');
  } finally {
    if (web) await new Promise((resolve) => web.close(resolve));
    await rm(base, { recursive: true, force: true });
  }
});

test('should reject both Docker build and launch before running either when storage cannot be measured', async () => {
  for (const entry of ['docker-acceptance-build.mjs', 'docker-acceptance.mjs']) {
    await assert.rejects(run(process.execPath, [fileURLToPath(new URL(entry, import.meta.url))], {
      env: { ...process.env, IM_PREFLIGHT_WORKSPACE: '/missing-standalone-web-im-storage' }, timeout: 5000,
    }), (error) => {
      assert.equal(error.code, 1);
      assert.equal(JSON.parse(error.stdout).reason, 'storage_unavailable');
      return true;
    });
  }
});

test('should preserve the startup disk report in the Docker browser fixture before accessing the daemon', async () => {
  await withControlledStorage(async (directory, preload, env) => {
    await writeFile(env.WEB_IM_DOCKER_TEST_MARKER, 'below reserve');
    const dockerCalls = path.join(directory, 'docker-called');
    await writeFile(path.join(directory, 'docker'), '#!/bin/sh\ntouch "$WEB_IM_DOCKER_TRACE"\nexit 1\n', { mode: 0o755 });
    const fixture = new URL('./docker-browser-fixture.mjs', import.meta.url).href;
    const code = `
      import assert from 'node:assert/strict';
      import { launchDockerAcceptance } from ${JSON.stringify(fixture)};
      await assert.rejects(launchDockerAcceptance(), (error) => {
        assert.equal(error.name, 'LocalStorageError');
        assert.equal(error.report.reason, 'insufficient_disk_space');
        assert.equal(error.report.minimumBytes, '21474836480');
        assert.equal(error.report.volumes[0].availableBytes, '20401094656');
        return true;
      });
    `;
    await run(process.execPath, ['--input-type=module', '-e', code], { timeout: 6000,
      env: { ...env, NODE_OPTIONS: `--import=${preload}`, PATH: directory + path.delimiter + env.PATH, WEB_IM_DOCKER_TRACE: dockerCalls } });
    await assert.rejects(stat(dockerCalls), { code: 'ENOENT' });
  });
});

test('should report an unavailable runtime image before preparing the Compose project', async () => {
  await withControlledStorage(async (directory, preload, env) => {
    const scratch = path.join(directory, 'scratch');
    const dist = path.join(directory, 'dist');
    const trace = path.join(directory, 'docker.jsonl');
    const image = 'standalone-web-im:missing-test-runtime';
    await Promise.all([mkdir(scratch), mkdir(dist)]);
    await Promise.all([
      writeFile(path.join(dist, 'index.html'), '<title>IM</title>'),
      writeFile(path.join(directory, 'docker'), `#!${process.execPath}
const { appendFileSync } = require('node:fs');
const args = process.argv.slice(2);
appendFileSync(process.env.WEB_IM_DOCKER_TRACE, JSON.stringify(args) + '\\n');
if (args[0] === 'info') process.stdout.write('test-daemon\\n');
else if (args[0] === 'image') {
  process.stderr.write('daemon-only fixture details\\n');
  process.exitCode = 1;
} else process.exitCode = 2;
`, { mode: 0o700 }),
    ]);
    const testEnv = { ...env, PATH: directory + path.delimiter + env.PATH, TMPDIR: scratch,
      IM_DOCKER_WEB_DIST: dist, IM_DOCKER_RUNTIME_IMAGE: image, WEB_IM_DOCKER_TRACE: trace, IM_DOCKER_TURN_JSON: '' };
    const expected = { ok: false, reason: 'runtime_image_unavailable', image };
    const entry = fileURLToPath(new URL('./docker-acceptance.mjs', import.meta.url));
    await assert.rejects(run(process.execPath, ['--import', preload, entry, '--headless'],
      { env: testEnv, timeout: 6000 }), ({ code, stdout, stderr }) => {
      assert.equal(code, 1);
      assert.ok(stdout.trim(), 'expected a structured startup failure');
      assert.deepEqual(JSON.parse(stdout), expected);
      assert.equal(stderr, '');
      return true;
    });
    const fixture = new URL('./docker-browser-fixture.mjs', import.meta.url).href;
    await run(process.execPath, ['--input-type=module', '-e', `
      import assert from 'node:assert/strict';
      import { launchDockerAcceptance } from ${JSON.stringify(fixture)};
      await assert.rejects(launchDockerAcceptance(), (error) => {
        assert.deepEqual(error.report, ${JSON.stringify(expected)});
        assert.ok(error.message.includes(${JSON.stringify(image)}));
        return true;
      });
    `], { env: { ...testEnv, NODE_OPTIONS: `--import=${preload}` }, timeout: 6000 });
    const calls = (await readFile(trace, 'utf8')).trim().split('\n').map(JSON.parse);
    const expectedCalls = [['info', '--format', '{{.ServerVersion}}'], ['image', 'inspect', image]];
    assert.deepEqual(calls, [...expectedCalls, ...expectedCalls]);
    assert.deepEqual(await readdir(scratch), []);
  });
});

test('should recheck the disk reserve after the frontend build before starting Docker image construction', async () => {
  await withControlledStorage(async (directory, preload, env) => {
    const dockerBuild = path.join(directory, 'docker-build-started');
    await writeFile(path.join(directory, 'pnpm'), '#!/bin/sh\nprintf low > "$WEB_IM_DOCKER_TEST_MARKER"\n', { mode: 0o700 });
    await writeFile(path.join(directory, 'docker'), `#!${process.execPath}
const { writeFileSync } = require('node:fs');
if (process.argv[2] === 'info') console.log('test-daemon');
else if (process.argv[2] === 'build') writeFileSync(${JSON.stringify(dockerBuild)}, 'started');
else process.exitCode = 2;
`, { mode: 0o700 });
    await assert.rejects(run(process.execPath, ['--import', preload, fileURLToPath(new URL('./docker-acceptance-build.mjs', import.meta.url))], {
      env: { ...env, PATH: directory + path.delimiter + env.PATH }, timeout: 7000,
    }), ({ stdout, code }) => {
      assert.equal(code, 1);
      const report = JSON.parse(stdout);
      assert.equal(report.reason, 'insufficient_disk_space');
      assert.equal(report.minimumBytes, '21474836480');
      return true;
    });
    assert.equal(await readFile(env.WEB_IM_DOCKER_TEST_MARKER, 'utf8'), 'low');
    await assert.rejects(stat(dockerBuild), { code: 'ENOENT' });
  });
});

test('should interrupt a pending Compose up when storage drops and wait for it before cleanup', async () => {
  await withControlledStorage(async (directory, preload, env) => {
    const dist = path.join(directory, 'dist');
    const journal = path.join(directory, 'compose.jsonl');
    const scratch = path.join(directory, 'scratch');
    const plugin = path.join(directory, 'compose-plugin.cjs');
    await mkdir(dist);
    await mkdir(scratch);
    await writeFile(path.join(dist, 'index.html'), '<title>IM</title>');
    await writeFile(plugin, `
const { appendFileSync, writeFileSync } = require('node:fs');
const project = process.argv[2];
const record = (event) => appendFileSync(${JSON.stringify(journal)}, JSON.stringify({ project, event }) + '\\n');
const complete = setTimeout(() => record('plugin-completed'), 4500);
process.once('SIGTERM', () => {
  clearTimeout(complete);
  setTimeout(() => { record('plugin-interrupted'); process.exitCode = 143; }, 240);
});
writeFileSync(process.env.WEB_IM_DOCKER_TEST_MARKER, 'low');
`);
    await writeFile(path.join(directory, 'docker'), `#!${process.execPath}
const { spawn } = require('node:child_process');
const { appendFileSync } = require('node:fs');
const args = process.argv.slice(2);
if (args[0] === 'info') console.log('test-daemon');
if (args[0] === 'image') console.log('{}');
if (args[0] === 'compose') {
  const [project, action] = args.slice(args.indexOf('-p') + 1);
  const record = (event) => appendFileSync(${JSON.stringify(journal)}, JSON.stringify({ project, event }) + '\\n');
  record(action);
  if (action === 'up') {
    const complete = setTimeout(() => record('up-completed'), 4500);
    process.once('SIGTERM', () => {
      clearTimeout(complete);
      setTimeout(() => { record('up-interrupted'); process.exitCode = 143; }, 120);
    });
    spawn(process.execPath, [${JSON.stringify(plugin)}, project], { stdio: 'ignore' }).unref();
  }
}
`, { mode: 0o700 });
    const entry = fileURLToPath(new URL('./docker-acceptance.mjs', import.meta.url));
    await assert.rejects(run(process.execPath, ['--import', preload, entry, '--headless'], {
      env: { ...env, PATH: directory + path.delimiter + env.PATH, IM_DOCKER_WEB_DIST: dist, TMPDIR: scratch }, timeout: 8000,
    }), ({ stdout, code }) => {
      assert.equal(code, 1);
      const report = JSON.parse(stdout);
      assert.equal(report.reason, 'insufficient_disk_space');
      assert.equal(report.minimumBytes, '21474836480');
      return true;
    });
    const timeline = (await readFile(journal, 'utf8')).trim().split('\n').map(JSON.parse);
    const project = timeline[0].project;
    assert.match(project, /^standalone-web-im-[a-f0-9]{16}$/);
    assert.deepEqual(timeline, ['up', 'up-interrupted', 'plugin-interrupted', 'stop', 'down'].map((event) => ({ project, event })));
    assert.deepEqual(await readdir(scratch), []);
  });
});

test('should recheck storage after inspecting the runtime image and before starting Compose', async () => {
  await withControlledStorage(async (directory, preload, env) => {
    const dist = path.join(directory, 'dist');
    const composeStarted = path.join(directory, 'compose-started');
    await mkdir(dist);
    await writeFile(path.join(dist, 'index.html'), '<title>IM</title>');
    await writeFile(path.join(directory, 'docker'), `#!${process.execPath}
const { writeFileSync } = require('node:fs');
if (process.argv[2] === 'info') console.log('test-daemon');
else if (process.argv[2] === 'image') writeFileSync(process.env.WEB_IM_DOCKER_TEST_MARKER, 'low');
else if (process.argv[2] === 'compose') writeFileSync(${JSON.stringify(composeStarted)}, 'started');
else process.exitCode = 2;
`, { mode: 0o700 });
    const entry = fileURLToPath(new URL('./docker-acceptance.mjs', import.meta.url));
    await assert.rejects(run(process.execPath, ['--import', preload, entry, '--headless'], {
      env: { ...env, PATH: directory + path.delimiter + env.PATH, IM_DOCKER_WEB_DIST: dist }, timeout: 7000,
    }), ({ stdout, code }) => {
      assert.equal(code, 1);
      assert.equal(JSON.parse(stdout).reason, 'insufficient_disk_space');
      return true;
    });
    await assert.rejects(stat(composeStarted), { code: 'ENOENT' });
  });
});

test('should refuse to initialize the native browser fixture before using Docker when local storage is low', async () => {
  await withControlledStorage(async (directory, preload, env) => {
    await writeFile(env.WEB_IM_DOCKER_TEST_MARKER, 'below reserve');
    const dockerCalls = path.join(directory, 'docker-called');
    await writeFile(path.join(directory, 'docker'), '#!/bin/sh\ntouch "$WEB_IM_DOCKER_TRACE"\nexit 1\n', { mode: 0o755 });
    const fixture = new URL('./local-browser-fixture.mjs', import.meta.url).href;
    await assert.rejects(run(process.execPath, ['--import', preload, '--input-type=module', '--eval', `
      import { withLocalBrowserRuntime } from ${JSON.stringify(fixture)};
      await withLocalBrowserRuntime(() => { throw new Error('Browser fixture ran below the storage reserve'); });
    `], { env: { ...env, PATH: `${directory}:${env.PATH}`, WEB_IM_DOCKER_TRACE: dockerCalls }, timeout: 5000 }), (error) => {
      assert.equal(error.code, 1);
      assert.match(error.stderr, /insufficient_disk_space/);
      assert.match(error.stderr, /"minimumBytes":"21474836480"/);
      return true;
    });
    await assert.rejects(stat(dockerCalls), { code: 'ENOENT' });
  });
});

/** Runs the native browser fixture with a scripted Docker boundary and private scratch space. */
async function withControlledNativeBrowser(check) {
  await withControlledStorage(async (directory, preload, env) => {
    const journal = path.join(directory, 'sql.jsonl');
    const scratch = path.join(directory, 'scratch');
    await mkdir(scratch);
    await writeFile(path.join(directory, 'docker'), `#!${process.execPath}
const { appendFileSync, readFileSync } = require('node:fs');
const [command, ...args] = process.argv.slice(2);
if (command === 'info') process.stdout.write('test-daemon\\n');
else if (command === 'inspect') {
  const [port, hostPort] = args.at(-1) === 'pg-test' ? ['5432/tcp', '65405'] : ['6379/tcp', '65407'];
  process.stdout.write(JSON.stringify({ Config: { Labels: { 'mp.test-env': '1' } },
    NetworkSettings: { Ports: { [port]: [{ HostIp: '127.0.0.1', HostPort: hostPort }] } } }));
} else if (command === 'exec' && args.includes('psql')) {
  const sql = readFileSync(0, 'utf8');
  const operation = /^(CREATE DATABASE|DROP DATABASE IF EXISTS|CREATE ROLE|DROP ROLE) ([a-z0-9_]+)/.exec(sql);
  if (!operation) process.exit(2);
  appendFileSync(${JSON.stringify(journal)}, JSON.stringify(operation.slice(1)) + '\\n');
} else if (!(command === 'exec' && args.includes('redis-cli') && args.includes('--scan'))) process.exit(2);
`, { mode: 0o700 });
    const migrate = path.join(directory, 'migrate');
    const auth = path.join(directory, 'auth');
    const fixture = new URL('./local-browser-fixture.mjs', import.meta.url).href;
    const invoke = (body) => run(process.execPath, ['--import', preload, '--input-type=module', '--eval', `
      import { withLocalBrowserRuntime } from ${JSON.stringify(fixture)};
      try { ${body} }
      catch (error) { process.stdout.write(JSON.stringify({ report: error.report, name: error.name })); process.exitCode = 1; }
    `], { env: { ...env, PATH: directory + path.delimiter + env.PATH, TMPDIR: scratch,
      MP_TEST_ENV_PG_CONTAINER: 'pg-test', MP_TEST_ENV_REDIS_CONTAINER: 'redis-test',
      TEST_DATABASE_URL: 'postgres://postgres:fixture@127.0.0.1:65405/mp_platform',
      MP_TEST_REDIS_URL: 'redis://127.0.0.1:65407', IM_LOCAL_MIGRATE_BIN: migrate, IM_LOCAL_SERVER_BIN: auth }, timeout: 12000 });
    const commands = async () => (await readFile(journal, 'utf8')).trim().split('\n').map(JSON.parse);
    await check({ directory, marker: env.WEB_IM_DOCKER_TEST_MARKER, scratch, migrate, auth, invoke, commands });
  });
}

test('should stop an in-flight native fixture migration when storage drops and drop only its own database', async () => {
  await withControlledNativeBrowser(async ({ marker, scratch, migrate, invoke, commands }) => {
    const migrationFinished = `${marker}-migration-finished`;
    await writeFile(migrate, `#!${process.execPath}
const { writeFileSync } = require('node:fs');
writeFileSync(${JSON.stringify(marker)}, 'low');
setTimeout(() => { writeFileSync(${JSON.stringify(migrationFinished)}, 'unexpected completion'); process.exit(19); }, 6000);
`, { mode: 0o700 });
    await assert.rejects(invoke(`
      await withLocalBrowserRuntime(() => { throw new Error('Unexpected browser action after low storage'); });
    `), ({ code, stdout }) => {
      assert.equal(code, 1);
      const { report } = JSON.parse(stdout);
      assert.equal(report?.reason, 'insufficient_disk_space');
      assert.equal(report.minimumBytes, '21474836480');
      return true;
    });
    const events = await commands();
    const database = events[0][1];
    assert.match(database, /^web_im_browser_[a-f0-9]{32}$/);
    assert.deepEqual(events, [['CREATE DATABASE', database], ['DROP DATABASE IF EXISTS', database]]);
    await assert.rejects(stat(migrationFinished), { code: 'ENOENT' });
    assert.deepEqual(await readdir(scratch), []);
  });
});

test('should close the active native browser and clean its SQL resources when local storage drops below reserve', async () => {
  await withControlledNativeBrowser(async ({ directory, marker, scratch, migrate, auth, invoke, commands }) => {
    const dist = path.join(directory, 'dist');
    const browserClosed = path.join(directory, 'browser-closed');
    const authPid = path.join(directory, 'auth-pid');
    await mkdir(dist);
    await writeFile(path.join(dist, 'index.html'), '<title>Private fixture</title>');
    await writeFile(migrate, '#!/bin/sh\nexit 0\n', { mode: 0o700 });
    await writeFile(auth, `#!${process.execPath}
if (process.argv[2] === 'seed') {
  console.log(JSON.stringify({ auth_issuer: 'http://127.0.0.1:4181', host_key: 'fixture', host_signing_key_hex: '${'12'.repeat(32)}', users: [] }));
} else {
  const port = Number(process.argv[process.argv.indexOf('--port') + 1]);
  require('node:fs').writeFileSync(${JSON.stringify(authPid)}, String(process.pid));
  require('node:http').createServer((_request, response) => response.writeHead(200).end()).listen(port, '127.0.0.1');
}
`, { mode: 0o700 });
    await assert.rejects(invoke(`
      const { once } = await import('node:events');
      const { writeFile } = await import('node:fs/promises');
      await withLocalBrowserRuntime(async ({ browser, webOrigin }) => {
        const page = await browser.newPage();
        await page.goto(webOrigin);
        const disconnected = once(browser, 'disconnected', { signal: AbortSignal.timeout(7000) });
        await writeFile(${JSON.stringify(marker)}, 'low');
        await disconnected;
        await writeFile(${JSON.stringify(browserClosed)}, 'closed');
      }, { staticWebDirectory: ${JSON.stringify(dist)} });
    `), ({ code, stdout }) => {
      assert.equal(code, 1);
      const { report } = JSON.parse(stdout);
      assert.equal(report?.reason, 'insufficient_disk_space');
      assert.equal(report.volumes[1].availableBytes, String(19n * 1024n ** 3n));
      return true;
    });
    const events = await commands();
    const database = events[0][1];
    const role = events[1][1];
    assert.match(database, /^web_im_browser_[a-f0-9]{32}$/);
    assert.match(role, /^web_im_auth_[a-f0-9]{32}$/);
    assert.deepEqual(events, [['CREATE DATABASE', database], ['CREATE ROLE', role], ['DROP ROLE', role], ['DROP DATABASE IF EXISTS', database]]);
    assert.equal(await readFile(browserClosed, 'utf8'), 'closed');
    const pid = Number(await readFile(authPid, 'utf8'));
    assert.ok(Number.isSafeInteger(pid) && pid > 1);
    assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' });
    assert.deepEqual(await readdir(scratch), []);
  });
});

test('should reject nonlocal Docker endpoints before building or starting containers', async () => {
  await withControlledStorage(async (_directory, preload, env) => {
    for (const entry of ['docker-acceptance-build.mjs', 'docker-acceptance.mjs']) {
      await assert.rejects(run(process.execPath, ['--import', preload, fileURLToPath(new URL(entry, import.meta.url))],
        { env: { ...env, DOCKER_HOST: 'tcp://192.0.2.10:2376' }, timeout: 5000 }), (error) => {
        assert.equal(error.code, 1);
        assert.equal(JSON.parse(error.stdout).reason, 'docker_unavailable');
        return true;
      });
    }
  });
});

/** Provides a disposable Docker CLI that can drop the disk reserve at readiness or during a browser test. */
async function withDockerStorageDrop(check) {
  return withControlledStorage(async (directory, preload, env) => {
    const dist = path.join(directory, 'dist');
    const journal = path.join(directory, 'compose.jsonl');
    await mkdir(dist);
    await writeFile(path.join(dist, 'index.html'), '<title>IM</title>');
    await writeFile(path.join(directory, 'docker'), `#!/usr/bin/env node
const { appendFileSync, readFileSync, statSync, writeFileSync } = require('node:fs');
const { join } = require('node:path');
const args = process.argv.slice(2);
if (args[0] === 'info') process.stdout.write('test-daemon\\n');
if (args[0] === 'image') process.stdout.write('{}\\n');
if (args[0] === 'inspect') process.stdout.write('sha256:' + 'a'.repeat(64) + '\\n');
if (args[0] === 'compose') {
  const [project, action, ...rest] = args.slice(args.indexOf('-p') + 1);
  appendFileSync(process.env.WEB_IM_DOCKER_TEST_JOURNAL, JSON.stringify({ project, action, rest }) + '\\n');
  if (action === 'up') {
    const receipt = { ok: true, webOrigin: 'http://127.0.0.1:' + process.env.IM_DOCKER_WEB_PORT,
      gatewayPort: Number(process.env.IM_DOCKER_GATEWAY_PORT) };
    if (process.env.WEB_IM_EXPECT_FIXTURE_TURN) {
      const assert = require('node:assert/strict');
      assert.equal(process.env.IM_DOCKER_TURN_JSON, undefined);
      const config = join(process.env.IM_DOCKER_RECEIPT_DIR, 'turn.json');
      assert.equal(statSync(config).mode & 0o777, 0o600);
      const turn = JSON.parse(readFileSync(config, 'utf8'));
      assert.deepEqual(turn, { turnUrls: ['turn:127.0.0.1:45678'], turnUsername: 'testUser', turnCredential: 'testCredential' });
      receipt.turnConfigured = true;
    }
    const directory = process.env.IM_DOCKER_RECEIPT_DIR;
    if (process.env.WEB_IM_DOCKER_TEST_CERTIFICATE) {
      receipt.storageOrigin = 'http://127.0.0.1:' + process.env.IM_DOCKER_S3_PORT;
      const accounts = Array.from({ length: 3 }, (_, index) => ({ loginId: 'fixture-' + index, password: 'disposable' }));
      writeFileSync(join(directory, 'accounts.json'), JSON.stringify(accounts), { mode: 0o600 });
      writeFileSync(join(directory, 'gateway-cert.pem'), readFileSync(process.env.WEB_IM_DOCKER_TEST_CERTIFICATE));
    } else {
      writeFileSync(process.env.WEB_IM_DOCKER_TEST_MARKER, '');
    }
    writeFileSync(join(directory, 'ready.json'), JSON.stringify(receipt));
  }
}
`, { mode: 0o700 });
    await check({ directory, preload, journal, env: {
      ...env, PATH: directory + path.delimiter + process.env.PATH, IM_DOCKER_WEB_DIST: dist,
      WEB_IM_DOCKER_TEST_JOURNAL: journal,
    } });
  });
}

test('should stop the ready Compose project when only its temporary volume drops below the scratch reserve', async () => {
  await withDockerStorageDrop(async ({ preload, journal, env }) => {
    const scratch = await mkdtemp(path.join(env.IM_PREFLIGHT_WORKSPACE, 'scratch-'));
    const args = ['--import', preload, fileURLToPath(new URL('./docker-acceptance.mjs', import.meta.url)), '--headless'];
    let project;
    await assert.rejects(run(process.execPath, args, {
      env: { ...env, TMPDIR: scratch, WEB_IM_DOCKER_TEST_LOW_PATH: scratch }, timeout: 7000,
    }), ({ stdout, code }) => {
      assert.equal(code, 1);
      const [ready, report] = stdout.trim().split(/\n(?=\{)/).map(JSON.parse);
      assert.equal(ready.ok, true, '2 GiB of temporary storage must allow startup');
      project = ready.project;
      assert.equal(report.reason, 'insufficient_disk_space');
      assert.equal(report.minimumBytes, String(20n * 1024n ** 3n));
      assert.deepEqual(report.volumes.filter((volume) => !volume.ok), [
        { path: scratch, minimumBytes: String(1024n ** 3n), availableBytes: String(512n * 1024n ** 2n), ok: false },
      ]);
      return true;
    });
    const calls = (await readFile(journal, 'utf8')).trim().split('\n').map(JSON.parse);
    assert.ok(calls.every((call) => call.project === project));
    assert.deepEqual(calls.map((call) => call.action).filter((action) => action !== 'ps'), ['up', 'stop', 'down']);
    assert.deepEqual(await readdir(scratch), []);
  });
});

test('should stop and clean only the active Compose project when free storage drops after readiness', async () => {
  await withDockerStorageDrop(async ({ preload, journal, env }) => {
    const args = ['--import', preload, fileURLToPath(new URL('./docker-acceptance.mjs', import.meta.url)), '--headless'];
    let receipt;
    await assert.rejects(run(process.execPath, args, { timeout: 7000, env }), (error) => {
      assert.equal(error.code, 1, 'An active run must exit after its storage reserve drops');
      const [ready, report] = error.stdout.trim().split(/\n(?=\{)/).map((item) => JSON.parse(item));
      assert.equal(ready.ok, true);
      assert.equal(report.reason, 'insufficient_disk_space');
      assert.equal(report.volumes[0].availableBytes, String(19n * 1024n ** 3n));
      receipt = ready;
      return true;
    });
    const commands = (await readFile(journal, 'utf8')).trim().split('\n').map((line) => JSON.parse(line));
    assert.deepEqual(commands.filter(({ action }) => action !== 'ps'), [
      { project: receipt.project, action: 'up', rest: ['-d', '--no-build', '--pull', 'never'] },
      { project: receipt.project, action: 'stop', rest: ['-t', '6', 'runtime'] },
      { project: receipt.project, action: 'down', rest: ['--volumes', '--remove-orphans'] },
    ]);
    await assert.rejects(stat(path.dirname(receipt.accountsFile)), { code: 'ENOENT' });
  });
});

test('should report the runtime disk failure after the browser fixture has received readiness', async () => {
  await withDockerStorageDrop(async ({ preload, journal, env }) => {
    const fixture = new URL('./docker-browser-fixture.mjs', import.meta.url).href;
    const code = `
      import assert from 'node:assert/strict';
      import { readFile, stat } from 'node:fs/promises';
      import { dirname } from 'node:path';
      import { setTimeout as delay } from 'node:timers/promises';
      import { launchDockerAcceptance } from ${JSON.stringify(fixture)};
      const { receipt, stop } = await launchDockerAcceptance();
      const deadline = Date.now() + 5_000;
      while (!(await readFile(process.env.WEB_IM_DOCKER_TEST_JOURNAL, 'utf8')).includes('"action":"down"')) {
        assert.ok(Date.now() < deadline, 'fixture did not begin Compose cleanup');
        await delay(20);
      }
      await assert.rejects(stop(), (error) => {
        assert.equal(error.report?.reason, 'insufficient_disk_space');
        assert.equal(error.report.volumes[0].availableBytes, String(19n * 1024n ** 3n));
        return true;
      });
      await assert.rejects(stat(dirname(receipt.accountsFile)), { code: 'ENOENT' });
    `;
    await run(process.execPath, ['--input-type=module', '-e', code],
      { timeout: 7000, env: { ...env, NODE_OPTIONS: `--import=${preload}` } });
    const commands = (await readFile(journal, 'utf8')).trim().split('\n').map((line) => JSON.parse(line));
    const project = commands[0].project;
    assert.match(project, /^standalone-web-im-[a-f0-9]{16}$/);
    assert.deepEqual(commands.filter(({ action }) => action !== 'ps'), [
      { project, action: 'up', rest: ['-d', '--no-build', '--pull', 'never'] },
      { project, action: 'stop', rest: ['-t', '6', 'runtime'] },
      { project, action: 'down', rest: ['--volumes', '--remove-orphans'] },
    ]);
  });
});

test('should close the active Docker acceptance browser when its owner exits after a disk failure', async () => {
  await withDockerStorageDrop(async ({ directory, preload, journal, env }) => {
    const scratch = path.join(directory, 'scratch');
    await mkdir(scratch);
    const certificate = path.join(directory, 'fixture.pem');
    await run('openssl', ['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '1', '-subj', '/CN=127.0.0.1',
      '-keyout', path.join(directory, 'fixture.key'), '-out', certificate]);
    const fixture = new URL('./docker-browser-fixture.mjs', import.meta.url).href;
    const code = `
      import assert from 'node:assert/strict';
      import { createHash } from 'node:crypto';
      import { once } from 'node:events';
      import { writeFile } from 'node:fs/promises';
      import { withDockerBrowserRuntime } from ${JSON.stringify(fixture)};
      const wasm = Buffer.from('0061736d01000000', 'hex');
      const manifest = createHash('sha256').update(wasm).digest('hex') + '  assets/fixture.wasm\\n';
      globalThis.fetch = async (url) => {
        switch (new URL(url).pathname) {
          case '/SHA256SUMS': return new Response(manifest);
          case '/assets/fixture.wasm': return new Response(wasm);
          default: throw new Error('Unexpected fixture request: ' + url);
        }
      };
      let browser;
      let callbackTimedOut = false;
      await assert.rejects(withDockerBrowserRuntime(process.env.MP_BROWSER_ENGINE ?? 'chromium', async (fixture) => {
        browser = fixture.browser;
        await browser.newPage();
        const disconnected = once(browser, 'disconnected', { signal: AbortSignal.timeout(7000) }).catch((error) => {
          callbackTimedOut = true;
          throw error;
        });
        await writeFile(process.env.WEB_IM_DOCKER_TEST_MARKER, 'low');
        await disconnected;
      }), (error) => {
        assert.equal(error.report?.reason, 'insufficient_disk_space');
        assert.equal(error.report.volumes[0].availableBytes, String(19n * 1024n ** 3n));
        return true;
      });
      assert.equal(browser?.isConnected(), false);
      assert.equal(callbackTimedOut, false, 'the browser stayed connected until its acceptance callback timed out');
    `;
    await run(process.execPath, ['--input-type=module', '-e', code], { timeout: 15_000, env: {
      ...env, NODE_OPTIONS: `--import=${preload}`, TMPDIR: scratch, WEB_IM_DOCKER_TEST_CERTIFICATE: certificate,
    } });
    const commands = (await readFile(journal, 'utf8')).trim().split('\n').map(JSON.parse);
    const project = commands[0].project;
    assert.match(project, /^standalone-web-im-[a-f0-9]{16}$/);
    assert.deepEqual(commands.filter(({ action }) => action !== 'ps'), [
      { project, action: 'up', rest: ['-d', '--no-build', '--pull', 'never'] },
      { project, action: 'stop', rest: ['-t', '6', 'runtime'] },
      { project, action: 'down', rest: ['--volumes', '--remove-orphans'] },
    ]);
    assert.deepEqual(await readdir(scratch), []);
  });
});

test('should publish the loopback TURN fixture only through the private project mount', async () => {
  await withDockerStorageDrop(async ({ preload, env }) => {
    const fixture = new URL('./docker-browser-fixture.mjs', import.meta.url).href;
    const code = `
      import assert from 'node:assert/strict';
      import { readFile, stat } from 'node:fs/promises';
      import { dirname } from 'node:path';
      import { setTimeout as delay } from 'node:timers/promises';
      import { launchDockerAcceptance } from ${JSON.stringify(fixture)};
      const { receipt, stop } = await launchDockerAcceptance({ turn: {
        turnUrls: ['turn:127.0.0.1:45678'], turnUsername: 'testUser', turnCredential: 'testCredential', expiresAt: 1,
      } });
      assert.equal(receipt.turnConfigured, true);
      assert.equal(JSON.stringify(receipt).includes('testCredential'), false);
      const deadline = Date.now() + 5000;
      while (!(await readFile(process.env.WEB_IM_DOCKER_TEST_JOURNAL, 'utf8')).includes('"action":"down"')) {
        assert.ok(Date.now() < deadline);
        await delay(20);
      }
      await assert.rejects(stop(), (error) => error.report?.reason === 'insufficient_disk_space');
      await assert.rejects(stat(dirname(receipt.accountsFile)), { code: 'ENOENT' });
    `;
    await run(process.execPath, ['--input-type=module', '-e', code], { timeout: 8000,
      env: { ...env, NODE_OPTIONS: `--import=${preload}`, WEB_IM_EXPECT_FIXTURE_TURN: '1' } });
  });
});

test('should reject TURN fixture URLs outside the single local relay socket', () => {
  for (const turnUrls of [['turn:192.0.2.1:3478'], ['turn:127.0.0.1:65536'], ['turn:127.0.0.1:3478?transport=tcp'],
    ['turn:127.0.0.1:3478', 'turn:127.0.0.1:3479']]) {
    assert.throws(() => parseDockerAcceptanceTurn(JSON.stringify({ turnUrls, turnUsername: 'fixture', turnCredential: 'test' })),
      { message: 'Invalid loopback TURN fixture' });
  }
});
