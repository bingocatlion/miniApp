# 数据库详细设计（PostgreSQL 17）

> 权威：本文件。迁移工具 diesel_migrations，经 `mp-migrate up` 执行 [搬: `tools/ab-migrate`、`crates/infra/migrations`]。每域一个 schema、一个单写角色 `mp_<d>_app`、一个只读角色 `mp_<d>_readonly`、worker 角色 `mp_<d>_worker` [搬: `db/roles.sql`]。所有含 `tenant_id` 的表自动进入 RLS [搬: `db/rls.sql`]。
> 省略每表的 `created_at timestamptz NOT NULL DEFAULT now()`、`updated_at`（触发器 `mp_platform.touch_updated_at()`）。只追加表无 `updated_at`。

## 0. 迁移目录

| 序号 | 目录 | 内容 |
|---|---|---|
| 0000 | `mp_platform` | `uuid_v7()`、`sha256` DOMAIN、`environment` DOMAIN（`sandbox \| production`）、`touch_updated_at()`、`idempotency_key`、`platform_settings` [搬: `0000_platform`] |
| 0001 | 沿用 backend 基础表 | `tenants`、`users`、`routers`(menus)、`casbin_rule`、`files`、`auth_refresh_sessions`、`auth_session_outbox` [搬: `crates/backend/migrations/2024-12-23-*`、`2026-07-14-000026`]，加列见 §1；上游 `audit_logs` 不建，数据库审计写 `mp_audit.audit_log`（ADR-0002） |
| 0002 | `mp_saas` | 套餐、租户设置、申请、域名、i18n 覆盖 |
| 0003 | `mp_identity` | `host_app`、`host_app_key` |
| 0004 | `mp_developer` | 组织、成员、邀请 |
| 0005 | `mp_miniapp` | 小程序、i18n、版本、包、扫描报告、能力声明 |
| 0006 | `mp_review` | 审核单、裁决、模板 |
| 0007 | `mp_release` | 发布槽、发布记录、宿主绑定、version_code 序列 |
| 0008 | `mp_dist` | 宿主会话、登录 code（兼容）、事件入箱 |
| 0009 | `mp_auth` | 用户、openid、同意、OAuth 客户端、授权码、token、刷新族、设备密钥、MFA、限流、scope 目录 |
| 0010 | `mp_search` | outbox、索引状态 |
| 0011 | `mp_analytics` | outbox、后端状态、聚合快照 |
| 0012 | `mp_audit` | 审计、审批 |
| 0013 | `mp_notify` | webhook 端点、投递、邮件队列 |
| 0014 | `mp_file` | 文件配额、文件归属扩展 |
| 0067 | `mp_identity` | 控制台会话与刷新摘要，按租户启用 RLS，通过摘要和预期面的限定函数定位单个会话 |
| 0068 | `mp_identity` | 控制台登录定位函数按预期面、账号名和域名返回唯一的租户及账号 ID，口令散列在租户事务内读取 |
| 0069 | `mp_identity` | 控制台限定函数访问 `mp_auth.sign_in_throttle` 中的控制台主体 |
| 0076 | `mp_identity` | 控制台账号禁用或软删除时，在账号事务内撤销该账号的会话，并补齐存量禁用账号的撤销记录 |
| 0077 | `mp_identity` | 旧账号按精确 ID 或唯一用户名解析归属，旧用户名变更查询全局冲突时限定目标账号租户 |
| 0078 | `mp_identity` | 旧刷新会话按精确哈希、唯一前缀或账号解析租户，后续在目标租户事务中操作 |
| 0079 | `mp_identity` | 旧授权会话 outbox 精确定位租户，平台 worker 按到期时间和租约有界认领任务 |
| 0080 | `public` | `0001b_casbin_domain_uuid` 在完成基础表和身份迁移后将旧策略的域名改写为租户 UUID |
| 0081 | `public`、`mp_identity` | 旧账号角色绑定改为 `u:{id}`，记录原主体供回滚，并提供策略初始化所用的租户 UUID 分页入口 |
| 0082 | `mp_identity` | 在租户事务中读取账号资料、活跃开发者组织成员关系和租户 i18n 覆盖摘要 |
| 0083 | `mp_identity` | Casbin 策略修订号与规则写入同事务提交，覆盖更新和删除 |
| 0100+ | `ab_im`（feature `im`） | `0100_ab_im_baseline`：上游 `2026-10-27-*_ab_im_*` 全链执行后的 IM 最终状态导出的基线，条件执行；核心表（`users`、`auth_refresh_sessions`、`auth_session_outbox`）留在 public、不迁入 `ab_im`，无租户列的 IM 表登记 `rls-exempt.json`（ADR-0007）；`admin_logs`、`documents`（仅 IM 聊天代码使用，ADR-0002）与审核表 `moderation_*` 随本组建在 `ab_im`；新增 `ab_im_p2p`：在 `ab_im` 下重建 `p2p_peers`、`p2p_mailbox_items`，加 `tenant_id uuid NOT NULL` 与 RLS（ADR-0001）；mp 新增的会话类型与客服路由表放 `mp_im`，DDL 见 `services/mp-im.md` |

`migrations.lock.json` 记录每个 `up.sql` 的 sha256，CI 校验 expand-only [搬]。

独立 Web IM 的新增 IM 0140 为共享普通群引入 `ab_im.group_create_requests`：主键 `(tenant_id, app_id, creator_id, operation_id)`，保存规范化标题、初始成员数组和原群 ID。操作 UUID 非零；标题 1–255 字符、成员 1–200 个正 i64；租户/应用外键连映射表，群复合外键连新增 `(tenant_id, app_id, id)` 唯一索引。回执与资料/成员 SEQ 同事务提交，未配置级联删除，软删除不丢弃重试身份。表自动进入现有租户 RLS 与 ab_im 角色授予流程，不另设 Web 专属数据库域。接口及重放授权策略见 `web/apps/im/docs/group-storage-api.md`；协议与浏览器接线仍在实施。

IM 0141 增加 `ab_im.group_member_requests`，主键为租户、应用、调用者和非零操作 UUID。成员操作回执保留动作、实际群和目标、首次执行是否改变名册与提交时的完整成员版本。0141 引用 0140 建立的群复合唯一键，回滚时先移除 0141。表接入既有租户 RLS 与授予流程。

IM 0142 在 `ab_im.group_member_period` 主键中增加 `interval_ordinal`，原有成员区间为 0，新增区间使用从 1 开始的数据库序列。按 `joined_pts DESC, interval_ordinal DESC` 查询最新区间。同一成员可以在同一消息位置多次离开和加入，既有部分唯一索引继续限制只能存在一个开放区间。迁移降级无法在旧主键下保存重复位置时会原子失败并保留历史。租户 RLS 与消息位置语义沿用原约束。

IM 0143 将 `ab_im.group_member_requests.operation_kind` 扩展至 `invite` 和 `remove`。动作、群与目标必须与原请求相同。移除回执与成员区间、名册版本及各账户状态一起提交。存在移除回执时，降级恢复邀请专用约束会失败，已提交回执仍可使用。

IM 0144 增加 `promote` 和 `demote`。角色回执与角色掩码、新名册版本以及成员账户状态一起提交。存在角色回执时，降级会因约束校验失败而回滚，回执和新版约束继续可用。

