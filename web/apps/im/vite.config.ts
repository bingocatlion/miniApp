import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import type { Plugin } from 'vite';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';

const licenseFile = 'THIRD_PARTY_LICENSES.json';
const sdkLicense = new URL('../../../sdk/bindings-wasm/pkg-web/LICENSE', import.meta.url);
const sdkRustFiles = {
  'SDK-WASM-RUST-LICENSES.json': 'web/apps/im/third_party/sdk-wasm/RUST_LICENSES.json',
  'SDK-WASM-RUST-COPYRIGHT.html.gz': 'web/apps/im/third_party/sdk-wasm/RUST-COPYRIGHT.html.gz',
} as const;
const workspace = fileURLToPath(new URL('../../..', import.meta.url));
const sdkWebPackage = fileURLToPath(new URL('../../../sdk/bindings-wasm/pkg-web', import.meta.url));
const sourceArchive = 'WEB-IM-SOURCES.tar.gz';
const capabilityLedger = 'docs/architecture/standalone-web-im-capabilities.md';
const publicFiles = ['LICENSE', 'THIRD_PARTY_NOTICES.md', 'UUID-LICENSE', 'im-push-worker.js'];
const deliveryDocuments = new Map([
  ['DEPLOYMENT.md', new URL('./docs/static-delivery.md', import.meta.url)],
  ['CAPABILITIES.md', new URL(`../../../${capabilityLedger}`, import.meta.url)],
  ['TWEB_SOURCES.md', new URL('./third_party/tweb/SOURCES.md', import.meta.url)],
  ['SDK-WASM-SOURCES.md', new URL('./docs/sdk-wasm-source.md', import.meta.url)],
]);
const licenseFallbacks = new Map([
  ['@astryxdesign/core@0.7.16', new URL('./third_party/astryx/LICENSE', import.meta.url)],
  ['@stylexjs/stylex@0.19.2', new URL('./third_party/stylex/LICENSE', import.meta.url)],
]);

interface BundleLicense {
  name: string;
  version: string;
  text?: string;
}

/** Collects source and documentation from an explicitly selected tree. */
function sourceFiles(directory: string, pattern: RegExp): string[] {
  return readdirSync(join(workspace, directory), { withFileTypes: true }).flatMap((entry) => {
    if (entry.name.startsWith('.')) return [];
    const path = `${directory}/${entry.name}`;
    if (entry.isDirectory()) return sourceFiles(path, pattern);
    return entry.isFile() && pattern.test(entry.name) ? [path] : [];
  });
}

