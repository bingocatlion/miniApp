# mp-saas 套餐、配额、租户设置与生命周期

> 权威级别：服务端模块设计（第 4 级）。表结构 `db/schema.md` §3（`mp_saas`）、§1（`tenants` 加列）；状态机 `db/state-machines.md` §5；接口 `api/catalog.md` §1、§4、§5；配额默认值 架构 §D；错误码 `TenantQuotaExceeded`（1304）等。决策 D7（v1 无 billing）、D11（企业版租户自有 S3 桶）。

## 1. 职责

套餐模板（`tenant_plan`）、配额执行（`QuotaGuard`）、租户设置 / 品牌 / 自定义域名、租户入驻申请、租户级 i18n 覆盖、租户生命周期（create → active → suspended → tombstoned）。不含计费。

## 2. 模块树

```text
mp-saas/src/
  plan.rs              [新] PlanService（CRUD、默认套餐、租户换套餐）
  quota/{guard.rs, usage.rs, reset.rs}   [新] QuotaGuard trait、quota_usage 计数、月度重置 worker
  settings.rs          [新] TenantSettingsService（review_mode_override、branding、auth_policy、notify_channels、locales）
  domain.rs            [新] TenantDomainService（DNS TXT 验证、ACME hook）
  application.rs       [新] TenantApplicationService（官网申请 → 运营审批 → 建租户）
  i18n_override.rs     [新] TenantI18nOverrideService
  lifecycle.rs         [参: services/tenant.rs] TenantLifecycleService（create/suspend/unsuspend/tombstone）
  repository/…         trait + diesel_impl；api/{public,tenant,admin}.rs
```

## 3. 套餐 `PlanService`

```rust
pub struct Plan { pub id: Uuid, pub name: String, pub is_default: bool, pub limits: PlanLimits, pub revision: i64 }
pub struct PlanLimits {   // 字段与 tenant_plan 列一一对应；None = 不限
    pub max_host_apps: Option<i32>, pub max_orgs: Option<i32>, pub max_seats: Option<i32>, pub max_miniapps: Option<i32>,
    pub max_main_pkg_mb: i32, pub max_total_pkg_mb: i32, pub storage_quota_gb: i32,
    pub review_mode: ReviewMode, pub platform_sample_ratio: i32, pub search_tier: SearchTier,
    pub analytics_retention_days: i32, pub custom_domain: bool, pub branding: bool, pub max_locales: i32,
    pub file_quota_gb: i32, pub max_file_mb: i32, pub im_tier: ImTier, pub max_messages_month: Option<i64>,
    pub auth_tier: AuthTier, pub max_media_jobs_month: Option<i32>, pub rate_limit_rpm: i32,
    pub audit_retention_days: i32, pub max_devices_per_user: i32,
}
```

- 三个内置套餐由 `0002` 迁移种子写入（基础 / 标准 / 企业，数值取架构 §D），`is_default` 指向基础版；`platform_settings.default_plan_id` 同步。
- `admin.plans.update`：`expected_revision`；修改后**不**回写已有租户的计数，只影响后续检查（配额是运行时读取的，`PlanLimits` 按租户缓存 Redis `mp:plan:{tenant_id}` 60s，更新套餐或换套餐时删缓存）。
- `admin.tenants.plan.set`：写 `tenants.plan_id`，审计 `tenant.plan_changed{from,to}`，Webhook 不发（租户内部事件），通知 TenantOwner 邮件 `plan.changed`。降级套餐时若当前用量超新上限，允许设置但 `details.over_quota[]` 回显；超限项按 §4 的"超限行为"在下一次动作时拒绝。

## 4. 配额执行 `QuotaGuard`

```rust
#[async_trait]
pub trait QuotaGuard: Send + Sync {
    /// 读套餐 + 当前用量；超限返回 TenantQuotaExceeded{details.quota{name,limit,used}}
    async fn check(&self, tenant_id: Uuid, q: Quota, delta: i64) -> Result<(), ErrorCode>;
    /// 在调用方事务内累加（conn 已在 TenantTx 内）；用于"检查 + 占用"原子化
    fn reserve(&self, conn: &mut PgConnection, tenant_id: Uuid, q: Quota, delta: i64) -> Result<(), RepositoryError>;
    fn release(&self, conn: &mut PgConnection, tenant_id: Uuid, q: Quota, delta: i64) -> Result<(), RepositoryError>;
    async fn usage(&self, tenant_id: Uuid) -> Result<Vec<QuotaUsage>, ErrorCode>;   // tenant.usage.get / dev.usage.get
}
pub enum Quota { HostApps, Orgs, Seats, MiniApps, StorageBytes, FileBytesPerApp(Uuid), Locales, MessagesMonth, MediaJobsMonth, RateLimitRpm }
```