IM 0145 为 `ab_im.im_conversations` 增加普通群分支。规范 ID 为 `chat:<id>`，由 `(tenant_id, app_id, chat_id)` 外键绑定群资料。普通群 PLAIN 会话的两个私聊参与者字段为 0。私聊沿用 `dm:<lo>:<hi>` 和原参与者约束，`chat_id` 为空。普通群的 `ab_im.im_messages.group_pts` 为群内唯一正整数；私聊该列为空。既有私聊行原样保留。存在群会话时，降级先校验原 DM 约束并回滚，避免丢失群位置。 [受限角色合同](../../../scripts/migrate/fixtures/group-envelope-conversations.sql)

IM 0146 新增 `ab_im.im_attachment_objects`，登记租户、宿主、上传者、目标会话、大小、MIME 类型、名称及确认摘要。PLAIN 消息的可选 `attachment_id` 通过复合外键与对象的同一范围相连。按暂存期限扫描未提交对象时，须检查是否仍有消息引用。迁移回滚会拒绝删除含对象的附件目录。 [迁移定义](../../../db/migrations/im/2026-12-03-000146_0146_im_plain_attachments/up.sql)

IM 0147 在对象写入前记录 `expected_sha256`。确认摘要必须与待写摘要一致，存在仍待确认的上传时拒绝回滚。已经确认的对象保留原确认摘要和消息外键。 [上传意图迁移](../../../db/migrations/im/2026-12-03-000147_0147_im_attachment_upload_intent/up.sql)

IM 0148 增加按租户和宿主唯一的 `upload_request_id`。存量代理上传回填为原对象 UUID，新上传独立生成对象 UUID。按租户、宿主及过期时间建立代理暂存的部分索引。存在使用独立上传键的对象时拒绝回滚，以保护已返回的上传回执。 [附件回收迁移](../../../db/migrations/im/2026-12-03-000148_0148_im_attachment_expiry/up.sql)

IM 0149 在附件目录保存分片上传句柄、取消状态和可选 MD5。`ab_im.im_attachment_parts` 以租户、宿主、对象和分片序号为键，保存分片长度、SHA-256 和待确认字节。确认后仅保留分片回执，取消时删除分片。附件目录删除时级联删除相关分片。 [附件分片迁移](../../../db/migrations/im/2026-12-03-000149_0149_im_attachment_multipart/up.sql)

IM 0150 在附件目录登记独立直传模式、可选 MD5 及暂存回收标记。直传对象沿用现有上传键与预期摘要，待回收记录按租户、宿主和过期时间索引。存在直传对象时保护迁移回滚。 [附件直传迁移](../../../db/migrations/im/2026-12-04-000150_0150_im_attachment_direct_upload/up.sql)

IM 0154 在 `ab_im.im_messages` 保存独立的 `reaction_as_of_conv_seq`。旧消息默认为 0，最后一项回应被移除后仍保存本次变更位置。`ab_im.im_message_reactions` 以租户、应用、会话、原消息位置、表情和账号为主键，通过复合外键绑定原消息。撤回在同一事务清除回应和版本，表接入既有 `ab_im` 角色及租户 RLS。 [回应迁移](../../../db/migrations/im/2026-12-04-000154_0154_im_plain_reactions/up.sql)

IM 0155 增加 `ab_im.web_push_subscriptions`，以租户、应用、账号和设备为主键。密文绑定精确的 Auth 设备会话和订阅版本。停用后将密文字段置空，保留版本用于拒绝原启用请求的重放。`ab_im_app` 在租户事务内更新与读取，投递候选通过现有 Wire2 设备权限函数检查。 [订阅迁移](../../../db/migrations/im/2026-12-04-000155_0155_im_web_push_subscriptions/up.sql)

IM 0156 增加 `mp_im.read_web_push_browser`。该函数按现有 Device 凭据摘要查询 Web 设备会话，复核租户、应用、账号和设备映射，返回调用设备的订阅版本和状态。仅向 `ab_im_app` 授予执行权限，函数的返回字段不含令牌摘要、端点或密文。 [浏览器授权迁移](../../../db/migrations/im/2026-12-04-000156_0156_im_web_push_browser_authority/up.sql)

IM 0157 增加 `mp_im.can_transfer_web_push_session`。同一 Web 设备重新登录时，`ab_im.bind_web_push_subscription` 在冲突写入中复核原版本和新旧 Auth 会话的签发顺序。原版本匹配且当前授权有效的较新会话可转移绑定，按新会话及版本写入密文。 [浏览器复登迁移](../../../db/migrations/im/2026-12-04-000157_0157_im_web_push_reopen/up.sql)

IM 0158 在 `ab_im.im_attachment_objects` 增加 `direct_multipart`、`direct_multipart_stage_reclaimed` 和存储服务的 `s3_multipart_upload_id`。分片直传与单对象直传各自保留暂存回收标记，应用使用目录中的 UUID 作为上传句柄。S3 上传 ID 由网关持有，与授权目录行和暂存键绑定。 [分片直传迁移](../../../db/migrations/im/2026-12-04-000158_0158_im_attachment_direct_multipart/up.sql)

## 1. 沿用表的改动

```sql
ALTER TABLE tenants ADD COLUMN state text NOT NULL DEFAULT 'active' CHECK (state IN ('pending','active','suspended','tombstoned')),
  ADD COLUMN tenant_key_enc bytea,  -- 每租户 32 字节密钥，KMS 信封加密；用于 device_hash、openid、unionid 的 HMAC，永不轮换（轮换会改变 openid）
  ADD COLUMN plan_id uuid, ADD COLUMN default_locale text NOT NULL DEFAULT 'zh-CN',
  ADD COLUMN locales text[] NOT NULL DEFAULT '{zh-CN}', ADD COLUMN revision bigint NOT NULL DEFAULT 1,
  ADD COLUMN tenant_ref text UNIQUE;            -- mp_tnt_…
ALTER TABLE users ADD COLUMN public_id uuid NOT NULL DEFAULT mp_platform.uuid_v7() UNIQUE,
  ADD COLUMN locale text, ADD COLUMN mfa_enabled boolean NOT NULL DEFAULT false, ADD COLUMN mfa_recovery_hashes text[] NOT NULL DEFAULT '{}', ADD COLUMN mfa_secret_enc bytea,
  ADD COLUMN mfa_last_step bigint,
  ADD COLUMN account_kind text NOT NULL DEFAULT 'developer'
    CHECK (account_kind IN ('developer','tenant_staff','operator'));
ALTER TABLE files ADD COLUMN app_id uuid, ADD COLUMN owner_user_id uuid, ADD COLUMN scope text NOT NULL DEFAULT 'platform'
    CHECK (scope IN ('platform','package','miniapp_user','sticker','export'));
CREATE INDEX ix_files_app_owner ON files(tenant_id, app_id, owner_user_id);
ALTER TABLE routers ADD COLUMN surface text NOT NULL DEFAULT 'admin' CHECK (surface IN ('dev','tenant','admin'));   -- 菜单按面区分
```

