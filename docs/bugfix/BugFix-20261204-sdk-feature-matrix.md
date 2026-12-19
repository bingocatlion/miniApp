# SDK feature 矩阵的隔离检查

原 SC-04 将 `cargo tree` 管道中失败的 Cargo 进程视为管理 feature 无匹配。测试令 Cargo 返回 42 时，旧脚本仍记录通过并返回 0。修复后，脚本先检查 Cargo 的退出状态，再从 `mp-sdk-core` 自身的 feature 图检查管理面开关。

矩阵增加了正式 Web 宿主的基础版和按需启用 IM 的构建行。基础版对应独立的 `mp-im-protocol` 反查，三个管理 feature 均有原生编译拒绝行。既有 WASM 默认构建继续作为兼容组合验收。

```sh
node --test sdk/scripts/verify-feature-matrix.test.mjs
CARGO_NET_OFFLINE=true MATRIX_ONLY=no-management bash sdk/scripts/verify-feature-matrix.sh
CARGO_NET_OFFLINE=true MATRIX_ONLY=bindings-wasm/host- bash sdk/scripts/verify-feature-matrix.sh
```

本机两套实际 Web 宿主构建通过，无 IM 构建的反向依赖检查通过。原生分别启用 `management-dev`、`management-tenant`、`management-ops` 均返回预期编译诊断。9 项 Node 静态和工具链检查通过。带 IM 的 WASM 构建仍报告 `js_sys::Object::has_own_property` 弃用提示。
