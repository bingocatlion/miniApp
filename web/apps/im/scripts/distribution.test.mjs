import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { createHash } from 'node:crypto';
import { appendFile, mkdir, mkdtemp, readdir, readFile, rm, stat, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { gunzipSync } from 'node:zlib';
import { build } from 'vite';
import { createDockerAcceptanceWeb, deliveryDocuments } from './docker-acceptance-web.mjs';
import { verifyStaticSdk } from './docker-acceptance-matrix.mjs';

const app = fileURLToPath(new URL('..', import.meta.url));
const licenseFile = 'THIRD_PARTY_LICENSES.json';
const checksumsFile = 'SHA256SUMS';
const sourceArchive = 'WEB-IM-SOURCES.tar.gz';
const rustNotices = 'SDK-WASM-RUST-LICENSES.json';
const capabilityLedger = 'docs/architecture/standalone-web-im-capabilities.md';
const run = promisify(execFile);

test('should deliver the licenses of bundled packages with the independently built Web IM client', async () => {
  const dist = await mkdtemp(path.join(tmpdir(), 'mp-im-distribution-'));
  let web;
  try {
    await build({ configFile: path.join(app, 'vite.config.ts'), logLevel: 'silent', build: { outDir: dist } });
    const files = await readdir(dist);
    assert.ok(files.includes(licenseFile), 'The static build must emit the bundled-dependency license inventory');
    assert.ok(files.includes('SDK-WASM-LICENSE'), 'The static build must preserve the license of the precompiled WASM package');
    assert.ok(files.includes(rustNotices), 'The static build must include Rust notices for the exact WASM it delivers');
    const report = await readFile(path.join(dist, licenseFile), 'utf8');
    const licenses = JSON.parse(report);
    const packages = JSON.parse(await readFile(path.join(app, 'package.json'), 'utf8'));
    for (const [name, version] of Object.entries(packages.dependencies)) {
      assert.ok(licenses.some((license) => license.name === name && license.version === version), `Missing bundled dependency ${name}@${version}`);
    }
    assert.equal(licenses.find(({ name }) => name === 'intl-messageformat')?.identifier, 'BSD-3-Clause');
    for (const license of licenses) {
      assert.ok(license.identifier && license.text?.includes('Copyright'), `Missing license text for ${license.name}@${license.version}`);
      assert.doesNotMatch(license.name, /telegram|mtproto|^tweb$/i);
    }
    const bundledLicenses = new Map(licenses.map(({ name, text }) => [name, text]));
    assert.equal(bundledLicenses.get('@astryxdesign/core'), (await readFile(path.join(app, 'third_party/astryx/LICENSE'), 'utf8')).trim());
    assert.equal(bundledLicenses.get('@stylexjs/stylex'), (await readFile(path.join(app, 'third_party/stylex/LICENSE'), 'utf8')).trim());
    assert.deepEqual(await readFile(path.join(dist, 'LICENSE')), await readFile(path.join(app, 'LICENSE')));
    assert.deepEqual(await readFile(path.join(dist, 'UUID-LICENSE')), await readFile(path.join(app, 'third_party/uuid/LICENSE')));
    const sdkLicense = await readFile(path.resolve(app, '../../../sdk/bindings-wasm/pkg-web/LICENSE'), 'utf8');
    assert.equal(await readFile(path.join(dist, 'SDK-WASM-LICENSE'), 'utf8'), sdkLicense);
    assert.match(await readFile(path.join(dist, 'THIRD_PARTY_NOTICES.md'), 'utf8'), /third_party\/tweb\/SOURCES\.md/);
    const artifacts = ['index.html', ...(await readdir(path.join(dist, 'assets'))).map((file) => path.join('assets', file))];

    web = await createDockerAcceptanceWeb(dist, createServer(() => assert.fail('Static notices must not use Auth')));
    web.listen(0, '127.0.0.1');
    await once(web, 'listening');
    const origin = `http://127.0.0.1:${web.address().port}`;
    const response = await fetch(`${origin}/${licenseFile}`);
    assert.equal(response.status, 200);
    assert.match(response.headers.get('content-type'), /^application\/json\b/);
    assert.equal(await response.text(), report);
    const sdkLicenseResponse = await fetch(`${origin}/SDK-WASM-LICENSE`);
    assert.equal(sdkLicenseResponse.status, 200);
    assert.equal(await sdkLicenseResponse.text(), sdkLicense);
    const rustResponse = await fetch(`${origin}/${rustNotices}`);
    assert.equal(rustResponse.status, 200);
    assert.match(rustResponse.headers.get('content-type'), /^application\/json\b/);
    const rust = await rustResponse.json();
    const wasmAsset = artifacts.find((artifact) => artifact.endsWith('.wasm'));
    assert.ok(wasmAsset);
    const wasm = await readFile(path.join(dist, wasmAsset));
    const digest = (bytes) => createHash('sha256').update(bytes).digest('hex');
    assert.equal(rust.artifact.sha256, digest(wasm));
    assert.ok(wasm.includes(Buffer.from(rust.observedBuild.rustc)), 'The recorded compiler must match the binary provenance');
    assert.deepEqual(rust.observedBuild.cargoEnvironment, {
      CARGO_NET_OFFLINE: 'true',
      CARGO_BUILD_JOBS: '2',
      CARGO_INCREMENTAL: '0',
      CARGO_PROFILE_DEV_DEBUG: '0',
    });
    assert.equal(rust.observedBuild.exactRustSourceVerified, false);
    const observed = new Map(rust.registryPackages.filter(({ binarySourcePath }) => binarySourcePath)
      .map((entry) => [`${entry.name}@${entry.version}`, entry]));
    const observedPaths = new Set(Array.from(wasm.toString('latin1').matchAll(
      /\/\.cargo\/registry\/src\/[^/\x00-\x20]+\/([a-zA-Z0-9_-]+-[0-9][A-Za-z0-9.\-+]+)(?=\/)/g), ([, name]) => name));
    assert.deepEqual(new Set([...observed.values()].map(({ name, version }) => `${name}-${version}`)), observedPaths);
    for (const key of ['ring@0.17.14', 'prost@0.12.6', 'wasm-bindgen@0.2.130']) {
      assert.ok(observed.get(key)?.notices.length, `Missing linked crate notice for ${key}`);
    }
    for (const [hash, contents] of Object.entries(rust.texts)) assert.equal(digest(contents), hash);
    for (const pkg of rust.registryPackages) {
      assert.match(pkg.crateSha256, /^[0-9a-f]{64}$/);
      assert.ok(pkg.license && pkg.notices.length > 0);
      for (const entry of pkg.notices) assert.ok(rust.texts[entry.sha256], `Missing notice body for ${pkg.name}/${entry.path}`);
    }
    assert.equal(rust.workspacePackages.find(({ name }) => name === 'mp-im-protocol')?.license, null);
    const copyrightResponse = await fetch(`${origin}/${rust.toolchainCopyright.artifact}`);
    assert.equal(copyrightResponse.status, 200);
    assert.match(copyrightResponse.headers.get('content-type'), /^application\/gzip\b/);
    const copyright = Buffer.from(await copyrightResponse.arrayBuffer());
    assert.equal(digest(copyright), rust.toolchainCopyright.gzipSha256);
    assert.equal(digest(gunzipSync(copyright)), rust.toolchainCopyright.htmlSha256);
    assert.equal((await fetch(`${origin}/package.json`)).status, 404);
  } finally {
    if (web) await new Promise((resolve) => web.close(resolve));
    await rm(dist, { recursive: true, force: true });
  }
});

test('should reject an emitted WASM with stale Rust notices', async () => {
  const dist = await mkdtemp(path.join(tmpdir(), 'mp-im-stale-rust-notices-'));
  try {
    await assert.rejects(build({
      configFile: path.join(app, 'vite.config.ts'), logLevel: 'silent', build: { outDir: dist },
      plugins: [{ name: 'fixture-stale-wasm-notices', generateBundle: { order: 'pre', handler(_options, bundle) {
        const wasm = Object.values(bundle).find((entry) => entry.type === 'asset' && entry.fileName.endsWith('.wasm'));
        assert.ok(wasm);
        wasm.source = Buffer.concat([Buffer.from(wasm.source), Buffer.from([0])]);
      } } }],
    }), /The Rust license inventory does not match the emitted WASM/);
  } finally {
    await rm(dist, { recursive: true, force: true });
  }
});

test('should expose deployment instructions, source attribution and hashes for the actual static files', async () => {
  const dist = await mkdtemp(path.join(tmpdir(), 'mp-im-release-inventory-'));
  const checkout = await mkdtemp(path.join(tmpdir(), 'mp-im-release-sources-'));
  let web;
  try {
    await build({ configFile: path.join(app, 'vite.config.ts'), logLevel: 'silent', build: { outDir: dist } });
    await verifyStaticSdk(dist);
    const checksums = await readFile(path.join(dist, checksumsFile), 'utf8');
    const entries = checksums.trimEnd().split('\n').map((line) => {
      const match = /^([a-f0-9]{64}) {2}([a-zA-Z0-9._/-]+)$/.exec(line);
      assert.ok(match, 'Use the sha256sum check-file format');
      return [match[2], match[1]];
    });
    const rootFiles = (await readdir(dist)).filter((name) => name !== checksumsFile && name !== 'assets');
    assert.ok(rootFiles.includes(sourceArchive), 'The static build must ship the Web source archive');
    assert.ok(rootFiles.includes('CAPABILITIES.md'), 'The static build must ship the reviewed browser capability ledger');
    const assetFiles = (await readdir(path.join(dist, 'assets'))).map((name) => `assets/${name}`);
    const expected = [...rootFiles, ...assetFiles].sort();
    assert.deepEqual(entries.map(([name]) => name), expected);
    const digest = (bytes) => createHash('sha256').update(bytes).digest('hex');
    for (const [name, expectedHash] of entries) {
      assert.equal(digest(await readFile(path.join(dist, name))), expectedHash, name);
    }
    const provenance = await readFile(path.join(dist, 'TWEB_SOURCES.md'), 'utf8');
    assert.equal(provenance, await readFile(path.join(app, 'third_party/tweb/SOURCES.md'), 'utf8'));
    const pinnedTree = /https:\/\/github\.com\/morethanwords\/tweb\/tree\/([a-f0-9]{40})\b/.exec(provenance);
    assert.ok(pinnedTree, 'The shipped tweb source record must link to an immutable upstream revision');
    for (const name of ['LICENSE', 'package.json']) {
      assert.ok(provenance.includes(`https://github.com/morethanwords/tweb/blob/${pinnedTree[1]}/${name}`),
        `The upstream ${name} must refer to the same revision as the source files`);
    }
    const guide = await readFile(path.join(dist, 'DEPLOYMENT.md'), 'utf8');
    assert.match(guide, /shasum -a 256 -c SHA256SUMS/);
    assert.match(guide, /\/oauth2\/im:credentials/);
    assert.match(guide, /WEB-IM-SOURCES\.tar\.gz/);
    assert.match(guide, /\]\(CAPABILITIES\.md\)/);
    const ledger = await readFile(path.join(dist, 'CAPABILITIES.md'), 'utf8');
    assert.match(ledger, /频道与论坛/);
    assert.match(ledger, /METHOD_NOT_SUPPORTED/);

    const archive = path.join(dist, sourceArchive);
    const archiveBytes = await readFile(archive);
    assert.equal(archiveBytes.readUInt32LE(4), 0, 'The gzip header must omit the build timestamp');
    const tarHeader = gunzipSync(archiveBytes).subarray(0, 512);
    const owner = Number.parseInt(tarHeader.toString('ascii', 108, 116), 8);
    const group = Number.parseInt(tarHeader.toString('ascii', 116, 124), 8);
    assert.deepEqual([owner, group], [0, 0], 'The source archive must omit local ownership');
    const { stdout: archiveIndex } = await run('tar', ['-tzf', archive]);
    const sourcePaths = archiveIndex.trimEnd().split('\n');
    assert.equal(new Set(sourcePaths).size, sourcePaths.length);
    assert.ok(sourcePaths.every((name) => !/(?:^|\/)(?:\.env[^/]*|\.git|node_modules|dist|target|output)(?:\/|$)/.test(name)));
    await run('tar', ['-xzpf', archive, '-C', checkout]);
    for (const source of sourcePaths) {
      const details = await stat(path.join(checkout, source));
      assert.equal(details.mtimeMs, 0, `Source archive must be independent of the checkout timestamp: ${source}`);
      assert.equal(details.mode & 0o7777, 0o644, `Source archive must be independent of the checkout file permissions: ${source}`);
    }
    const workspace = path.resolve(app, '../../..');
    for (const source of [
      'pnpm-lock.yaml', 'pnpm-workspace.yaml', 'web/apps/im/vite.config.ts', capabilityLedger,
      'web/apps/im/src/ported/tweb/mediaPaste.ts', 'web/apps/im/docs/static-delivery.md',
      'web/apps/im/third_party/tweb/SOURCES.md', 'web/apps/im/src/ported/tweb/selectionVisibility.ts',
      'web/apps/im/third_party/sdk-wasm/RUST_LICENSES.json',
      'web/apps/im/third_party/sdk-wasm/RUST-COPYRIGHT.html.gz',
      'sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js', 'sdk/bindings-wasm/pkg-web/LICENSE',
    ]) {
      assert.deepEqual(await readFile(path.join(checkout, source)), await readFile(path.join(workspace, source)), source);
    }
    assert.equal(ledger, await readFile(path.join(checkout, capabilityLedger), 'utf8'));
    const wasmAsset = assetFiles.find((name) => name.endsWith('.wasm'));
    assert.ok(wasmAsset);
    assert.equal(digest(await readFile(path.join(checkout, 'sdk/bindings-wasm/pkg-web/mp_sdk_wasm_bg.wasm'))),
      digest(await readFile(path.join(dist, wasmAsset))));

    web = await createDockerAcceptanceWeb(dist, createServer(() => assert.fail('Static inventory must not call Auth')));
    web.listen(0, '127.0.0.1');
    await once(web, 'listening');
    const origin = `http://127.0.0.1:${web.address().port}`;
    for (const [name, text] of [[checksumsFile, checksums], ['TWEB_SOURCES.md', provenance], ['DEPLOYMENT.md', guide],
      ['CAPABILITIES.md', ledger]]) {
      const response = await fetch(`${origin}/${name}`);
      assert.equal(response.status, 200);
      assert.match(response.headers.get('content-type'), /^text\/plain\b/);
      assert.equal(await response.text(), text);
    }
    const sourceResponse = await fetch(`${origin}/${sourceArchive}`);
    assert.equal(sourceResponse.status, 200);
    assert.match(sourceResponse.headers.get('content-type'), /^application\/gzip\b/);
    assert.equal(digest(Buffer.from(await sourceResponse.arrayBuffer())), digest(archiveBytes));
    assert.equal((await fetch(`${origin}/pnpm-lock.yaml`)).status, 404);

    const listedHashes = new Map(entries);
    for (const name of deliveryDocuments) {
      const response = await fetch(`${origin}/${name}`);
      assert.equal(response.status, 200, name);
      assert.equal(digest(Buffer.from(await response.arrayBuffer())), listedHashes.get(name), name);
    }
    const sums = path.join(dist, checksumsFile);
    const noticeEntry = `${listedHashes.get(rustNotices)}  ${rustNotices}\n`;
    for (const malformed of [checksums.replace(noticeEntry, ''), checksums + noticeEntry]) {
      await writeFile(sums, malformed);
      await assert.rejects(verifyStaticSdk(dist), { message: `校验清单须包含唯一交付文件条目 ${rustNotices}` });
    }
    await writeFile(sums, checksums);

    const replacedAsset = assetFiles.find((name) => name.endsWith('.js'));
    assert.ok(replacedAsset);
    await appendFile(path.join(dist, replacedAsset), '\n/* mixed release fixture */\n');
    await assert.rejects(verifyStaticSdk(dist), ({ message }) => {
      assert.equal(message, `浏览器入口或脚本与校验清单不一致 ${replacedAsset}`);
      return true;
    });
    const mismatches = [];
    for (const [name, expectedHash] of entries) {
      if (digest(await readFile(path.join(dist, name))) !== expectedHash) mismatches.push(name);
    }
    assert.deepEqual(mismatches, [replacedAsset]);
  } finally {
    if (web) await new Promise((resolve) => web.close(resolve));
    await rm(dist, { recursive: true, force: true });
    await rm(checkout, { recursive: true, force: true });
  }
});

