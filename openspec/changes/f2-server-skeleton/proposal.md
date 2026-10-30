# Proposal

## Why

服务端基座要直接继承 agent-code-platform `crates/backend` 已验证的实现（actix-web + diesel + PostgreSQL + Casbin + 租户中间件），而不是重写。基座阶段必须一次把复制、改名、feature 门控、全量 DDL、RLS 和可靠处理框架做稳，后续 MVP 只在其上加业务模块。

## What Changes

- 整体复制 `crates/backend`（约 32.5 万行）为 `mp-server`，按 `docs/detailed-design/migration/backend-copy-plan.md` 逐文件处置：保留、修改、feature 门控（`im`、`scylla-backend` 等；服务端 P2P 按 ADR-0001 归入 `im`）、删除（assistant、contacts、feed、matchmaking 等）；`ab_` → `mp_` 改名规则。
- 中间件链按 `_conventions/api-conventions.md` §1：执行顺序 Auth → TenantIsolation → Casbin；七个面的路径前缀；统一信封、错误码词典（含 3404、3419、1206、9000 段保留）、i18n（zh-CN / en-US / ja-JP）。
- 数据库：`mp-migrate`（复制 `tools/ab-migrate` 与 `crates/infra/migrations`）；按 `db/schema.md` 一次建全 0000–0014 全部 schema 与 `ab_im` 条件迁移；`roles.sql`、`rls.sql`（不用 FORCE）、`rls-exempt.json` 校验。
- 可靠处理框架：`idempotency_key`、`worker_lease` 租约互斥、outbox 通用 worker、`async_job`、限流（IP / 租户 / 令牌三级）、分区维护 worker。
- 健康检查、配置分层、观测（复制 `crates/infra/observability` 的日志分级与脱敏）、优雅停机。
- 移植上游非 IM 测试并全绿；每条查询带租户谓词由 diesel Instrumentation 断言。

泳道与工期：BE2 负责测试盘点、整体复制、改名与编译矩阵、上游测试移植（第 1–3 周）；BE1 负责信封与七个面、DDL 与 RLS、可靠处理框架（第 3–10 周）。闸口 G2（第 6 周：默认 feature 全绿、RLS 必拒、全量 DDL）。

不在范围：业务模块逻辑（MVP1 起）；IM 运行态（f5）；身份底层件（f3）。

## Capabilities

### New Capabilities
- `platform/http-surface`：七个 API 面的路径、中间件顺序、响应信封、错误码、分页、幂等、语言协商、版本兼容规则。
- `platform/tenant-isolation`：请求层、事务层（TenantTx）、RLS、Casbin 域四层租户隔离及 system tenant 行为。
- `platform/schema-migrations`：迁移执行顺序、哈希锁、expand-only、RLS 豁免清单校验、条件迁移。
- `platform/reliable-processing`：幂等键、worker 租约、outbox 投递、异步任务、分级限流的行为保证。

### Modified Capabilities

（无）

## Impact

- 代码：新 `crates/mp-server`、`crates/infra/*`、`tools/mp-migrate`、`db/`。
- 依赖：PostgreSQL 17、Redis 7（F 起必选，IM 集群依赖）。
- 对应 F 退出标准第 1–3 条。依赖 f1 的 CI 与生成器。