Casbin 域使用租户 UUID 字符串。迁移 `0001b_casbin_domain_uuid` 改写 `p` 和域名、角色名称元数据使用的 `v1`，以及 `g`、`g2` 使用的 `v2`。平台通配域 `*` 保留。迁移报告无法解析或有歧义的记录并回滚。反向迁移根据租户当前的 `domain` 恢复对应字段。

`users` 承载三类控制台账号；终端用户在 `mp_auth.mp_user`，不混用。

## 2. mp_platform

```sql
CREATE TABLE mp_platform.idempotency_key (
  tenant_id uuid NOT NULL, surface text NOT NULL, principal text NOT NULL, request_id uuid NOT NULL,
  request_hash mp_platform.sha256 NOT NULL, status_code int NOT NULL, response jsonb NOT NULL,
  expires_at timestamptz NOT NULL, created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (tenant_id, surface, principal, request_id));
CREATE INDEX ix_idem_expires ON mp_platform.idempotency_key(expires_at);
CREATE TABLE mp_platform.platform_settings (key text PRIMARY KEY, value jsonb NOT NULL, revision bigint NOT NULL DEFAULT 1, updated_by uuid);
CREATE TABLE mp_platform.audit_partition_archive (
  partition_name text PRIMARY KEY, archive_key text NOT NULL, exported_at timestamptz NOT NULL DEFAULT now());
-- keys: locales, min_sdk_version, default_plan_id, scope_catalog_revision, manifest_schema_version, categories, file_content_types, review_sla_hours,
--       allow_review_relax, i18n_keys, i18n.messages, im_blocklist, announcements, kill.*（紧急开关）
CREATE TABLE mp_platform.worker_lease (name text PRIMARY KEY, holder text NOT NULL, expires_at timestamptz NOT NULL, fencing bigint NOT NULL DEFAULT 0);  -- outbox worker 互斥
```

## 3. mp_saas

```sql
CREATE TABLE mp_saas.tenant_plan (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), name text NOT NULL UNIQUE, is_default boolean NOT NULL DEFAULT false,
  max_host_apps int, max_orgs int, max_seats int, max_miniapps int,
  max_main_pkg_mb int NOT NULL DEFAULT 4, max_total_pkg_mb int NOT NULL DEFAULT 20, storage_quota_gb int NOT NULL DEFAULT 10,
  review_mode text NOT NULL DEFAULT 'tenant_then_platform' CHECK (review_mode IN ('platform_only','tenant_then_platform','tenant_only')),
  platform_sample_ratio int NOT NULL DEFAULT 20 CHECK (platform_sample_ratio BETWEEN 0 AND 100),
  search_tier text NOT NULL DEFAULT 'keyword' CHECK (search_tier IN ('none','keyword','multilingual','vector')),
  analytics_retention_days int NOT NULL DEFAULT 90, custom_domain boolean NOT NULL DEFAULT false, branding boolean NOT NULL DEFAULT false,
  max_locales int NOT NULL DEFAULT 1, file_quota_gb int NOT NULL DEFAULT 1, max_file_mb int NOT NULL DEFAULT 50,
  im_tier text NOT NULL DEFAULT 'none' CHECK (im_tier IN ('none','support','group')), max_messages_month bigint,
  auth_tier text NOT NULL DEFAULT 'basic' CHECK (auth_tier IN ('basic','standard','enterprise')), max_media_jobs_month int,
  rate_limit_rpm int NOT NULL DEFAULT 600, audit_retention_days int NOT NULL DEFAULT 365, max_devices_per_user int NOT NULL DEFAULT 10,
  revision bigint NOT NULL DEFAULT 1);
CREATE TABLE mp_saas.tenant_settings (
  tenant_id uuid PRIMARY KEY REFERENCES tenants(id),
  review_mode_override text CHECK (review_mode_override IN ('platform_only','tenant_then_platform','tenant_only')),
  branding jsonb NOT NULL DEFAULT '{}', -- {logo_file_id, primary_color, app_name}
  auth_policy jsonb NOT NULL DEFAULT '{}', -- {disabled_scopes[], force_mfa_roles[], user_source: 'host'|'native'}
  notify_channels jsonb NOT NULL DEFAULT '{}', revision bigint NOT NULL DEFAULT 1);
CREATE TABLE mp_saas.tenant_domain (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES tenants(id),
  kind text NOT NULL CHECK (kind IN ('console','auth_issuer')), domain text NOT NULL UNIQUE,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','verified','active','disabled')),
  verify_token text NOT NULL, verified_at timestamptz, cert_ref text);
CREATE TABLE mp_saas.tenant_application (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), company text NOT NULL, contact_name text NOT NULL, contact_email text NOT NULL,
  contact_phone text, plan_id uuid REFERENCES mp_saas.tenant_plan(id), note text,
  state text NOT NULL DEFAULT 'submitted' CHECK (state IN ('submitted','approved','rejected')), decided_by uuid, decided_at timestamptz, tenant_id uuid);
CREATE TABLE mp_saas.tenant_i18n_override (tenant_id uuid NOT NULL, locale text NOT NULL, key text NOT NULL, value text NOT NULL, PRIMARY KEY (tenant_id, locale, key));
CREATE TABLE mp_saas.featured_slot (tenant_id uuid NOT NULL REFERENCES tenants(id), slot text NOT NULL, host_app_id uuid, items jsonb NOT NULL DEFAULT '[]', revision bigint NOT NULL DEFAULT 1, PRIMARY KEY (tenant_id, slot));
CREATE TABLE mp_saas.quota_usage (tenant_id uuid NOT NULL, quota text NOT NULL, used bigint NOT NULL DEFAULT 0, period date, PRIMARY KEY (tenant_id, quota, period));
```

## 4. mp_identity

```sql
CREATE TABLE mp_identity.host_app (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES tenants(id),
  host_ref text NOT NULL UNIQUE, name text NOT NULL, platforms text[] NOT NULL, -- android,ios,harmony,web
  bundle_ids jsonb NOT NULL DEFAULT '{}', -- {android: pkg, ios: bundleId, harmony: bundleName}
  user_source text NOT NULL DEFAULT 'host' CHECK (user_source IN ('host','native')),
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','suspended','tombstoned')), revision bigint NOT NULL DEFAULT 1,
  UNIQUE (tenant_id, name));
CREATE TABLE mp_identity.host_app_key (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), host_app_id uuid NOT NULL REFERENCES mp_identity.host_app(id),
  host_key text NOT NULL UNIQUE,            -- hk_ + 24 base32，明文可见
  secret_hash text NOT NULL,                -- argon2id，用于人工校验与轮换确认
  sign_key_enc bytea NOT NULL,             -- HKDF(secret) 派生的 HMAC 密钥，KMS 信封加密；验签时解密并进程内缓存 5 分钟
  environment mp_platform.environment NOT NULL DEFAULT 'production',
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','rotating','revoked')), expires_at timestamptz, last_used_at timestamptz);
CREATE TABLE mp_identity.host_app_admin (host_app_id uuid NOT NULL REFERENCES mp_identity.host_app(id), user_id bigint NOT NULL REFERENCES users(id), PRIMARY KEY (host_app_id, user_id));  -- TenantHostAdmin 的 App 范围
CREATE TABLE mp_identity.push_credential (host_app_id uuid NOT NULL, provider text NOT NULL CHECK (provider IN ('apns','fcm','harmony')), credential_enc bytea, revision bigint NOT NULL DEFAULT 1, PRIMARY KEY (host_app_id, provider));  -- feature im
CREATE INDEX ix_host_key_lookup ON mp_identity.host_app_key(host_key) WHERE state <> 'revoked';
```

