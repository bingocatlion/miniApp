# BF-20261203-F8-03 Console SDK 的 Node ESM 导入

直接导入 `dist/index.js` 时，Node 对 `dist/instance` 返回 `ERR_MODULE_NOT_FOUND`。构建从 TypeScript 保留了无扩展名的相对路径，原先的 Vitest 和 Vite 可解析这些路径，未检出发行产物问题。

手写 SDK 模块以 `.js` 后缀引用本地产物，TypeScript 源码检查仍解析对应 `.ts`。CI 在构建后用 Node 原生导入根入口和 `./fallback`。前端工作区在类型检查和适配层测试前构建 SDK，隔离检出无需已有 `dist`。 [验收快照](../handoff/TASK-SNAPSHOT-2026-12-03-f8-console-request-adapter.md)
