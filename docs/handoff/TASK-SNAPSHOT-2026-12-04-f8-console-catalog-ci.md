# F8 3.3 控制台 SDK 契约门禁验收

前端 CI 的 SDK 单测现在包含 CS-14。对照 catalog 逐项调用开发者 64 个、租户 79 个、运营 93 个 TS 方法，并核对每面 Rust/WASM 生成绑定与分派表。WASM 生成表另含 4 个公开方法。测试显式检查收件箱读写与 R16 中属于控制台面的接口。 [前端工作流](../../.github/workflows/frontend.yml) · [覆盖用例](../../sdk/console-sdk/tests/unit/catalog-coverage.test.ts)

| 本地隔离探针 | 实测结果 |
| --- | --- |
| 在生成的 `fallback/management.ts` 追加一行 | `gen-sdk.mjs --check` 以状态码 1 退出，并报告具体文件 |
| 在 `v-auth` 使用 `dev.apps.clone` | `product-check` 报越界，退出 1。数组表达式另由模板检查拒绝 |
| 移除 `dev.inbox.mark_read` 的 TS 函数 | SDK 契约测试退出 1，并指出缺失方法 |
| 移除 `tenant.host_apps.push_credentials.put` 的 WASM 分派项 | SDK 契约测试退出 1，并指出缺失项 |

根工作区的生成物类型检查在隔离源码中通过，SDK 构建和导出检查通过。SDK 单测 213 项、Web Vitest 169 项、catalog 工具测试 49 项通过。 [CI 修复记录](../bugfix/BugFix-20261204-console-contract-ci.md)

本阶段初次执行 `dd` 工作流全体脚本测试时，在变更前的提交归档中复现了两项历史失败。后续修复了便携 IM 宿主的 OAuth 挂载断言，`0015_outbox_retry_schedule` 的扩展迁移断言仍待解决。上述验收使用本地 CI 命令，F1 4.9 的远端探针 PR 继续单独跟踪。F8 进度为 **49/56**。 [IM CI 修复](../bugfix/BugFix-20261204-portable-im-oauth-ci.md) · [迁移测试](../../scripts/migrate/expand-only.test.mjs) · [F8 任务清单](../../openspec/changes/f8-console-foundation/tasks.md)