轮换：新建 key 为 `active`，旧 key 置 `rotating`（宽限 7 天仍可用），到期自动 `revoked`。

迁移 0053 允许推送凭据的密文为空。删除时清空密文并推进 `revision`，保留版本以区分同一宿主和通道的重配；读取可投递凭据时筛选 `credential_enc IS NOT NULL`。

## 5. mp_developer

```sql
CREATE TABLE mp_developer.developer_org (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES tenants(id),
  org_ref text NOT NULL UNIQUE, name text NOT NULL, owner_user_id bigint NOT NULL REFERENCES users(id),
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','active','suspended','tombstoned')),
  profile jsonb NOT NULL DEFAULT '{}', -- 实名资料：company, license_file_id, contact
  revision bigint NOT NULL DEFAULT 1, UNIQUE (tenant_id, name));
CREATE TABLE mp_developer.developer_member (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), org_id uuid NOT NULL REFERENCES mp_developer.developer_org(id),
  user_id bigint NOT NULL REFERENCES users(id), role text NOT NULL CHECK (role IN ('owner','admin','editor','viewer')),
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','removed')), UNIQUE (org_id, user_id));
CREATE UNIQUE INDEX ux_org_single_owner ON mp_developer.developer_member(org_id) WHERE role='owner' AND state='active';
CREATE TABLE mp_developer.member_invite (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), org_id uuid NOT NULL, email text NOT NULL, role text NOT NULL,
  token_hash mp_platform.sha256 NOT NULL UNIQUE, invited_by bigint NOT NULL, expires_at timestamptz NOT NULL,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','accepted','expired','revoked')), accepted_user_id bigint);
```

`tenant_id` 对 `developer_member` 通过 `org_id` 派生；RLS 用 `EXISTS (SELECT 1 FROM developer_org o WHERE o.id=org_id AND o.tenant_id=current_setting('ab.tenant_id')::uuid)`。

## 6. mp_miniapp

```sql
CREATE TABLE mp_miniapp.miniapp (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES tenants(id),
  org_id uuid NOT NULL REFERENCES mp_developer.developer_org(id),
  app_id text NOT NULL UNIQUE,              -- mp_app_<base32>
  app_alias text, name text NOT NULL, icon_file_id uuid, category text, description text,
  state text NOT NULL DEFAULT 'draft' CHECK (state IN ('draft','active','suspended','tombstoned')),
  listing text NOT NULL DEFAULT 'unlisted' CHECK (listing IN ('unlisted','listed','delisted','tenant_offline','platform_offline')),
  listing_reason text, capabilities jsonb NOT NULL DEFAULT '[]',      -- 已批准：["file","store",...]
  requested_scopes text[] NOT NULL DEFAULT '{}', approved_scopes text[] NOT NULL DEFAULT '{}',
  app_secret_hash text, secret_rotated_at timestamptz, min_dimina_version text,
  revision bigint NOT NULL DEFAULT 1,
  UNIQUE (tenant_id, name), UNIQUE (tenant_id, app_alias));
CREATE INDEX ix_miniapp_org ON mp_miniapp.miniapp(tenant_id, org_id, state);
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE INDEX ix_miniapp_name_trgm ON mp_miniapp.miniapp USING gin (name gin_trgm_ops);   -- 搜索引擎关闭时控制台 ILIKE 兜底
CREATE TABLE mp_miniapp.miniapp_i18n (miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id), locale text NOT NULL,
  name text NOT NULL, description text, PRIMARY KEY (miniapp_id, locale));
CREATE TABLE mp_miniapp.package_artifact (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL,
  storage_key text NOT NULL, sha256 mp_platform.sha256 NOT NULL, size_bytes bigint NOT NULL, main_size_bytes bigint NOT NULL,
  file_count int NOT NULL, app_config jsonb NOT NULL,   -- 解析后的 main/app-config.json
  pages text[] NOT NULL, subpackages jsonb NOT NULL DEFAULT '[]', compiler_version text, jssdk_version text,
  uploaded_by bigint NOT NULL);
CREATE TABLE mp_miniapp.miniapp_version (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id),
  version_name text NOT NULL, package_id uuid NOT NULL REFERENCES mp_miniapp.package_artifact(id),
  state text NOT NULL DEFAULT 'uploaded' CHECK (state IN ('uploaded','validating','invalid','dev','tenant_review','platform_review','approved','rejected','gray','online','superseded','rolled_back','offline')),
  release_notes text, declared_capabilities text[] NOT NULL DEFAULT '{}', declared_scopes text[] NOT NULL DEFAULT '{}',
  submitted_by bigint NOT NULL, submitted_at timestamptz, approved_at timestamptz, revision bigint NOT NULL DEFAULT 1,
  UNIQUE (miniapp_id, version_name));
CREATE INDEX ix_version_state ON mp_miniapp.miniapp_version(tenant_id, miniapp_id, state);
CREATE TABLE mp_miniapp.capability_request (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL,
  capabilities text[] NOT NULL, scopes text[] NOT NULL, purpose text NOT NULL, state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','approved','rejected')),
  decided_by bigint, decided_at timestamptz);
CREATE TABLE mp_miniapp.alias_history (miniapp_id uuid NOT NULL, alias text NOT NULL, tenant_id uuid NOT NULL, released_at timestamptz, PRIMARY KEY (tenant_id, alias));  -- 别名释放后 180 天不可复用
CREATE TABLE mp_miniapp.scan_rule (id text PRIMARY KEY, severity text NOT NULL CHECK (severity IN ('fail','warn')), pattern jsonb NOT NULL, enabled boolean NOT NULL DEFAULT true, revision bigint NOT NULL DEFAULT 1);
CREATE TABLE mp_miniapp.scan_report (
  version_id uuid PRIMARY KEY REFERENCES mp_miniapp.miniapp_version(id), result text NOT NULL CHECK (result IN ('pass','warn','fail')),
  findings jsonb NOT NULL DEFAULT '[]',   -- [{rule, severity, file, line, detail}]
  scanner_version text NOT NULL, finished_at timestamptz NOT NULL);
```

## 7. mp_review

```sql
CREATE TABLE mp_review.review (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, version_id uuid NOT NULL REFERENCES mp_miniapp.miniapp_version(id),
  stage text NOT NULL CHECK (stage IN ('tenant','platform')), sampled boolean NOT NULL DEFAULT false,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','claimed','approved','rejected','withdrawn','expired')),
  claimed_by bigint, claimed_at timestamptz, decided_by bigint, decided_at timestamptz, reason text, checklist jsonb NOT NULL DEFAULT '{}',
  due_at timestamptz NOT NULL, revision bigint NOT NULL DEFAULT 1, UNIQUE (version_id, stage));
CREATE INDEX ix_review_queue ON mp_review.review(tenant_id, stage, state, due_at);
CREATE TABLE mp_review.review_template (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid, name text NOT NULL, checklist jsonb NOT NULL, is_default boolean NOT NULL DEFAULT false);
```

