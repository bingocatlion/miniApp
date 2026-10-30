# Owl 详细设计（DD）

> 品牌名 Owl（ADR-0008）；技术工作名与标识沿用 `mp-platform` / `mp-`。

> 版本 v0.1 · 2026-10-29 · 对应架构与产品文档 v0.5（`docs/mp-platform-架构与产品文档.html`）
> 状态：详细设计草案，可用于研发排期与任务拆分；尚未进入实现。

## 文档权威顺序

1. `_conventions/`：横切约定（API、错误码、ID、时间、配置、feature）。任何文档与其冲突，以 `_conventions/` 为准。
2. `db/schema.md` + `db/state-machines.md`：数据与状态权威。
3. `api/catalog.md`：接口清单单源。SDK、前端、测试都从它派生，不得手写不在清单中的接口。
4. `services/`、`sequences/`：服务端模块与流程。
5. `sdk/`、`frontend/`：客户端与控制台。
6. `security/`、`ops/`、`nfr/`、`testing/`、`migration/`：非功能与工程。
7. `product/`：用户故事与验收标准，按模块引用上述文档。

## 阅读顺序（新研发）

1. `01-review-and-readiness.md`：架构文档审查结论、已冻结的决策、本 DD 的假设。
2. `_conventions/api-conventions.md`、`_conventions/error-codes.md`。
3. `db/schema.md`、`db/state-machines.md`。
4. 所负责模块的 `services/<module>.md` 与相关 `sequences/`。
5. `testing/strategy.md` 中本模块的验收用例。

## 命名

- crate 前缀 `mp-`，PG schema 前缀 `mp_`，DB 角色前缀 `mp_`，对外 ref 前缀 `mp_app_` / `mp_ver_` / `mp_rel_` / `mp_tnt_` / `mp_org_` / `mp_usr_`。
- 来源标注：`[搬: <agent-code-platform 路径>]` 表示直接迁移；`[参: <路径>]` 表示参考设计；`[新]` 表示新写。

## 目录

| 目录 | 文件 | 内容 |
|---|---|---|
| 根 | `01-review-and-readiness.md` | 审查结论、决策冻结、假设、缺口补齐位置 |
| `_conventions/` | `api-conventions.md`、`error-codes.md`、`ids-time-config.md` | 横切约定 |
| `db/` | `schema.md`、`state-machines.md` | 全部 DDL、索引、RLS、状态机 |
| `api/` | `catalog.md` | 七个面的接口清单与载荷 |
| `services/` | `mp-server.md`、`mp-identity.md`、`mp-saas.md`、`mp-developer.md`、`mp-miniapp.md`、`mp-review.md`、`mp-release.md`、`mp-dist.md`、`mp-auth.md`、`mp-search.md`、`mp-analytics.md`、`mp-notify.md`、`mp-im.md` | 模块职责、结构体、算法、事务、outbox、测试点 |
| `sequences/` | `core-flows.md` | 主流程与失败路径时序 |
| `sdk/` | `mp-sdk-core.md`、`ext-bridge-protocol.md`、`miniapp-js-api.md`、`console-sdk.md`、`bindings.md` | SDK 内核、桥协议、JS API、控制台 SDK、绑定 |
| `frontend/` | `consoles.md` | 三个控制台路由、页面、权限码、状态 |
| `security/` | `threat-model.md`、`authn-authz.md` | 威胁模型、鉴权矩阵、密钥 |
| `ops/` | `deployment.md`、`observability.md`、`cicd-and-migrations.md` | 部署、观测、CI、迁移、备份 |
| `nfr/` | `slo-capacity-limits.md` | SLO、容量、限制、保留期 |
| `testing/` | `strategy.md` | 分层策略、契约测试清单、阶段验收 |
| `migration/` | `backend-copy-plan.md`、`sdk-fork-plan.md` | 逐文件搬迁清单 |
| `product/` | `user-stories.md` | 按模块的用户故事与验收标准 |
