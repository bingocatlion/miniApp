import { appendFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { gzipSync } from 'node:zlib';
import { build, version as esbuildVersion } from 'esbuild';

const limitBytes = 60_000;
const gzipLevel = 6;
const { values } = parseArgs({ options: { package: { type: 'string' }, report: { type: 'string' } } });
const directory = resolve(values.package ?? fileURLToPath(new URL('.', import.meta.url)));
const pkg = JSON.parse(await readFile(join(directory, 'package.json'), 'utf8'));

/** Measures the code a browser bundler reaches from one published ESM entry. */
async function measure(entry, target) {
  try {
    if (typeof target !== 'string' || !target.startsWith('./dist/')) {
      throw new Error('Expected an ESM entry below dist/');
    }
    const { outputFiles } = await build({
      absWorkingDir: directory,
      entryPoints: [target],
      external: Object.keys(pkg.peerDependencies ?? {}),
      bundle: true,
      format: 'esm',
      platform: 'browser',
      target: 'es2022',
      logLevel: 'silent',
      minify: true,
      write: false
    });
    const { contents } = outputFiles[0];
    const gzipBytes = gzipSync(contents, { level: gzipLevel }).length;
    return { entry, target, limitBytes, bytes: contents.length, gzipBytes, passed: gzipBytes <= limitBytes };
  } catch (error) {
    return { entry, target, limitBytes, bytes: null, gzipBytes: null, passed: false, error: error.message };
  }
}

const entries = await Promise.all(Object.entries(pkg.exports ?? {}).map(([entry, target]) => measure(entry, target?.import)));
const passed = entries.length > 0 && entries.every(item => item.passed);
const report = { passed, esbuild: esbuildVersion, gzip: { level: gzipLevel, zlib: process.versions.zlib }, entries };
if (values.report) {
  await mkdir(dirname(values.report), { recursive: true });
  await writeFile(values.report, JSON.stringify(report, null, 2) + '\n');
}

const summary = [
  '## Console SDK TypeScript entry budgets', '',
  '| Entry | Minified bytes | gzip bytes | Budget bytes | Result |',
  '| --- | ---: | ---: | ---: | --- |',
  ...entries.map(item => `| ${item.entry} | ${item.bytes ?? '—'} | ${item.gzipBytes ?? '—'} | ${item.limitBytes} | ${item.passed ? 'PASS' : 'FAIL'} |`),
  ...entries.filter(item => item.error).map(item => `\n${item.entry}: ${item.error}`),
  ...(entries.length ? [] : ['\nNo ESM package exports found.']),
  ''
].join('\n');
console.log(summary);
if (process.env.GITHUB_STEP_SUMMARY) await appendFile(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
if (!passed) process.exitCode = 1;
