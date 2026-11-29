---
status: accepted
date: 2026-10-30
contracts: [db/schema.md, db/rls-exempt.json, migration/backend-copy-plan.md]
changes: [f2-server-skeleton, f5-im-p2p-runtime]
---
# ADR-0007 IM 迁移集改为 ab_im 基线，核心表不迁入 ab_im

- 状态：已接受（2026-10-30）
- 来源：OpenSpec `f2-server-skeleton` 任务 6.7 执行中发现的冲突；用户决定“写 ADR-0007 并在 f2 完成”

## 背景

1. 任务 6.7 原文要求把上游 `ab_im` 迁移“不改内容”搬到 `db/migrations/im/0100+`。这些迁移（上游 `2026-10-27-100000 … 100013`、`2026-10-29-100014`）不能接在 core 集 0000–0014 之后执行：
   - `100001_ab_im_schema` 把 47 张 public 表 `SET SCHEMA ab_im`，其中 44 张由上游约 23 个更早的迁移建立（chat_channel_core、protocol_messages、updates_tables、four_layer_fields、authorization_policy*、device_token*、dialogs、p2p_* 等），core 集里没有这些表；
   - 它还依赖 `public.refresh_authorization_policy_expiry()`。
2. 同一迁移把 `users`、`auth_refresh_sessions`、`auth_session_outbox` 移进 `ab_im`。这三张是 0001 沿用的核心表，违反 ADR-0002。
3. ADR-0002 把 `admin_logs`、`documents` 归入 im 组，但没有任何 im 迁移建这两张表。
4. 上游把审核表 `moderation_keywords`、`moderation_reports`、`moderation_report_outbox` 留在 public。它们只被 IM 代码使用（`backend-copy-plan.md` §2.3、§2.4 标为 gate im）。

## 决定

1. **一个基线迁移。** `db/migrations/im` 只放一个迁移 `2026-10-30-000100_0100_ab_im_baseline`，带 down.sql。原来 15 个逐字拷贝的目录删除；它们未发布，锁文件中的条目同步删除。
   - 采用方案 a：基线 = 上游全链执行后的 IM 最终状态，把上游 100001–100014 折叠进去。
   - 不采用方案 b（基线 = 上游 100001 之前的状态 + 改写后的 100001 + 原样的 100002–100014）。方案 b 一样要从上游导出基线，还要改写 100001（去掉核心表和 p2p 表）、100002 与 100005（p2p 列和约束）、100013（角色）；“原样”已经不成立，而且 100008 不可逆。
   - 方案 a 只有一个文件，可逆，并能用 `pg_dump` 与上游结果逐行对比。
2. **基线的生成与内容。** 在一次性 PG17（`scripts/migrate/test-env.sh`）上按顺序执行上游全链，再对 `ab_im` 做 `pg_dump --schema-only`。导出前做以下处理：
   - 核心表不属于 IM 集，也不移动。`users`、`auth_refresh_sessions`、`auth_session_outbox` 留在 public（0001）。`ab_im.documents.creator_id` 引用 `public.users(id)`（bigint），`file_id` 引用 `public.files(id)`（uuid）。
   - 上游会在 `auth_refresh_sessions` 上装触发器 `authorization_policy_expiry_after_session_write`（该表随 100001 迁入 ab_im）。基线不把它装到核心表上，只保留函数 `ab_im.refresh_authorization_policy_expiry()`。原因：装上后，核心登录每次写会话都会跨 schema 写 `ab_im` 并受其 RLS 约束。
   - `p2p_peers`、`p2p_mailbox_items` 不建，由 f5 任务 7.1 的 `ab_im_p2p` 重建（ADR-0001）。`p2p_call_states` 上游已在 `ab_im` 且带租户触发器，保留。
   - 上游留在 public 的 IM 表移入 `ab_im`：
     - `documents`，连同类型 `document_type` 与函数 `update_documents_updated_at()`；
     - `admin_logs`（ADR-0002）；
     - `moderation_keywords`、`moderation_reports`、`moderation_report_outbox`。
   - 以下表不建：
     - `backend-copy-plan.md` §2 标为 delete 的社交与计费表：`feed_*`、`admin_feed_*`、`admin_bot_accounts`、`matchmaking`、`matchmaking_templates`、`billing_quotas`；
     - 上游 `audit_logs`（ADR-0002）。
   - 不建 `ab_platform` schema。`uuid_v7`、`sha256`、`environment` 改为引用 `mp_platform` 中定义相同的对象（0000）。`guard_transition`、`guard_monotonic`、`forbid_update`、`guard_cursor_monotonic` 放进 `ab_im`。
   - 不修改数据库级 `search_path`（上游 100001 修改过）。修改后新会话会先解析到 `ab_im`，diesel 会在 `ab_im` 里新建并读取 `__diesel_schema_migrations`，第二次 `up` 会从 0000 重跑；已实测复现。IM 代码使用的无前缀表名，改由 `ab_im_app`、`ab_im_worker` 的角色级默认 `search_path = ab_im, public` 解析（`db/roles.sql`）。