计量口径与检查位置（[新]，覆盖架构 §D 全部 13 项）：

| 配额 | 口径 | 计数方式 | 检查点 |
|---|---|---|---|
| `max_host_apps` | `host_app.state ∈ {active,suspended}` 数 | 实时 COUNT（量小） | `tenant.host_apps.create` |
| `max_orgs` | `developer_org.state ∈ {pending,active,suspended}` | 实时 COUNT | `dev.orgs.create` |
| `max_seats` | 租户内 `developer_member.state=active` 去重 user 数 | 实时 COUNT | `dev.members.invite`、`dev.invites.accept` |
| `max_miniapps` | `miniapp.state ≠ tombstoned` | 实时 COUNT | `dev.apps.create` |
| `max_main_pkg_mb` / `max_total_pkg_mb` | 主包 / zip 总大小 | 上传时 | `dev.versions.upload`（`PackageTooLarge` 3101） |
| `storage_quota_gb` | `quota_usage(quota='storage_bytes', period='1970-01-01')` | `reserve` 于包落库 / 文件 complete；`release` 于包物理删除 | 上传、`open.files.complete`、发布门禁 `quota` |
| `file_quota_gb` / `max_file_mb` | `mp_file.file_quota_usage(tenant, miniapp)` | 同事务累加 | `open.files.presign`（`FileQuotaExceeded` 3700 / `FileTooLargeForPlan` 3701） |
| `max_locales` | `tenants.locales` 长度 | 设置时 | `tenant.settings.update`、`dev.apps.i18n.put` |
| `custom_domain` / `branding` | 布尔 | — | `tenant.domains.create`、`settings.branding` |
| `review_mode` / `platform_sample_ratio` | 非配额，供 `mp-review` 读取 | — | — |
| `search_tier` / `analytics_retention_days` / `auth_tier` / `im_tier` | 等级门 | — | `dist.search`（`SearchDisabled`）、分析查询窗口、scope `min_auth_tier`、`ImDisabled` |
| `max_messages_month` / `max_media_jobs_month` | `quota_usage(period = 月首日)` | `reserve` 同事务 | `open.im.messages.send`（`ImQuotaExceeded` 3802）、媒体任务创建 |
| `max_devices_per_user` | 单终端用户 `device_key.state=active AND user_id` 数 | 实时 COUNT | 设备会话绑定用户（`DeviceLimitExceeded` 1206，`mp-dist.md` §10） |

F3 的宿主配额读取已分配套餐。未分配时使用数据库默认套餐，尚未预置默认套餐时按基础版允许 1 个宿主。已分配的套餐缺失时返回服务不可用。套餐记录中 `max_host_apps` 为 NULL 表示不限。宿主登记在一个事务内锁定租户配额，再按 `active` 和 `suspended` 状态实时计数。
| `audit_retention_days` | 非配额，审计分区保留期 | — | `mp-audit` 分区清理 |
| `rate_limit_rpm` | 每租户每分钟 | Redis 固定窗口 `mp:rl:tenant:{id}:{minute}` [参: `middleware/rate_limit.rs` Redis 后端] | `TenantRateLimit` 中间件（`RateLimited` 1005） |

超限行为：拒绝新增，不影响存量（已上线小程序继续分发；超出存储配额后禁止新上传但不下架）。

`quota_usage` 写法（`reserve`，原子扣减，与 `nfr/slo-capacity-limits.md` §4 计量口径一致）：`INSERT INTO quota_usage(tenant_id, quota, period, used) SELECT $t, $q, $p, $delta WHERE $delta <= $limit ON CONFLICT (tenant_id, quota, period) DO UPDATE SET used = quota_usage.used + EXCLUDED.used WHERE quota_usage.used + EXCLUDED.used <= $limit`；影响 0 行 → `TenantQuotaExceeded`（1304，`details.quota{name,limit,used}`）。`limit = None`（不限）时去掉 WHERE。不允许超卖。`period`：累计型为固定哨兵日期 `1970-01-01`（`period` 是主键列，不能为 NULL），月度型为当月首日。`check` 只做无锁预检（用于在耗时操作如上传前提前失败），最终以 `reserve` 为准。实时 COUNT 型配额（host_apps、orgs、seats、miniapps）在 `reserve` 不适用，改为在同事务内先 `SELECT … FOR UPDATE` 锁租户行（`tenants`）再 COUNT 与插入，保证并发不超限。

