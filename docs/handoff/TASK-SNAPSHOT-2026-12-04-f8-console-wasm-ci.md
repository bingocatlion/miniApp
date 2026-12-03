# F8 10.4 控制台 WASM 发布门禁

SDK 的 `sdk-wasm` 作业现构建经 Binaryen 133 优化的三面发布产物。检查会扫描允许的管理面及公共路由，按 gzip 预算判定结果，再输出 JSON 和 GitHub 作业摘要。失败报告仍进入工作流的制品上传步骤。 [CI 配置](../../.github/workflows/sdk.yml)

| 管理面 | 本地 Linux Node 22 gzip 字节 | 预算字节 |
| --- | ---: | ---: |
| 开发者 | 369,124 | 380,000 |
| 租户 | 333,766 | 380,000 |
| 运营 | 331,887 | 400,000 |

有效的超限租户 WASM 副本在 Linux 容器测得 399,856 字节，检查以状态码 1 退出，报告包含三面结果。对完整发布构建注入同一测试段时，检查也以 1 退出且没有复制产物。Node 22 容器通过 5 项门禁测试。三面发布产物通过本地 Chrome 合同。 [检查用例](../../sdk/scripts/check-console-wasm.test.mjs)

GitHub API 返回 SDK 工作流状态 `disabled_manually`。本阶段的报告来自本地构建和 Linux 容器。额外运行既有 SDK 工具链测试时，Xcode 模拟用例在模拟 Cargo 的 `pkgid` 步骤失败。 [既有测试](../../sdk/scripts/toolchain-env.test.mjs)

F8 进度为 **38/56**。下一阶段为 10.5 三面登录、菜单与按钮码端到端验收。
