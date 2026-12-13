# 矩阵预检核对实际 WASM 与归档对应关系

浏览器验收原来根据 JavaScript 原型判断 SDK 方法是否存在。混用旧二进制时，JavaScript 方法存在，但调用所需函数仍可能缺失。另一个回归用例保留正确的归档绑定，替换归档内的 WASM，再重新计算外层 SHA-256。旧预检接受了这两个不一致的产物。

预检先检查所需的 JavaScript 方法，再读取 WASM 模块的函数导出。矩阵将受检 WASM、静态 WASM 和归档内 WASM 的摘要与清单比对，并核对归档中的 JavaScript 绑定。

两条回归均先复现预检误通过，修复后能报告缺失方法或不匹配的文件。当前冻结 SDK 的私聊函数和完整静态包通过校验。完整矩阵仍会在服务启动前报告缺失的九个导出。 [二进制预检回执](../../openspec/changes/standalone-web-im/evidence/local-web-wasm-binary-preflight.json)