约束：`decided_by <> version.submitted_by`（服务层 + 触发器 `trg_review_no_self`）。

## 8. mp_release

```sql
CREATE SEQUENCE mp_release.version_code_seq AS bigint START 1000;
CREATE TABLE mp_release.release (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id),
  version_id uuid NOT NULL REFERENCES mp_miniapp.miniapp_version(id), version_code bigint NOT NULL UNIQUE DEFAULT nextval('mp_release.version_code_seq'),
  slot text NOT NULL CHECK (slot IN ('stable','candidate')), ratio int NOT NULL DEFAULT 100 CHECK (ratio BETWEEN 0 AND 100),
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','superseded','rolled_back')), created_by bigint NOT NULL,
  rolled_back_from uuid, note text);
CREATE UNIQUE INDEX ux_release_slot ON mp_release.release(miniapp_id, slot) WHERE state='active';
CREATE TABLE mp_release.release_event (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, release_id uuid, kind text NOT NULL,
  payload jsonb NOT NULL DEFAULT '{}', actor_id bigint, created_at timestamptz NOT NULL DEFAULT now());  -- create/rollout/full/rollback/delist/relist/force_offline/restore
CREATE TABLE mp_release.miniapp_host_binding (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, host_app_id uuid NOT NULL REFERENCES mp_identity.host_app(id),
  state text NOT NULL DEFAULT 'requested' CHECK (state IN ('requested','approved','rejected','revoked')), decided_by bigint, decided_at timestamptz,
  UNIQUE (miniapp_id, host_app_id));
```

## 9. mp_dist

```sql
CREATE TABLE mp_dist.host_session (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, host_app_id uuid NOT NULL,
  host_user_id text NOT NULL, token_hash mp_platform.sha256 NOT NULL UNIQUE, expires_at timestamptz NOT NULL, user_id uuid);
CREATE TABLE mp_dist.login_code (   -- 保留：v1 的 code2session 直接复用 mp_auth.authorization_code，本表不使用
  code_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, user_id uuid NOT NULL,
  expires_at timestamptz NOT NULL, consumed_at timestamptz);   -- 兼容 code2session；也可放 Redis
CREATE TABLE mp_dist.manifest_token (token_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, host_app_id uuid NOT NULL, device_key_id uuid NOT NULL,
  expires_at timestamptz NOT NULL, revoked_at timestamptz, last_used_at timestamptz, created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ix_manifest_token_device ON mp_dist.manifest_token(device_key_id);
CREATE INDEX ix_manifest_token_expiry ON mp_dist.manifest_token(expires_at, token_hash);
CREATE TABLE mp_dist.launch_ticket (ticket_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, device_key_id uuid NOT NULL,
  expires_at timestamptz NOT NULL, created_at timestamptz NOT NULL DEFAULT now());   -- 也可只放 SDK 本地；服务端存用于审计与跨进程校验
CREATE INDEX ix_launch_ticket_expiry ON mp_dist.launch_ticket(expires_at, ticket_hash);
CREATE TABLE mp_dist.sdk_event_inbox (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, host_app_id uuid NOT NULL, received_at timestamptz NOT NULL DEFAULT now(),
  batch jsonb NOT NULL, processed_at timestamptz);
```

迁移 0028 为清单令牌提供窄权限签发函数。函数校验事务租户，按宿主再设备的顺序锁定活动行，并写入绑定标识、SHA-256 摘要和相隔 720 小时的签发与过期时间。`mp_dist_app` 可执行该函数，身份与设备表仍由各自域写入。 [迁移 0028](../../../db/migrations/core/2026-11-25-000028_0028_manifest_token_issuance/up.sql)

迁移 0029 增加可空的 `issue_order`。新令牌用序列记录签发顺序，已有令牌继续按 `created_at` 排序。轮换按设备索引查询，以 `FOR NO KEY UPDATE` 锁定设备，在同一事务内签发、缩短旧令牌期限并撤销最旧令牌。租户未知时，`mp_dist_app` 可由点查函数按单个令牌摘要解析状态。 [迁移 0029](../../../db/migrations/core/2026-11-25-000029_0029_manifest_token_lifecycle/up.sql)

迁移 0030 在同一个摘要点查中补齐有效令牌的租户状态、域名、设备摘要与平台。`mp_dist_app` 通过该函数读取请求上下文。令牌用量写入受租户和摘要条件约束，数据库保证跨进程每分钟最多写入一次。 [迁移 0030](../../../db/migrations/core/2026-11-25-000030_0030_manifest_token_context/up.sql)

## 10. mp_auth

