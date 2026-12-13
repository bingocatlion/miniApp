import { readFileSync } from 'node:fs';
import * as sdk from '../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm.js';
import { attachmentOperations, callOperations, checkBrowserSdkExports, checkBrowserSdkInitialization,
  groupOperations, matrixOperations, messageOperations } from './browser-sdk-export-check.mjs';

const wasmFile = new URL('../../../../sdk/bindings-wasm/pkg-web/mp_sdk_wasm_bg.wasm', import.meta.url);
const installedPrototype = sdk.MessagingClient?.prototype ?? {};

/** Verifies both the generated JavaScript methods and the linked WASM functions before starting services. */
export function requireBrowserSdkExports(scenario, methods, prototype = installedPrototype, wasmModule) {
  const openWasm = wasmModule || prototype === installedPrototype
    ? () => wasmModule ?? new WebAssembly.Module(readFileSync(wasmFile)) : undefined;
  return checkBrowserSdkExports(scenario, methods, prototype, openWasm);
}

/** Requires the group lifecycle operations from the same WASM package the browser will load. */
export function requireBrowserGroupSdkExports(prototype) {
  requireBrowserSdkExports('浏览器群聊', groupOperations, prototype);
}

/** Requires the SDK operations for attachment transfers in both conversation types. */
export function requireBrowserAttachmentSdkExports(prototype, wasmModule) {
  requireBrowserSdkExports('浏览器附件收发', attachmentOperations, prototype, wasmModule);
}

/** Reports missing operations and verifies the installed browser initializer before starting the Docker matrix. */
export async function requireBrowserDockerMatrixSdkExports(prototype) {
  const scenario = 'Docker 浏览器矩阵';
  const methods = [...matrixOperations, ...callOperations];
  const wasmModule = requireBrowserSdkExports(scenario, methods, prototype);
  if (wasmModule) await checkBrowserSdkInitialization(scenario, methods, sdk.default, wasmModule);
}

/** Requires call signaling, TURN and device-key operations before starting the real browser call fixture. */
export function requireBrowserCallSdkExports() {
  requireBrowserSdkExports('浏览器 Wire2 通话', callOperations);
}

/** Checks the browser methods exercised by the message management acceptance. */
export function requireBrowserMessageOperationSdkExports() {
  requireBrowserSdkExports('浏览器消息操作', messageOperations);
}