月度重置 `quota_monthly_reset` worker（`mp-server.md` §8，`interval=1h`）：月度型配额不删旧行，新月自然新行；worker 只做 `DELETE … WHERE period < date_trunc('month', now()) - interval '3 months'` 与对账（`storage_bytes` 与 `SUM(package_artifact.size_bytes)+SUM(files.size)` 差异 > 1% 时修正并告警）。

## 5. 租户设置与品牌

`TenantSettingsService::update(ctx, actor, patch, expected_revision)`：

- `review_mode_override`：仅 TenantOwner；写审计；`mp-review` 的 `resolve_review_mode`（见 `mp-review.md` §3）读取。
- `locales[]`、`default_locale`：子集 ⊆ `platform_settings.locales`，长度 ≤ `max_locales`；写 `tenants.locales`。
- `branding{logo_file_id, primary_color(#hex), app_name}`：套餐 `branding=true`；`logo_file_id` 必须是 `files.scope=platform` 且属本租户。
- `auth_policy{disabled_scopes[], force_mfa_roles[], user_source}`：`disabled_scopes` 只能含 `scope_catalog.tenant_disableable=true` 的 scope；改动后 `mp-auth` 执行撤销链 R6（租户禁用 scope → 含该 scope 的 consent 撤销）；`user_source` 为**租户默认值**，宿主 App 级 `host_app.user_source` 优先（D12）。
- `notify_channels{email:{from_name}, webhook_default_events[]}`。

`public.tenant_branding.get?domain=` 只匹配已激活的控制台域名和租户。返回 `{tenant_ref, name, logo_url, primary_color, locales, auth_issuer}`，其中语言列表首项是租户默认语言。允许品牌功能的套餐可使用自定义名称、主色和同租户已完成上传的平台图片，Logo 链接签名有效期为 1 小时。活动的企业认证域名用于返回 `auth_issuer`。Redis 缓存成功结果 5 分钟，读取前核对当前域名及其品牌版本。未知或未激活的域名返回 `1300 TenantNotFound`。

## 6. 自定义域名

表 `tenant_domain`，`kind ∈ {console, auth_issuer}`。

1. `tenant.domains.create{kind, domain}`：套餐 `custom_domain`；域名小写、punycode、非平台后缀；`verify_token = "mp-verify=" + base32(16 随机字节)`；状态 `pending`。
2. `tenant.domains.verify`：DNS TXT 查询 `_mp-verify.{domain}`（hickory-resolver，超时 5s，查两个上游）；包含 `verify_token` → `verified`，`verified_at`；否则 `InvalidParams{details.reason=txt_not_found}`；每域名 1 次/分钟限流。
3. ACME hook（运维决定，01 §5 未决）：`verified` 后写 `mp_notify` 内部任务 `domain.issue_cert{domain}`；`admin.domains.activate` 由运维在证书就绪后调用，写 `cert_ref`，状态 `active`；网关（Nginx / Ingress）按 `cert_ref` 加载。`kind=auth_issuer` 激活后 `mp-auth` 的 issuer 解析（`mp-auth.md` §3）生效。
4. `disabled`：租户删除域名或运维下线；`auth_issuer` 域名 disabled 时已签发 id_token 的 `iss` 不再被新发现文档承认，开发者需重新发现（文档提示 7 天过渡期：旧域名 `/.well-known` 302 到新域名）。

## 7. 租户申请

`public.tenant_applications.create`（captcha 必填，每 IP 5 次/天）→ `tenant_application(state=submitted)` → 邮件给 PlatformAdmin 组。
`admin.tenant_applications.decide{decision, plan_id?, tenant_ref?}`：

- approve：同一事务 `TenantTx::run_system(Worker("saas"))`（`tenants` 在 `run_system` 写白名单内；`tenant_settings`、Casbin、菜单的写入在建出租户后切换为 `TenantTx::run(new_tenant_id)` 的同一连接事务内完成）：建 `tenants(state=pending, plan_id, default_locale, tenant_ref=mp_tnt_…)`、`tenant_settings` 默认行、Casbin 基线策略（`mp-identity.md` §5）、三套菜单复制、`tenant_application.tenant_id`；发 Owner 邀请邮件（token 7 天，接受后创建 `tenant_staff` 账号并 `g(u, tenant_owner, tenant)`，租户 → `active`）。
- reject：`note` 必填，邮件通知申请人。

## 8. i18n 覆盖

