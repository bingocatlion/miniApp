# 默认 Web 宿主的 WASM 体积门禁

旧检查器只扫描预设的 wasm-pack 目录。向它提交独立宿主包路径时，输出 `Targets passed: 0/0` 并返回 0。新入口 `--host <目录>` 检查宿主 WASM 二进制和 JavaScript 加载器，输出机器可读报告。缺少文件、文件为空或 gzip 合计超过 2 MiB 时返回 1。

```sh
node --test sdk/bindings-wasm/scripts/check-host-bundle-size.test.mjs sdk/scripts/check-console-wasm.test.mjs
node sdk/bindings-wasm/scripts/check-bundle-size.js --host "$host_output"
```

7 项回归通过。工作流构建默认宿主的 Release 产物、执行 `wasm-opt -Oz` 并保留检查报告。 [阶段记录](../handoff/TASK-SNAPSHOT-2026-12-05-f6-host-wasm-size.md)
