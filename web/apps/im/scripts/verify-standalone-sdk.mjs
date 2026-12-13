import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { callOperations, checkBrowserSdkExports, checkBrowserSdkInitialization, matrixOperations } from './browser-sdk-export-check.mjs';

/** Checks a candidate SDK package in place before it can replace the installed package. */
async function verifyCandidate(packageDir) {
  const glue = pathToFileURL(resolve(packageDir, 'mp_sdk_wasm.js'));
  const wasm = resolve(packageDir, 'mp_sdk_wasm_bg.wasm');
  const sdk = await import(glue.href);
  const scenario = '独立 Web IM SDK 候选包';
  const methods = [...matrixOperations, ...callOperations];
  const wasmModule = checkBrowserSdkExports(scenario, methods,
    sdk.MessagingClient?.prototype ?? {}, () => new WebAssembly.Module(readFileSync(wasm)));
  await checkBrowserSdkInitialization(scenario, methods, sdk.default, wasmModule);
}

try {
  const [candidate, ...extra] = process.argv.slice(2);
  if (!candidate || extra.length) throw new Error('用法：verify:sdk:standalone <候选包目录>');
  await verifyCandidate(candidate);
  process.stdout.write('独立 Web IM SDK 导出检查通过\n');
} catch (error) {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
}