```sql
CREATE TABLE mp_auth.mp_user (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL REFERENCES tenants(id),
  user_ref text NOT NULL UNIQUE, source text NOT NULL CHECK (source IN ('host','native')),
  host_app_id uuid, host_user_id text,       -- source=host 时必填
  login_id text, login_id_kind text CHECK (login_id_kind IN ('phone','email')), password_hash text,  -- source=native
  nickname text, avatar_file_id uuid, avatar_url text, locale text, phone_e164 text, email text,
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','banned','deleted')), deleted_at timestamptz, revision bigint NOT NULL DEFAULT 1,
  UNIQUE (tenant_id, host_app_id, host_user_id), UNIQUE (tenant_id, login_id_kind, login_id));
CREATE TABLE mp_auth.openid_mapping (user_id uuid NOT NULL REFERENCES mp_auth.mp_user(id), miniapp_id uuid NOT NULL, openid text NOT NULL UNIQUE, PRIMARY KEY (user_id, miniapp_id));
CREATE TABLE mp_auth.unionid_mapping (user_id uuid NOT NULL, org_id uuid NOT NULL, unionid text NOT NULL UNIQUE, PRIMARY KEY (user_id, org_id));
CREATE TABLE mp_auth.scope_catalog (scope text PRIMARY KEY, title_i18n jsonb NOT NULL, description_i18n jsonb NOT NULL, consent_required boolean NOT NULL,
  reconfirm_each_time boolean NOT NULL DEFAULT false, tenant_disableable boolean NOT NULL, deprecated boolean NOT NULL DEFAULT false, min_auth_tier text NOT NULL DEFAULT 'basic', revision bigint NOT NULL DEFAULT 1);
CREATE TABLE mp_auth.oauth_client (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL REFERENCES mp_miniapp.miniapp(id),
  environment mp_platform.environment NOT NULL, client_id text NOT NULL,      -- = app_id（production）或 app_id + ".sandbox"；SDK 公开子客户端 client_id = app_id + ".sdk"，不建行，由服务端派生
  secret_hash text, secret_rotated_at timestamptz, token_endpoint_auth_method text NOT NULL DEFAULT 'client_secret_basic'
    CHECK (token_endpoint_auth_method IN ('client_secret_basic','client_secret_post','private_key_jwt')),
  jwks jsonb, redirect_uris text[] NOT NULL DEFAULT '{}', allowed_domains jsonb NOT NULL DEFAULT '{}', -- {request:[],upload:[],download:[],socket:[]}
  ip_allowlist cidr[] NOT NULL DEFAULT '{}', webhook_url text, webhook_secret_enc bytea, webhook_events text[] NOT NULL DEFAULT '{}',
  webhook_disabled_at timestamptz, webhook_consecutive_failures int NOT NULL DEFAULT 0,   -- 连续 50 次失败置 disabled_at
  revision bigint NOT NULL DEFAULT 1, UNIQUE (miniapp_id, environment), UNIQUE (client_id));
CREATE TABLE mp_auth.consent (
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, user_id uuid NOT NULL REFERENCES mp_auth.mp_user(id),
  miniapp_id uuid NOT NULL, scopes text[] NOT NULL, granted_at timestamptz NOT NULL DEFAULT now(), revoked_at timestamptz, revoked_by text,
  last_used_at timestamptz, UNIQUE (user_id, miniapp_id));
CREATE TABLE mp_auth.device_key (   -- [搬: 0017]
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, host_app_id uuid NOT NULL, device_hash mp_platform.sha256 NOT NULL,
  public_key bytea NOT NULL, user_id uuid, platform text, sdk_version text, state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','revoked')),
  last_seen_at timestamptz, bound_host_session_id uuid REFERENCES mp_dist.host_session(id) ON DELETE SET NULL,
  UNIQUE (host_app_id, device_hash));
CREATE TABLE mp_auth.device_session (   -- SDK 设备会话：`Authorization: Device mpdv_…` 的权威存储
  token_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, device_key_id uuid NOT NULL REFERENCES mp_auth.device_key(id),
  user_id uuid, host_session_id uuid,      -- source=host 时指向 mp_dist.host_session；source=native 时为空
  expires_at timestamptz NOT NULL, revoked_at timestamptz, created_at timestamptz NOT NULL DEFAULT now(),
  host_key_environment mp_platform.environment);  -- ADR-0011：存量 NULL，新会话由已验证的 Host Key 决定
CREATE INDEX ix_device_session_device ON mp_auth.device_session(device_key_id);
CREATE TABLE mp_auth.authorization_code (  -- [搬: 0018，account_kind 加 user]
  id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), code_hash mp_platform.sha256 NOT NULL UNIQUE, tenant_id uuid NOT NULL,
  user_id uuid NOT NULL, client_id text NOT NULL, device_key_id uuid NOT NULL, scopes text[] NOT NULL,
  code_challenge text NOT NULL CHECK (code_challenge ~ '^[A-Za-z0-9_-]{43}$'), code_challenge_method text NOT NULL DEFAULT 'S256' CHECK (code_challenge_method='S256'),
  nonce text, redirect_uri text, state text NOT NULL DEFAULT 'issued' CHECK (state IN ('issued','consumed','expired')), expires_at timestamptz NOT NULL, consumed_at timestamptz,
  auth_time timestamptz,  -- 开发者授权所用设备会话的建立时间
  CONSTRAINT ck_code_ttl CHECK (expires_at <= created_at + interval '60 seconds'));
CREATE TABLE mp_auth.refresh_family (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, user_id uuid, client_id text NOT NULL,
  origin_code_id uuid,   -- 授权码重放时据此吊销整族
  device_key_id uuid, generation int NOT NULL DEFAULT 0, created_at timestamptz NOT NULL DEFAULT now(), absolute_expires_at timestamptz NOT NULL,
  state text NOT NULL DEFAULT 'active' CHECK (state IN ('active','revoked')), revoked_reason text,
  sdk_scopes text[],       -- SDK 刷新族当前 scope，轮换后只可缩小
  developer_scopes text[], -- 机密客户端刷新族当前 scope，轮换后只可缩小
  auth_time timestamptz);  -- 开发者首次认证时间，身份令牌轮换时沿用
CREATE TABLE mp_auth.access_token (   -- [搬: 0017]
  token_hash mp_platform.sha256 PRIMARY KEY, tenant_id uuid NOT NULL, kind text NOT NULL CHECK (kind IN ('user','client')),   -- 设备会话在 device_session
  user_id uuid, client_id text NOT NULL, scopes text[] NOT NULL, refresh_family_id uuid, generation int,
  expires_at timestamptz NOT NULL, revoked_at timestamptz, created_at timestamptz NOT NULL DEFAULT now(),
  origin_code_id uuid);  -- 授权码兑换来源，允许吊销未产生刷新族的访问令牌
CREATE INDEX ix_access_token_family ON mp_auth.access_token(refresh_family_id);
CREATE INDEX ix_access_token_live_code_origin ON mp_auth.access_token(tenant_id, origin_code_id)
  WHERE origin_code_id IS NOT NULL AND revoked_at IS NULL;
CREATE INDEX ix_refresh_family_live_code_origin ON mp_auth.refresh_family(tenant_id, origin_code_id)
  WHERE origin_code_id IS NOT NULL AND state = 'active';
-- ADR-0002：分区表主键含分区键。access_token / device_session 实际主键 (token_hash, created_at) + 索引 (token_hash)；
-- audit_log、release_event 主键 (id, created_at)；webhook_delivery 唯一 (event_id, created_at)；analytics_outbox 去重唯一 (dedup_key, created_at)。
CREATE TABLE mp_auth.refresh_token (token_hash mp_platform.sha256 PRIMARY KEY, family_id uuid NOT NULL REFERENCES mp_auth.refresh_family(id), generation int NOT NULL,
  expires_at timestamptz NOT NULL, used_at timestamptz, UNIQUE (family_id, generation));
CREATE TABLE mp_auth.mfa_challenge (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), subject_kind text NOT NULL, subject_id text NOT NULL, method text NOT NULL,
  code_hash mp_platform.sha256, expires_at timestamptz NOT NULL, verified_at timestamptz, attempts int NOT NULL DEFAULT 0,
  console_tenant_id uuid, console_audience text, console_throttle_subject text, console_session_id uuid);
CREATE TABLE mp_auth.sign_in_throttle (subject text PRIMARY KEY, failures int NOT NULL DEFAULT 0, locked_until timestamptz, updated_at timestamptz NOT NULL DEFAULT now()); -- [搬: 0018]
CREATE TABLE mp_auth.signing_key (kid text PRIMARY KEY, tenant_id uuid, alg text NOT NULL DEFAULT 'RS256', public_jwk jsonb NOT NULL, kms_ref text NOT NULL,
  state text NOT NULL CHECK (state IN ('next','current','retired')), activated_at timestamptz, retired_at timestamptz);
```

迁移 0074 使用 `mfa_challenge.code_hash` 绑定登录挑战签发时的口令验证器、账号标识和认证器信封，并在 `console_throttle_subject` 中保留对应的口令限流键。

迁移 0088 使用 `console_session_id` 将 `step_up_totp` 挑战绑定当前控制台会话。签发函数在当前租户事务中锁定会话行，并复用尚未验证且未到期的挑战。

迁移 0065 为 `mp_auth.authorization_code` 增加 `(tenant_id, user_id, client_id)` 部分索引，覆盖 R1 撤销时仍处于 `issued` 状态的授权码。

迁移 0066 将 `consent_revoked` 加入完成通知触发器。R1 与数据库变更一并提交后才发布撤销任务 ID。

