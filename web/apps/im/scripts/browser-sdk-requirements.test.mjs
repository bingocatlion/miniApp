import assert from 'node:assert/strict';
import { test } from 'node:test';
import * as preflight from './browser-sdk-requirements.mjs';
import { attachmentOperations, callOperations, matrixOperations, privateMessagingOperations } from './browser-sdk-export-check.mjs';
const { requireBrowserSdkExports } = preflight;

test('should report each missing browser export before a full acceptance scenario starts', () => {
  const methods = ['downloadWire2Attachment', 'uploadWire2Attachment', 'queueWire2Attachment'];
  const incomplete = { downloadWire2Attachment() {}, uploadWire2Attachment: true };
  assert.throws(() => requireBrowserSdkExports('附件收发', methods, incomplete), {
    message: '附件收发缺少 WASM 导出对应的 JavaScript 方法 uploadWire2Attachment、queueWire2Attachment',
  });
  const current = Object.fromEntries(methods.map((method) => [method, () => {}]));
  assert.doesNotThrow(() => requireBrowserSdkExports('附件收发', methods, current));
});

test('should reject generated JavaScript entry points when their actual WASM functions are missing', () => {
  const emptyModule = new WebAssembly.Module(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));
  assert.throws(() => requireBrowserSdkExports('浏览器私聊', ['queueWire2Text', 'getHistory'], undefined, emptyModule), {
    message: '浏览器私聊的 WASM 二进制缺少函数导出 queueWire2Text、getHistory',
  });
});

test('should report missing JavaScript methods and missing WASM functions in the same preflight', () => {
  const prototype = { queueWire2Text() {} };
  const binary = new WebAssembly.Module(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));
  assert.throws(() => requireBrowserSdkExports('浏览器私聊', ['queueWire2Text', 'getHistory'], prototype, binary), {
    message: '浏览器私聊缺少 WASM 导出对应的 JavaScript 方法 getHistory\n浏览器私聊的 WASM 二进制缺少函数导出 queueWire2Text、getHistory',
  });
});

test('should accept private-message entry points exported by the current generated WASM', () => {
  assert.doesNotThrow(() => requireBrowserSdkExports('浏览器私聊',
    [...privateMessagingOperations, 'queueWire2Text', 'getHistory', 'get_local_dialogs_page']));
});

test('should require the range binding and binary before the authenticated attachment fixture starts', () => {
  const wholeFileOnly = {
    uploadWire2Attachment() {}, queueWire2Attachment() {}, downloadWire2Attachment() {},
    createWire2BasicGroup() {}, getCurrentBasicGroup() {}, abortWire2MultipartAttachment() {},
  };
  const binary = new WebAssembly.Module(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));
  assert.throws(() => preflight.requireBrowserAttachmentSdkExports(wholeFileOnly, binary), ({ message }) => {
    const [bindings, wasm] = message.split('\n');
    assert.match(bindings, /JavaScript 方法 downloadWire2AttachmentRange$/);
    assert.match(wasm, /WASM 二进制缺少函数导出 .*downloadWire2AttachmentRange/);
    return true;
  });
});

test('should reject a browser SDK without multipart cancellation before accepting direct multipart uploads', () => {
  const cancellation = 'abortWire2MultipartAttachment';
  const withoutCancellation = Object.fromEntries(attachmentOperations
    .filter((operation) => operation !== cancellation).map((operation) => [operation, () => {}]));
  const emptyBinary = new WebAssembly.Module(Uint8Array.of(0, 97, 115, 109, 1, 0, 0, 0));

  assert.throws(() => preflight.requireBrowserAttachmentSdkExports(withoutCancellation, emptyBinary), ({ message }) => {
    const [bindings, wasm] = message.split('\n');
    assert.match(bindings, /JavaScript 方法 abortWire2MultipartAttachment$/);
    assert.match(wasm, /WASM 二进制缺少函数导出 .*abortWire2MultipartAttachment/);
    return true;
  });
  assert.ok(matrixOperations.includes(cancellation));
});

test('should require the group lifecycle exports before preparing the real browser fixture', () => {
  assert.equal(typeof preflight.requireBrowserGroupSdkExports, 'function');
  const readOnly = {
    getCurrentBasicGroup() {}, getWire2BasicGroupRoster() {},
    get_local_dialogs_page() {}, getHistory() {}, queueWire2Text() {},
  };
  assert.throws(() => preflight.requireBrowserGroupSdkExports(readOnly), {
    message: '浏览器群聊缺少 WASM 导出对应的 JavaScript 方法 createWire2BasicGroup、changeWire2BasicGroupMembership、editWire2BasicGroupInfo、queueWire2TextReply',
  });
  const complete = {
    ...readOnly, createWire2BasicGroup() {}, changeWire2BasicGroupMembership() {},
    editWire2BasicGroupInfo() {}, queueWire2TextReply() {},
  };
  assert.doesNotThrow(() => preflight.requireBrowserGroupSdkExports(complete));
});

test('should reject a Docker matrix SDK with read and reply support but no message management exports', async () => {
  const initial = Object.fromEntries([
    ...privateMessagingOperations,
    'getCurrentBasicGroup', 'getWire2BasicGroupRoster', 'get_local_dialogs_page', 'getHistory', 'queueWire2Text',
    'createWire2BasicGroup', 'changeWire2BasicGroupMembership', 'editWire2BasicGroupInfo', 'queueWire2TextReply',
    'uploadWire2Attachment', 'queueWire2Attachment', 'downloadWire2Attachment', 'downloadWire2AttachmentRange',
    'abortWire2MultipartAttachment',
  ].map((method) => [method, () => {}]));

  await assert.rejects(preflight.requireBrowserDockerMatrixSdkExports(initial), {
    message: 'Docker 浏览器矩阵缺少 WASM 导出对应的 JavaScript 方法 queueWire2TextEdit、queueWire2Reaction、queueWire2Forward、queueWire2Retract、searchWire2Messages、setWire2DialogPinned、setWire2DialogUnread、setWire2Typing、' + callOperations.join('、'),
  });
});