test('should reject a rehashed source archive with the right SDK glue and a different WASM binary', async () => {
  const dist = await mkdtemp(path.join(tmpdir(), 'mp-im-mixed-archive-'));
  try {
    await build({ configFile: path.join(app, 'vite.config.ts'), logLevel: 'silent', build: { outDir: dist } });
    const checkout = path.join(dist, 'fixture-source');
    const sdkPath = 'sdk/bindings-wasm/pkg-web';
    await mkdir(path.join(checkout, sdkPath), { recursive: true });
    const binding = `${sdkPath}/mp_sdk_wasm.js`;
    const binary = `${sdkPath}/mp_sdk_wasm_bg.wasm`;
    const wasm = await readFile(path.resolve(app, '../../..', binary));
    await writeFile(path.join(checkout, binding), await readFile(path.resolve(app, '../../..', binding)));
    await writeFile(path.join(checkout, binary), Buffer.concat([wasm, Uint8Array.of(0, 1, 0)]));
    const archive = path.join(dist, sourceArchive);
    await run('tar', ['-czf', archive, '-C', checkout, binding, binary]);
    const inventory = path.join(dist, checksumsFile);
    const checksum = createHash('sha256').update(await readFile(archive)).digest('hex');
    const updated = (await readFile(inventory, 'utf8')).replace(/^[a-f0-9]{64}  WEB-IM-SOURCES\.tar\.gz$/m, `${checksum}  ${sourceArchive}`);
    await writeFile(inventory, updated);

    await assert.rejects(verifyStaticSdk(dist), { message: '静态源码包中的 WASM 与受检 Web SDK 不一致' });
  } finally {
    await rm(dist, { recursive: true, force: true });
  }
});
