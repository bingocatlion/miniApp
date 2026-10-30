---
status: accepted
date: 2026-10-30
contracts: [db/schema.md, db/rls-exempt.json]
changes: [f2-server-skeleton, f4-platform-adapters]
---
# ADR-0002 分区表主键、RLS 覆盖缺口、沿用表清单

- 状态：已接受（2026-10-30）
- 来源：OpenSpec `f2-server-skeleton` 的 specs / design 编写中发现的契约冲突

## 背景

1. `db/schema.md` §13 让 `access_token`、`device_session`、`audit_log`、`webhook_delivery`、`release_event`、`analytics_outbox` 按 `created_at` 分区，但它们的主键或唯一约束不含 `created_at`。PostgreSQL 要求分区表上的主键与唯一约束包含分区键，原 DDL 无法建立。
2. `tenants`、`mp_identity.host_app_key`、`mp_developer.member_invite` 没有 `tenant_id NOT NULL`，也不在父表策略或 `rls-exempt.json` 中，`mp-migrate check` 会失败。
3. 整体复制的 backend 代码使用的 `auth_session_outbox`、`admin_logs`、`documents`、`audit_logs` 不在 `db/schema.md` §0 中。

## 决定

1. 分区表主键与唯一约束都加入 `created_at`，另建按业务键查询的普通索引：
   - `access_token`、`device_session`：主键 `(token_hash, created_at)`，加索引 `(token_hash)`。token 为 32 字节随机数，全局唯一由随机性保证，不依赖约束。
   - `audit_log`、`release_event`：主键 `(id, created_at)`。
   - `webhook_delivery`：唯一约束改为 `(event_id, created_at)`；入队时由业务层按 `event_id` 先查再插（同一事务），保证跨分区不重复。
   - `analytics_outbox`：去重唯一索引改为 `(dedup_key, created_at)`；跨月的重复事件由分析后端按 `event_id` 去重（ClickHouse `ReplacingMergeTree` 版本列、DuckDB 主键）。
2. RLS 覆盖：`tenants` 采用自身策略 `id = current_setting('ab.tenant_id')::uuid`，system tenant 全读；`host_app_key` 走父表 `host_app`；`member_invite` 走父表 `developer_org`。三者写入 `rls-exempt.json` 的 `parent_policy`。
3. 沿用表：
   - `auth_session_outbox`：归 0001 沿用基础表（核心认证刷新会话使用），按 `tenant_id` 正常 RLS。
   - `admin_logs`、`documents`：仅 IM 聊天代码使用，归 0100+ `im` 条件迁移组。
   - `audit_logs`：不建；上游 `audit/db_audit.rs` 的数据库后端改写到 `mp_audit.audit_log`，与 `admin_impl/admin_operations.rs` 一起在 `backend-copy-plan.md` 中标为“修改”。
   - `tenant_app_mappings` 是仓储 trait 名，对应 `ab_im.tenant_app_id_mappings`，不是独立表。

## 被否决的方案

- 取消上述表的分区：`access_token` 每周约 2e8 行，不分区无法按天清理。
- 用触发器维护跨分区唯一：写放大且难以测试。

## 影响的契约

`db/schema.md` §0、§10、§11、§13；`db/rls-exempt.json`；`migration/backend-copy-plan.md`。

## 影响的 change

`f2-server-skeleton`：任务 6.1 改为“按 ADR-0002 落 DDL”。`f4-platform-adapters`：分析后端按 `event_id` 去重。
