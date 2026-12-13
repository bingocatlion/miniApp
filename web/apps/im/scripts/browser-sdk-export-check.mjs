export const privateMessagingOperations = [
  'configureProtocolRuntimeFromPlatform', 'getConfirmedImScope', 'set_update_listener',
  'searchImUsers', 'getImUserProfile', 'getWire2OutboxStatus', 'markRead', 'disconnect',
];
export const groupOperations = [
  'getCurrentBasicGroup', 'getWire2BasicGroupRoster', 'get_local_dialogs_page', 'getHistory', 'queueWire2Text',
  'createWire2BasicGroup', 'changeWire2BasicGroupMembership', 'editWire2BasicGroupInfo', 'queueWire2TextReply',
];
export const attachmentOperations = [
  'uploadWire2Attachment', 'queueWire2Attachment', 'downloadWire2Attachment', 'downloadWire2AttachmentRange',
  'createWire2BasicGroup', 'getCurrentBasicGroup', 'abortWire2MultipartAttachment',
];
export const messageOperations = [
  'queueWire2TextEdit', 'queueWire2Reaction', 'queueWire2Forward', 'queueWire2Retract',
  'searchWire2Messages', 'setWire2DialogPinned', 'setWire2DialogUnread', 'setWire2Typing',
];
export const matrixOperations = [...new Set([
  ...privateMessagingOperations, ...groupOperations, ...attachmentOperations, ...messageOperations,
])];
export const callOperations = [
  'registerWire2RelayCallEndpoint', 'subscribeWire2P2pCalls', 'pullWire2P2pMailbox',
  'openWire2P2pCall', 'listWire2CallDevices', 'getWire2TurnGrant',
  'publishWire2CallDeviceKey', 'getWire2CallDeviceKey', 'getWire2OwnCallKeyRevision',
];

/** Checks JavaScript methods and, when supplied, the matching compiled WASM function exports. */
export function checkBrowserSdkExports(scenario, methods, prototype, openWasm) {
  const missing = methods.filter((method) => typeof prototype[method] !== 'function');
  const problems = missing.length ? [`${scenario}缺少 WASM 导出对应的 JavaScript 方法 ${missing.join('、')}`] : [];
  let wasmModule;
  if (openWasm) {
    let exports;
    try {
      wasmModule = openWasm();
      exports = WebAssembly.Module.exports(wasmModule);
    } catch (cause) {
      throw new Error([...problems, `${scenario}无法读取或解析 WASM 二进制`].join('\n'), { cause });
    }
    const functions = new Set(exports.filter(({ kind }) => kind === 'function').map(({ name }) => name));
    const missingFunctions = methods.filter((method) => !functions.has(`messagingclient_${method}`));
    if (missingFunctions.length) problems.push(`${scenario}的 WASM 二进制缺少函数导出 ${missingFunctions.join('、')}`);
  }
  if (problems.length) throw new Error(problems.join('\n'));
  return wasmModule;
}

/** Initializes the exact checked binary from memory through the generated browser entry point. */
export async function checkBrowserSdkInitialization(scenario, methods, initialize, wasmModule) {
  try {
    if (typeof initialize !== 'function') throw new Error('缺少 JavaScript 默认初始化入口');
    const exports = await initialize({ module_or_path: wasmModule });
    const unavailable = methods.filter((method) => typeof exports?.[`messagingclient_${method}`] !== 'function');
    if (unavailable.length) throw new Error(`初始化结果缺少 WASM 函数 ${unavailable.join('、')}`);
  } catch (cause) {
    throw new Error(`${scenario}的 JavaScript 与 WASM 无法完成初始化\n${cause instanceof Error ? cause.message : String(cause)}`, { cause });
  }
}