`mp_auth.native_otp_challenge` 由核心迁移 0060 建立。记录包含非空租户 ID、登记设备 ID、注册或登录用途、联系地址与验证码的独立 HMAC 摘要、失败次数、创建时间、到期时间及消费时间。采用标准租户 RLS，按 `(tenant_id, contact_hash, created_at DESC)` 查询发码窗口。迁移 0061 为过期清理增加 `(expires_at, id)` 索引。

迁移 0062 给 `mp_auth.sign_in_throttle` 增加 `last_failed_at`。原生登录用该字段记录 Auth 时钟上的失败时间，`updated_at` 继续由数据库更新触发器维护。

## 11. mp_search / mp_analytics / mp_audit / mp_notify / mp_file

`mp_notify.native_otp_delivery` 由核心迁移 0063 建立，按挑战 ID 唯一。队列保存租户 ID、邮件或短信通道、加密信封和有效期，采用租户 RLS。Auth 角色拥有 INSERT 权限，通知角色拥有队列读写权限。对应挑战清理时级联删除。

迁移 0064 增加 `attempts` 与 `next_attempt_at`。已有任务以原创建时间作为首次投递时间。增量部署期间，旧入队进程使用数据库默认的当前时间。投递及过期清理按时间和挑战 ID 使用各自的索引。

```sql
CREATE TABLE mp_search.search_outbox (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, index text NOT NULL, doc_id text NOT NULL,
  op text NOT NULL CHECK (op IN ('upsert','delete')), generation bigint NOT NULL, payload jsonb, created_at timestamptz NOT NULL DEFAULT now(), processed_at timestamptz, attempts int NOT NULL DEFAULT 0,
  next_attempt_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ix_search_outbox_pending ON mp_search.search_outbox(processed_at) WHERE processed_at IS NULL;
CREATE INDEX ix_search_outbox_due ON mp_search.search_outbox(next_attempt_at, id) WHERE processed_at IS NULL;
CREATE SEQUENCE mp_search.generation_seq AS bigint;
CREATE TABLE mp_search.index_state (tenant_id uuid NOT NULL, index text NOT NULL, watermark bigint NOT NULL DEFAULT 0, rebuild_generation bigint NOT NULL DEFAULT 0,
  last_ok_at timestamptz, applied_generation bigint NOT NULL DEFAULT 0,
  switch_generation bigint, switch_previous bigint, switch_checkpoint bigint,
  switch_rollback boolean NOT NULL DEFAULT false,
  last_rebuild_error text, PRIMARY KEY (tenant_id, index));
CREATE TABLE mp_search.retired_index (tenant_id uuid NOT NULL, index text NOT NULL, generation bigint NOT NULL,
  delete_after timestamptz NOT NULL, PRIMARY KEY (tenant_id, index, generation));
CREATE INDEX ix_retired_search_index_due ON mp_search.retired_index(delete_after);

CREATE TABLE mp_analytics.analytics_outbox (id bigserial, tenant_id uuid NOT NULL, event text NOT NULL, ts timestamptz NOT NULL,
  payload jsonb NOT NULL, dedup_key text, created_at timestamptz NOT NULL DEFAULT now(), flushed_at timestamptz, attempts int NOT NULL DEFAULT 0,
  next_attempt_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (id, created_at)) PARTITION BY RANGE (created_at);
CREATE UNIQUE INDEX ux_analytics_dedup ON mp_analytics.analytics_outbox(dedup_key, created_at) WHERE dedup_key IS NOT NULL;
CREATE INDEX ix_analytics_pending ON mp_analytics.analytics_outbox(flushed_at) WHERE flushed_at IS NULL;
CREATE INDEX ix_analytics_outbox_due ON mp_analytics.analytics_outbox(next_attempt_at, id) WHERE flushed_at IS NULL;
CREATE TABLE mp_analytics.analytics_outbox_key (tenant_id uuid NOT NULL, dedup_key text NOT NULL, created_at timestamptz NOT NULL,
  PRIMARY KEY (tenant_id, dedup_key)); -- 0021，由 outbox INSERT 触发器在同一事务中登记
CREATE INDEX ix_analytics_outbox_key_created_at ON mp_analytics.analytics_outbox_key(created_at);
CREATE TABLE mp_analytics.backend_state (key text PRIMARY KEY, value jsonb NOT NULL, updated_at timestamptz NOT NULL DEFAULT now()); -- active_backend, dual_write_until, last_flush_id
CREATE TABLE mp_analytics.daily_snapshot (tenant_id uuid NOT NULL, miniapp_id uuid, host_app_id uuid, day date NOT NULL, metrics jsonb NOT NULL,
  PRIMARY KEY (tenant_id, day, miniapp_id, host_app_id));  -- 看板缓存，分析库不可用时的降级源

CREATE TABLE mp_audit.audit_log (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, surface text NOT NULL, actor_kind text NOT NULL, actor_id text NOT NULL,
  action text NOT NULL, resource_ref text NOT NULL, request_id uuid, before jsonb, after jsonb, ip inet, ua text, created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ix_audit_tenant_time ON mp_audit.audit_log(tenant_id, created_at DESC);
CREATE INDEX ix_audit_resource ON mp_audit.audit_log(resource_ref, created_at DESC);
CREATE TABLE mp_audit.approval (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, action text NOT NULL, resource_ref text NOT NULL, payload jsonb NOT NULL,
  requested_by bigint NOT NULL, approved_by bigint, state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','approved','rejected','expired','executed')),
  expires_at timestamptz NOT NULL, executed_at timestamptz, CONSTRAINT ck_two_person CHECK (approved_by IS NULL OR approved_by <> requested_by));

CREATE TABLE mp_notify.webhook_delivery (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, client_id text NOT NULL, event text NOT NULL, event_id uuid NOT NULL UNIQUE,
  payload jsonb NOT NULL, attempts int NOT NULL DEFAULT 0, next_attempt_at timestamptz NOT NULL DEFAULT now(), last_status int, state text NOT NULL DEFAULT 'pending'
  CHECK (state IN ('pending','delivered','failed','disabled')), created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ix_webhook_due ON mp_notify.webhook_delivery(next_attempt_at) WHERE state='pending';
CREATE TABLE mp_notify.inbox_item (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, surface text NOT NULL, recipient_user_id bigint NOT NULL, kind text NOT NULL,
  title_key text NOT NULL, params jsonb NOT NULL, link text, read_at timestamptz, created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ix_inbox_unread ON mp_notify.inbox_item(recipient_user_id, surface) WHERE read_at IS NULL;
CREATE TABLE mp_notify.mail_template (template text NOT NULL, locale text NOT NULL, tenant_id uuid NOT NULL DEFAULT '00000000-0000-0000-0000-000000000000', subject text NOT NULL, body text NOT NULL, revision bigint NOT NULL DEFAULT 1, PRIMARY KEY (template, locale, tenant_id));
CREATE TABLE mp_auth.revocation_job (id bigserial PRIMARY KEY, tenant_id uuid NOT NULL, reason text NOT NULL, scope jsonb NOT NULL, state text NOT NULL DEFAULT 'pending', created_at timestamptz NOT NULL DEFAULT now(), done_at timestamptz);  -- 撤销链异步扇出（webhook、缓存失效）
CREATE TABLE mp_notify.mail_queue (id bigserial PRIMARY KEY, tenant_id uuid, to_addr text NOT NULL, template text NOT NULL, locale text NOT NULL, params jsonb NOT NULL,
  state text NOT NULL DEFAULT 'pending', attempts int NOT NULL DEFAULT 0, next_attempt_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE mp_platform.async_job (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, kind text NOT NULL, params jsonb NOT NULL,
  state text NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','running','done','failed')), attempts int NOT NULL DEFAULT 0, result_ref text,
  created_by bigint, created_at timestamptz NOT NULL DEFAULT now(), finished_at timestamptz);   -- 导出、重建、回填等异步任务
CREATE TABLE mp_file.store_kv (tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, user_id uuid NOT NULL, key text NOT NULL, value jsonb NOT NULL,
  version bigint NOT NULL, deleted boolean NOT NULL DEFAULT false, updated_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (tenant_id, miniapp_id, user_id, key));   -- open.store.sync
CREATE TABLE mp_file.file_quota_usage (tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, used_bytes bigint NOT NULL DEFAULT 0, file_count bigint NOT NULL DEFAULT 0, PRIMARY KEY (tenant_id, miniapp_id));
CREATE TABLE mp_file.upload_session (id uuid PRIMARY KEY DEFAULT mp_platform.uuid_v7(), tenant_id uuid NOT NULL, miniapp_id uuid NOT NULL, user_id uuid, file_id uuid,
  purpose text NOT NULL DEFAULT 'user_file' CHECK (purpose IN ('user_file','package','sticker','export')), meta jsonb NOT NULL DEFAULT '{}',
  storage_upload_id text, part_size int NOT NULL, total_size bigint NOT NULL, parts_done int[] NOT NULL DEFAULT '{}', sha256 mp_platform.sha256, expires_at timestamptz NOT NULL,
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','completed','aborted','expired')));
```

