# 原生 SDK CI 测试与 WASM 管理功能隔离

`sdk-core` 在原生 runner 执行 `cargo test -p mp-sdk-core --features management`，触发 SDK 的 `management-* features are wasm32-only` 编译拒绝。原生测试步骤因此提前退出，后续动画测试不可达。现有 `sdk-wasm` 负责管理功能的编译和控制台制品构建。

原生作业改为分别运行锁定依赖的默认 SDK 和动画测试。隔离步骤另外运行 `management-dev`、`management-tenant`、`management-ops` 三项反向矩阵，只有原生编译返回规定的 WASM 专用诊断才通过。

复验从 `.github/workflows/sdk.yml` 提取真实 shell。Cargo 夹具按目标边界拒绝原生管理命令。修复前退出 101，修复后依次调用两个原生测试命令并通过。SDK 源码缺失时的两个退出检查继续通过。

```sh
node --test scripts/ci/source-workflows.test.mjs
```

本机执行两条实际 Cargo 命令时，一次历史合同制品混用导致编译失败。按包清理 dev 制品后加载当前合同版本。默认套件 396 项和动画套件 410 项通过，零失败，各有 51 项既有 ignored。 [原生测试回执](../gates/evidence/f6-sdk-native-suites-20261205/receipt.json)