`tenant_i18n_override(tenant_id, locale, key, value)` 的 `key` 必须在平台词条清单内，每租户每语言最多 2000 条。平台词条清单由 `@mp/web-locales` 提供，发布时写入 `platform_settings.i18n_keys`。控制台启动时 `auth.user_info` 返回 `i18n_override_etag`。`tenant.i18n_overrides.list?locale=en-US` 在当前租户的 `TenantTx` 内读取 `{locale, etag, messages}`，其中 `messages` 是从词条键到文本的映射，仅含 `page.*` 和 `labels.*`。ETag 与同一条语句返回的词条共享 PostgreSQL 快照。公开品牌接口只提供品牌资料，邮件模板由独立的通知模块管理。 [邮件模板](mp-notify.md#5-邮件模板)

## 8a. 推荐位与 auth_policy 接口

- `tenant.featured.list/set`：`PUT /featured/{slot}{host_ref?, items[{app_id, order}], expected_revision}` 写 `featured_slot`；`slot` 匹配 `^[a-z][a-z0-9_]{1,31}$`，每租户 ≤ 20 个 slot、每 slot ≤ 50 项；`items` 中的小程序必须属本租户且 `listing=listed`（下架后读取时自动过滤，不改存储）。`dist.apps.list?featured=slot` 按 `order` 返回（`mp-dist.md` §7）。
- `tenant.auth_policy.get/update`：读写 `tenant_settings.auth_policy`，校验与副作用同 §5 `auth_policy`（`user_source_default` 写入 `auth_policy.user_source`）。

## 9. 租户生命周期

[参: `services/tenant.rs` CRUD]，状态机 `state-machines.md` §5。

| 动作 | 守卫 | 副作用（同事务） |
|---|---|---|
| `admin.tenants.create` | PlatformAdmin；`tenant_ref` 唯一 | 同 §7 approve |
| Owner 接受邀请 | `pending` | → `active`；审计 |
| `admin.tenants.suspend` | PlatformSecurity 或 PlatformAdmin 发起，一律第二审批（`approval`，`mp-server.md` §14.6；state-machines §5、§8） | → `suspended`；吊销租户所有控制台刷新会话；`mp-auth` 撤销链 R7（全部 mp_user token 族）；清单返回 `MiniAppDelisted`、`dist.launch.check` 返回 `allowed=false, reason='suspended', action='keep'`；对该租户全部发布快照执行缓存失效（`mp-release.md` §11）；Webhook `app.listing_changed{reason=tenant_suspended}` 对每个 oauth_client |
| `admin.tenants.unsuspend` | PlatformSecurity 或 PlatformAdmin 发起，一律第二审批（ADR-0006） | 执行后 → `active`。已撤销的终端用户令牌需要重新授权。 |
| `admin.tenants.tombstone` | Owner 申请 + 双人审批 | → `tombstoned`；可选导出包任务；`tenant_retention` worker 90 天后：按域顺序删除 `mp_*` 所有带 tenant_id 的行、对象存储前缀 `packages/{tenant}/`、搜索索引、分析分区；审计保留 |

## 10. outbox 事件

| 事件 | 写入点 | 消费 |
|---|---|---|
| `notify: plan.changed`、`tenant.suspended`、`tenant.application.*`、`domain.verified`、`host_key.*` | 对应服务 | `mp-notify` 邮件 |
| `webhook: app.listing_changed` | suspend / unsuspend | `mp-notify` webhook |
| `analytics: TenantCreated{tenant_id, plan}` | create | 运营看板 |
| `search: delete index` | tombstone | `mp-search` 删索引 |

## 11. 配置

`TENANT_APPLICATION_CAPTCHA_PROVIDER`（`turnstile|hcaptcha|none`）、`DOMAIN_VERIFY_RESOLVERS`（默认 `1.1.1.1,8.8.8.8`）、`DOMAIN_VERIFY_TIMEOUT_MS`（5000）、`PLAN_CACHE_TTL_SECS`（60）、`TENANT_RETENTION_DAYS`（90）。

## 12. 指标

`mp_quota_check_total{quota,result}`、`mp_quota_usage{tenant,quota}`（仅前 100 租户采样）、`mp_domain_verify_total{result}`、`mp_tenant_state{state}`。

## 13. 测试点

| 层 | 用例 |
|---|---|
| L0 | `QuotaGuard::check` 边界：`used + delta == limit` 通过，`> limit` 拒绝；`None` 不限；月度 `period` 计算跨年 |
| L1 | `quota_usage` 并发 100 次 `reserve` 结果精确；`release` 不低于 0 |
| L1 | 换套餐后 60s 内缓存失效；降级套餐超量项回显 |
| L2 | 申请 → 审批 → 邀请 → Owner 激活全链路；租户 `pending` 时控制台登录 `TenantInactive` |
| L2 | suspend 双人审批：同一人审批被 `ck_two_person` 拒绝；审批通过后清单返回 `MiniAppDelisted` 且终端 token introspect `active=false` |
| L2 | DNS TXT 验证：伪造 resolver 返回 token → verified；缺失 → `txt_not_found` |