Store 云同步从 `mp_file.store_kv_version_seq` 分配版本。`store_kv_scope_version` 在租户、应用和账号的作用域内约束版本唯一，并供增量读取使用。服务端串行提交同一作用域的写入，保留删除墓碑用于同步。 [迁移](../../../db/migrations/core/2026-12-05-000100_0100_open_store_sync/up.sql)

## 12. RLS 与角色

- 执行顺序：`mp-migrate up` → `roles.sql` → `rls.sql` [搬]。
- **不使用 `FORCE ROW LEVEL SECURITY`**，与参考 `db/rls.sql` 一致：表属主 `mp_migrator` 需要做数据回填，应用角色 `mp_<d>_app` 不是属主，RLS 对其照常生效。防线是“应用永不以属主身份连接”，由 `mp-migrate check` 校验连接角色。
- 全局表的 RLS 分类登记在 [`rls-exempt.json`](rls-exempt.json)。`mp-migrate check` 校验每张表的租户策略或全局分类。`mp_identity.casbin_policy_revision` 只存一个全局修订号，普通运行角色可读，策略变更触发器在同一事务内更新修订号。
- `rls.sql` 遍历所有 `tenant_id uuid NOT NULL` 的表：`ENABLE ROW LEVEL SECURITY; CREATE POLICY p_tenant_isolation USING (tenant_id = current_setting('ab.tenant_id', true)::uuid)`；worker 角色 `p_worker_all`；`mp_ops_readonly` 的 `p_ops_read`。
- 审计应用角色对 `mp_audit.audit_log` 仅有 `INSERT` 和 `SELECT`。应用及只读角色通过父表访问审计行，由父表统一执行 RLS。`roles.sql` 清除现有子分区的直接授权和审计 schema 的表默认授权，其他审计表在迁移时照常获得显式授权。
- 无 `tenant_id` 的子表（`developer_member`、`miniapp_i18n`、`openid_mapping`、`refresh_token`、`scan_report`）：策略用父表 EXISTS。
- system tenant 查询：`TenantTx::run_system(conn, f)` 设 `ab.tenant_id = '00000000-…'` 并切换到 `mp_ops_readonly` 或 `mp_<d>_worker`（跨租户只读；写只允许 `tenants`、`tenant_plan`、`approval`、`audit_log`）。
- 控制台租户限流只需套餐 RPM：`mp_platform.tenant_rate_limit_rpm(uuid)` 以 SECURITY DEFINER 返回 `tenants.plan_id` 对应的 `tenant_plan.rate_limit_rpm`（无计划时 600），撤销 PUBLIC EXECUTE；app 角色可执行该函数，但仍无 `mp_saas.tenant_plan` SELECT 权限。
- 每个仓储契约测试包含"未设租户 → 0 行 / 拒绝"用例；diesel `Instrumentation` 断言每条 SQL 含租户谓词或显式 `system` 标记 [参: `testing/strategy.md`]。

## 13. 索引与分区

- 高频读：`release`（`miniapp_id, slot` 唯一活动槽）、`access_token`（hash 主键）、`authorization_code`（hash 唯一）、`host_app_key(host_key)`。
- 分区表的主键与唯一约束都包含 `created_at`（PostgreSQL 硬性要求，见 ADR-0002）；跨分区唯一由业务层或分析后端保证。
- `access_token`、`device_session`：按日 `PARTITION BY RANGE (created_at)`，保留 8 天后 drop；默认负载下约 2e8 行 / 周。P5 压测后决定是否把有效性判定挪到 Redis（撤销仍查 PG，永不缓存撤销结果）。
- `audit_log`、`analytics_outbox`、`webhook_delivery`、`release_event`：按月 `PARTITION BY RANGE (created_at)`；前三者按 `nfr/` 保留，`release_event` 永久保留；分区不影响幂等（幂等在 `idempotency_key`）。
- `partition_maintainer` 只通过 `mp_platform` 内受限 `SECURITY DEFINER` 白名单函数创建和删除分区；平台 worker 不拥有表，也没有直接 DDL 权限。审计由 `complete_audit_partition_archive` 在同一事务核对已上传行数、写入归档回执、删除原月分区。归档读取按复合主键 `(id, created_at)` 分页。
- `ttl_cleaner` 以每批最多 1000 条、每 tick 独立 fenced 事务清理 `idempotency_key`；仅 `mp_platform_worker` 具有该表 DELETE 权限，其它 TTL 表由属主 worker 清理。
- `files` 已有索引沿用；新增 `(tenant_id, app_id, owner_user_id)`。

## 14. 数据保留与删除

| 数据 | 保留 | 删除方式 |
|---|---|---|
| `authorization_code`、`login_code`、`mfa_challenge` | 过期后 1 天 | worker 批删 |
| `access_token` | 过期后 7 天（审计需要） | worker |
| `idempotency_key` | 24h | worker |
| `analytics_outbox` | flush 后 7 天 | 分区 drop |
| `audit_log` | 套餐 `audit_retention_days`（默认 365） | 分区 drop + 导出归档 |
| `release_event` | 永久 | 不删除分区 |
| 终端用户删除 | `mp_user.state=deleted`：清 PII 列、撤销全部 consent/token、文件标记删除；`openid` 保留 90 天后删 | `privacy.delete_user` 任务 |
| 小程序 tombstone | 保留 30 天可恢复；之后删包与文件 | worker |
| 租户 tombstone | 导出包（可选）→ 90 天 → 全域删除 | 运营双人审批 |
