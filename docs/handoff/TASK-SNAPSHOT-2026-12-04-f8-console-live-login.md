# F8 11.1 三面控制台真实登录验收

`seed console-demo` 在同一示例租户与开发组织中安装七个账号。原有三个回执字段继续可用，新增四项分别对应开发者 Viewer、租户 Owner、租户 Auditor 和运营 Auditor。命令依然只允许在 development 运行，在同一事务中写入账号、成员关系和菜单，并在重跑时校验现有数据。 [播种实现](../../crates/mp-server/src/cli/seed/console.rs)

| 管理面 | 高权限账号 | 低权限账号 | 保留的兼容账号 |
| --- | --- | --- | --- |
| 开发者 | DeveloperOwner | DeveloperViewer | 由 DeveloperOwner 复用原账号 |
| 租户 | TenantOwner | TenantAuditor | TenantReviewer |
| 运营 | PlatformAdmin | PlatformAuditor | 由 PlatformAdmin 复用原账号 |

验收用例在本机运行 Chrome、Vite 和 `mp-server`。本次测试用的 PostgreSQL 17 与 Redis 由独立 Docker 容器提供，API 使用受限数据库登录。Chromium 把示例租户域名解析到回环，在 HTTPS 入口加载品牌与控制台，测试浏览器仅信任本次生成的证书。 [运行步骤](../detailed-design/frontend/consoles.md#133-测试)

用例核对真实密码请求、受限会话菜单拒绝、首次 MFA 验证、授权菜单、服务端资料和已认证 WASM 会话。开发者的 Owner、Viewer 根据 `orgs[].my_role` 判定，租户与运营的资料按平台实授按钮码检查。 [浏览器用例](../../web/e2e/console-live-login.mjs)

PostgreSQL 运行时契约 11 项通过，包含播种回执、并发重跑、非 development 拒绝、跨面认证和菜单冲突回滚。模拟网关的三面权限浏览器回归也通过。开发记录保留了缺少新种子字段时的实际失败，以及租户域名、HTTPS 和中文 MFA 表单的排查。 [运行时契约](../../crates/mp-server/tests/console_runtime_postgres_contract_test.rs) · [排查记录](../bugfix/BugFix-20261204-console-live-tenant-origin.md)

最终真实浏览器整套用例 3/3 通过，耗时约 86 秒。七个账号都取得非空菜单，四个必须启用 MFA 的账号完成首次验证，三个低权限账号直接登录。F8 进度为 **40/56**，下一阶段 11.2 覆盖登录后的按钮显隐、主动退出及已有验证器的 TOTP 挑战。F3 3.6 的本地联调已验收，交付分支尚无 PR 可承载记录。 [F8 任务](../../openspec/changes/f8-console-foundation/tasks.md) · [F3 任务](../../openspec/changes/f3-identity-base/tasks.md)