3. **RLS 与角色。**
   - 基线对 `ab_im` 中所有 `tenant_id uuid NOT NULL` 的表启用 RLS，并建 `p_tenant_isolation`（沿用上游 `ab_im_rls` 模板，GUC `ab.tenant_id`，未设租户时拒绝访问）。
   - `db/rls.sql` 的类 A 再补 `p_worker_all`（`ab_im_worker`）与 `p_ops_read`（`mp_ops_readonly`，取代上游的 `ab_ops_readonly`）。
   - `db/roles.sql` 在 `ab_im` 存在时建 `ab_im_app`、`ab_im_worker`、`ab_im_readonly`，授权矩阵沿用上游 100013；运维读者改为 `mp_ops_readonly`。
   - `ab_im` 中没有 `tenant_id` 的 21 张表（计数器、ID 分配器、去重、事件 outbox / inbox / 中继、`device_ids`、`device_records`、`randoms`、`admin_logs`、`documents`）上游就不启用 RLS。按原样登记为 `rls-exempt.json` 的 `exempt`（类 C），运行时行为不变。
4. **上游测试链（design Decision 1 的第一阶段）。**
   - `crates/mp-server/migrations` 按 `backend-copy-plan.md` §5 分为 `migrations/`（core）与 `migrations-im/`（im）。
   - 删除两个 p2p 迁移（ADR-0001）。为使 `rg -l 'p2p_'` 输出为空，链内 100001、100002、100005 的 p2p 语句与 100009 的 `p2p_call_states` 一并删除。
   - 跨组的迁移拆成 core 部分和同时间戳的 `_im` 部分。
   - 测试链在 F 结束后删除，不进 `migrations.lock.json`。
5. **任务 6.7 的验证。**
   - 默认构建 `mp-migrate up` 后不存在 `ab_im`，且 pending=0。
   - im 构建 `up --set core,im` 追加 0100 成功，`mp-migrate check` 对两种构建都通过。
   - `MP_MIGRATION_SET=core,im scripts/migrate/reversibility.sh` 通过。

## 被否决的方案

- 方案 b（见决定 1）。
- 逐字搬运，并在 core 集补建上游前置的 IM 表：会把 IM 表建进 core 集，违反 `db/schema.md` §0 的分组。
- 对 `ab_im` 中无租户列的表改用父表策略（经 `tenant_app_id_mappings`）：上游 IM 运行时会在不设租户 GUC 的情况下读写这些表（计数器、事件中继），这样做会改变 f5 要移植的运行时行为。如需收紧，由 f5 另立 ADR。

## 后果

- f5 的新迁移接在 0100 之后，使用 0101 及以后的编号：`ab_im_p2p`（任务 7.1）、`mp_im`（任务 3.1）。
- IM 授权策略到期投影由 IM worker 维护。F5 移除上游运行时 `ensure_schema`，并在领取到期批次前校正已经到期的核心会话范围。核心刷新会话无需安装 IM 触发器。 [运行态设计](../detailed-design/services/mp-im.md#postgresql-会话授权策略到期)
- 以 `ab_im_app` / `ab_im_worker` 以外的角色运行 IM 代码时，需要显式设置 `search_path`（f5）。
- 基线与上游最终状态的 `pg_dump` 对比只有以下差异，均为本 ADR 有意为之：
  - 去掉的表；
  - `documents.creator_id` 外键；
  - 审核表启用 RLS；
  - 策略名、角色与注释。
- 基线注释已去掉上游品牌词，`scripts/ci/brand-allowlist.json` 中针对 `db/migrations/im/**` 的两条例外随之删除。

## 影响的契约文件

- `docs/detailed-design/db/schema.md` §0：0100+ 行。
- `docs/detailed-design/db/rls-exempt.json`：`exempt` 增加 21 张 `ab_im.*` 表，`note` 补充说明。
- `docs/detailed-design/migration/backend-copy-plan.md` §5：`ab_platform_helpers` 行与 `ab_im_*` 行的处置说明。

## 影响的 change

- `f2-server-skeleton`：任务 6.7 改为“按 ADR-0007 由上游全链导出 `ab_im` 基线”，任务 2.6 按决定 4 执行。
- `f5-im-p2p-runtime`：任务 7.1 的 `ab_im_p2p` 与任务 3.1 的 `mp_im` 迁移编号从 0101 起；授权策略到期触发器见“后果”。
