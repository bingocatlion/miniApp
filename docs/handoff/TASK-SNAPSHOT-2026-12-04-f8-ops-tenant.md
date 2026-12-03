# F8 9.2 运营台租户切换

## 功能

运营台根据 `admin.tenants.list` 权限展示顶栏切换器。选项来自真实的分页租户目录，只展示活动租户。选择后，本次会话的 SDK 写入 `X-Tenant-Id`，并重建视图及 KeepAlive 缓存。刷新先核对保存的账号和活动租户，再恢复引用和安装菜单。选择「全部租户」或退出会清除本地选择。

服务端在现有 Casbin 权限下以 `mp_ops_readonly` 读取目录，排除 system tenant。租户头支持公开 `mp_tnt_…` 引用和兼容 UUID，按实际租户状态校验。SDK 的重试沿用请求开始时的租户引用。 [运行流程](../detailed-design/frontend/consoles.md#4-认证-store-改动) · [请求头合同](../detailed-design/_conventions/api-conventions.md#6-头部)

## 验收

- 在本地 Chromium 中覆盖授权账号登录、两个租户切换、原页面卸载、刷新前恢复租户头、手动清除和回到未选中状态，以及没有目录权限时隐藏入口。 [浏览器用例](../../web/e2e/ops-tenant.mjs)
- 在隔离的 PostgreSQL 和 Redis 中启动正式 API 二进制，通过运营账号登录和 MFA 登记读取活动目录，验证公开引用、无效引用和停用状态。 [服务端用例](../../crates/mp-server/tests/console_runtime_postgres_contract_test.rs)
- SDK 回归通过限流后切换验证请求顺序 A、A、B。 [缺陷记录](../bugfix/BugFix-20261204-ops-tenant-retry-scope.md)

前端单测 166 项、Console SDK 单测 208 项、服务端真实运行时和租户隔离合同 13 项通过。运营台生产构建、类型检查、Lint、生成物一致性和 OpenSpec 严格检查通过。

本地复测命令为 `node web/e2e/ops-tenant.mjs`。先安装根工作区与 Web 工作区依赖，提供本机 Chrome。

## 后续

下一阶段 F8 9.3 交付构建契约版本和过旧提示。