/** Packages the Web sources, locked build inputs and the exact prebuilt SDK dependency. */
function webSourceArchive(): Buffer {
  const app = 'web/apps/im';
  const sdk = 'sdk/bindings-wasm';
  const files = [
    '.npmrc', 'package.json', 'pnpm-lock.yaml', 'pnpm-workspace.yaml',
    capabilityLedger, 'docs/contracts/fixtures/wire2-call-device-key-proof.json',
    ...['LICENSE', 'THIRD_PARTY_NOTICES.md', 'README.md', 'index.html', 'package.json',
      'tsconfig.json', 'vite.config.ts'].map((file) => `${app}/${file}`),
    ...publicFiles.map((file) => `${app}/public/${file}`),
    ...sourceFiles(`${app}/src`, /\.(?:tsx?|css|json|svg|png|jpe?g|webp|woff2?)$/),
    ...sourceFiles(`${app}/host`, /\.mjs$/),
    ...sourceFiles(`${app}/scripts`, /\.mjs$/),
    ...sourceFiles(`${app}/docs`, /\.md$/),
    ...sourceFiles(`${app}/third_party`, /(?:\.md$|LICENSE$)/),
    'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml',
    'sdk/core/Cargo.toml', 'sdk/core/build.rs',
    ...sourceFiles('sdk/core/src', /\.(?:rs|toml)$/),
    ...sourceFiles('sdk/core/examples', /\.(?:rs|toml)$/),
    ...sourceFiles('sdk/core/tests', /\.(?:rs|toml)$/),
    'sdk/bindings-wasm/Cargo.toml',
    ...sourceFiles('sdk/bindings-wasm/src', /\.(?:rs|toml)$/),
    ...sourceFiles('sdk/bindings-wasm/examples', /\.(?:rs|toml)$/),
    ...sourceFiles('sdk/third_party', /(?:\.rs$|\.toml$|\.md$|LICENSE$)/),
    ...sourceFiles('crates/mp-contract/src', /\.(?:rs|toml)$/),
    ...sourceFiles('crates/mp-kernel/src', /\.(?:rs|toml)$/),
    ...sourceFiles('crates/mp-im-protocol/src', /\.(?:rs|toml|proto)$/),
    'crates/mp-contract/Cargo.toml', 'crates/mp-contract/build.rs',
    'crates/mp-kernel/Cargo.toml',
    'crates/mp-im-protocol/Cargo.toml', 'crates/mp-im-protocol/build.rs',
    ...Object.values(sdkRustFiles),
    ...sourceFiles(`${sdk}/types`, /\.d\.ts$/),
    `${sdk}/typescript/index.d.ts`,
    ...['LICENSE', 'package.json', 'mp_sdk_wasm.js', 'mp_sdk_wasm.d.ts', 'mp_sdk_wasm_bg.wasm',
      'mp_sdk_wasm_bg.wasm.d.ts'].map((file) => `${sdk}/pkg-web/${file}`),
  ].sort();
  const tarVersion = execFileSync('tar', ['--version'], { encoding: 'utf8' });
  const ownership = tarVersion.startsWith('bsdtar')
    ? ['--uid', '0', '--gid', '0', '--uname', 'root', '--gname', 'root']
    : ['--owner=root:0', '--group=root:0'];
  const staging = mkdtempSync(join(tmpdir(), 'mp-web-im-source-package-'));
  try {
    for (const file of files) {
      const source = join(workspace, file);
      if (!lstatSync(source).isFile()) throw new Error(`Non-file Web source input: ${file}`);
      const staged = join(staging, file);
      mkdirSync(dirname(staged), { recursive: true });
      copyFileSync(source, staged);
      // Build inputs are data or scripts invoked through Node. Checkout modes are not part of the package.
      chmodSync(staged, 0o644);
      utimesSync(staged, 0, 0);
    }
    const archive = execFileSync('tar', ['--format', 'ustar', ...ownership, '-cf', '-', '-C', staging, ...files], {
      env: { ...process.env, COPYFILE_DISABLE: '1' },
      maxBuffer: 64 * 1024 * 1024,
    });
    return gzipSync(archive);
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

/** Ships version-matched notices and verification data alongside the compiled client. */
function distributionFiles(): Plugin {
  return {
    name: 'web-im-distribution-files',
    apply: 'build',
    generateBundle: {
      order: 'post',
      handler(_options, bundle) {
        const output = bundle[licenseFile];
        if (output?.type !== 'asset') this.error(`Expected Vite to emit ${licenseFile}`);
        const entries = JSON.parse(Buffer.from(output.source).toString('utf8')) as BundleLicense[];
        for (const entry of entries) {
          const fallback = licenseFallbacks.get(`${entry.name}@${entry.version}`);
          if (!entry.text && fallback) entry.text = readFileSync(fallback, 'utf8').trim();
        }
        output.source = JSON.stringify(entries, null, 2) + '\n';
        this.emitFile({ type: 'asset', fileName: 'SDK-WASM-LICENSE', source: readFileSync(sdkLicense) });
        const rustLicenses = readFileSync(join(workspace, sdkRustFiles['SDK-WASM-RUST-LICENSES.json']));
        const rustCopyright = readFileSync(join(workspace, sdkRustFiles['SDK-WASM-RUST-COPYRIGHT.html.gz']));
        const rust = JSON.parse(rustLicenses.toString('utf8')) as {
          artifact: { sha256: string };
          toolchainCopyright: { gzipSha256: string };
        };
        const sdkAsset = Object.values(bundle).some((item) => item.type === 'asset' && item.fileName.endsWith('.wasm')
          && createHash('sha256').update(item.source).digest('hex') === rust.artifact.sha256);
        if (!sdkAsset) this.error('The Rust license inventory does not match the emitted WASM');
        if (createHash('sha256').update(rustCopyright).digest('hex') !== rust.toolchainCopyright.gzipSha256) {
          this.error('The Rust toolchain copyright archive does not match its inventory');
        }
        this.emitFile({ type: 'asset', fileName: 'SDK-WASM-RUST-LICENSES.json', source: rustLicenses });
        this.emitFile({ type: 'asset', fileName: 'SDK-WASM-RUST-COPYRIGHT.html.gz', source: rustCopyright });
        this.emitFile({ type: 'asset', fileName: sourceArchive, source: webSourceArchive() });
        for (const [fileName, sourcePath] of deliveryDocuments) {
          this.emitFile({ type: 'asset', fileName, source: readFileSync(sourcePath) });
        }
      },
    },
    writeBundle: {
      order: 'post',
      handler({ dir }, bundle) {
        if (!dir) this.error('Web IM expects a directory build');
        const files = [...new Set([...publicFiles, ...Object.keys(bundle)])].sort();
        const checksums = files.map((file) => {
          const digest = createHash('sha256').update(readFileSync(join(dir, file))).digest('hex');
          return `${digest}  ${file}`;
        });
        writeFileSync(join(dir, 'SHA256SUMS'), checksums.join('\n') + '\n');
      },
    },
  };
}

export default defineConfig({
  root: fileURLToPath(new URL('.', import.meta.url)),
  plugins: [react(), distributionFiles()],
  build: { license: { fileName: licenseFile } },
  optimizeDeps: { include: ['uuid'] },
  test: {
    include: ['src/**/*.test.{ts,tsx}'],
    environment: 'jsdom',
    setupFiles: ['./src/test/setup.ts'],
    restoreMocks: true,
    clearMocks: true,
    maxWorkers: 2,
  },
  server: {
    host: '127.0.0.1',
    // The browser SDK is imported through Vite's /@fs endpoint. Keep this
    // allowlist scoped to the web workspace and the prebuilt SDK package.
    fs: { allow: [fileURLToPath(new URL('../..', import.meta.url)), sdkWebPackage] },
    proxy: {
      '/api/im-auth': process.env.IM_AUTH_HOST_PROXY_TARGET ?? 'http://127.0.0.1:4180',
      '/oauth2/im:credentials': process.env.IM_AUTH_HOST_PROXY_TARGET ?? 'http://127.0.0.1:4180',
    },
  },
  preview: {
    host: '127.0.0.1',
  },
});
