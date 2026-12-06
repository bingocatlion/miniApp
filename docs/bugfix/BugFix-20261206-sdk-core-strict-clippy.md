# 默认宿主 SDK 的严格 Clippy 门禁

F6 1.5 要求 SDK CI 执行严格 Clippy。使用工作流固定的 Rust 1.96.0 执行 `cargo clippy --locked -p mp-sdk-core --lib -- -D warnings`，默认宿主库初次报告 55 条诊断。SDK 工作流也缺少这条命令。

整理默认宿主的文件和缓存实现，保留文件 ID 字节、排序方向、公开函数签名、缓存序列化和异步下载的 `Send` 约定。兼容签名的 lint 预期只绑定到对应函数。失败遥测继续只允许四种固定原因。回归使用任意宿主文本验证会转换成 `other`，并核对四种已知原因及没有原因的输入。

在 `sdk-core` 作业安装 Clippy 并运行与本地相同的命令。工作流合同从缺少 Clippy 组件及步骤时失败，到接入后通过。默认配置 445 项通过、51 项既有忽略。非 IM WASM 宿主编译通过。IM 配置、四目标矩阵及远端验收依旧由 F6 1.5 和 2.10 跟踪。 [阶段回执](../gates/evidence/f6-sdk-core-strict-clippy-20261206/receipt.json)

[SDK 工作流](../../.github/workflows/sdk.yml) · [工作流合同](../../scripts/ci/source-workflows.test.mjs)
