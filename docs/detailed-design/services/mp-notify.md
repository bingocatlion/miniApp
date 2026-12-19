# mp-notify Webhook、邮件与站内通知

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §11（`mp_notify.webhook_delivery`、`mail_queue`）、§10（`oauth_client.webhook_*`）；接口 `api/catalog.md` §3 `dev.oauth_client.webhook.test`、`dev.webhooks.deliveries.list/redeliver`、§5 `admin.notifications.templates.*`、§8 Webhook 载荷与签名规则（重试 1m/5m/30m/2h/12h/24h，6 次后 `failed`，连续 50 次失败 `disabled`）。架构 §P（通知按收件人语言）、§V（开发者服务器 Webhook）。来源：[参: agent-base 设计稿 `0017_developer_webhook_*`（`ab_core.developer_webhook_endpoint/delivery`）与 `notification_outbox/inbox_item/template_version`]；签名 [参: `crates/platform/hostim-conformance/src/signature.rs` 的 `t=…,v1=…` 头格式与常量时间比较]。其余 [新]。

## 1. 职责

三种通知通道的统一出口：
1. **Webhook**：发往开发者服务器（`oauth_client.webhook_url`），面向第三方，签名、重试、禁用、重投。
2. **邮件**：控制台用户（开发者、租户成员、运营）与终端原生账号 OTP；按语言渲染模板。
3. **站内通知**：三个控制台右上角通知中心。
其他域只调用 `NotifyOutbox` 在**业务事务内**入队，从不直接发网络请求。

## 2. 模块树

```text
mp-notify/src/
  outbox.rs        NotifyOutbox trait（webhook / mail / inbox 三种 enqueue）
  catalog.rs       事件目录与收件人解析（§6）
  webhook/{sign.rs, deliverer.rs, policy.rs}   webhook_deliverer worker
  mail/{templates.rs, renderer.rs, sender.rs}   mail_sender worker；SMTP / SES 适配
  inbox.rs         站内通知 feed
  sms.rs           短信适配（原生账号 OTP；默认 noop，租户企业版接入）
  api/{dev,tenant,admin,console_inbox}.rs
```

## 3. 入队接口

```rust
pub trait NotifyOutbox: Send + Sync {
    /// 按 miniapp 的两个环境 oauth_client 的 webhook_events 订阅过滤后写 webhook_delivery；未订阅不写
    fn webhook(&self, conn: &mut PgConnection, tenant_id: Uuid, miniapp_id: Uuid, event: WebhookEvent, data: serde_json::Value) -> Result<(), RepositoryError>;
    fn mail(&self, conn: &mut PgConnection, tenant_id: Option<Uuid>, to: Recipient, template: &'static str, params: serde_json::Value) -> Result<(), RepositoryError>;
    fn inbox(&self, conn: &mut PgConnection, tenant_id: Uuid, audience: InboxAudience, kind: &'static str, params: serde_json::Value) -> Result<(), RepositoryError>;
    /// 高层：按事件目录（§6）解析收件人并同时入队 mail + inbox
    fn notify(&self, conn: &mut PgConnection, ctx: NotifyCtx, event: ConsoleEvent) -> Result<(), RepositoryError>;
}
pub enum Recipient { User(i64), Email { addr: String, locale: String } }
pub enum InboxAudience { User(i64), TenantRole(&'static str), OrgRole(Uuid, OrgRole), PlatformRole(&'static str) }
```

`webhook_delivery.event_id = uuid_v7()`（唯一，作为载荷 `event_id` 与 `X-MP-Event-Id`，接收方据此幂等）。

## 4. Webhook 投递

载荷（catalog §8）：`{event_id, event, occurred_at, tenant_ref, app_id, data{…}}`；`environment` 由 `client_id` 后缀推出并放入 `data.environment`。

签名：
```text
ts  = unix 秒
sig = hex(HMAC-SHA256(webhook_secret, ts ‖ "." ‖ raw_body))
头：X-MP-Signature: t=<ts>,v1=<sig>     X-MP-Event-Id: <event_id>     X-MP-Event: <event>     User-Agent: Owl-Webhook/1
```
`webhook_secret`：开发者在 `dev.oauth_client.update` 首次设置或变更 `webhook_url` 时平台生成 `whsec_` + base64url(32B)（前缀待登记到 `ids-time-config.md` §1）返回一次，KMS 信封加密存 `oauth_client.webhook_secret_enc`（schema §10，R3）。v1 单密钥、无双签名期（schema 只有一列）：换密钥即换 URL 配置，旧密钥立即失效；头中只有一个 `v1=`，但接收方 SDK 按"任一 v1 匹配"实现，为将来双签名留余地。`@mp/server-sdk` 校验：|now − t| ≤ 300s、常量时间比较任一 v1 [参: `signature.rs` `verify`、`constant_time_eq`]。

`webhook_deliverer` worker（租约，`mp-server.md` §8）：

1. `SELECT … FROM webhook_delivery WHERE state='pending' AND next_attempt_at <= now() ORDER BY next_attempt_at LIMIT 200 FOR UPDATE SKIP LOCKED`。
2. 按 `client_id` 分组；每 client 并发 ≤ 4、全局并发 ≤ 64（tokio 信号量）；读 `oauth_client.webhook_url`（未配置或已删除 → `state=failed, last_status=0`）。
3. URL 安全：https 必须（sandbox 允许 http）；DNS 解析结果不得落在私网 / 回环 / 链路本地 / 元数据地址（SSRF 防护，解析后按 IP 连接并携带原 Host）。
4. POST，超时 10s，载荷 ≤ 256 KiB（超出时 `data` 只保留 ref 字段），不跟随重定向。2xx → `delivered`；其他（含超时、连接错误）→ `attempts += 1`，`last_status`；`attempts < 6` → `next_attempt_at = now + schedule[attempts−1]`，`schedule = [1m, 5m, 30m, 2h, 12h, 24h]`（加 ±10% 抖动）；`attempts = 6` → `failed`。410 Gone → 立即 `failed`。
5. 禁用规则：计数单位是**每一次失败的 HTTP 尝试**（非 2xx、超时、连接错误、410 均计 1），存 `oauth_client.webhook_consecutive_failures`（schema §10），与投递状态在同一事务内 `+1`；任一次 2xx 置 0。计数达到 `WEBHOOK_DISABLE_AFTER`（50）→ `webhook_disabled_at = now`，该 client 所有 `pending` 置 `disabled`，`NotifyOutbox::webhook` 不再为其入队；开发者更新 webhook 配置（`dev.oauth_client.update`）时清零并清空 `webhook_disabled_at`；notify 组织 Admin 邮件 `webhook.disabled`。
6. 审计不写（量大）；指标见 §9。

重投 `dev.webhooks.deliveries.redeliver`：`failed|disabled|delivered` 的原行重置 `state=pending, attempts=0, next_attempt_at=now`，**沿用原 `event_id`**（`event_id UNIQUE` 不允许复制新行，且接收方需要据此幂等）；重投人记入审计。仅最近 30 天的投递可重投。
测试 `dev.oauth_client.webhook.test`：同步发送一次 `ping` 事件（不入表），返回 `{status, latency_ms, body_excerpt(≤ 512B)}`。
清理：`webhook_delivery` 按月分区，`partition_maintainer` 在分区上界早于 `now − 30d` 时整分区 drop（不区分状态，`nfr` §6）；因此可重投窗口即 30 天。

## 5. 邮件

原生账号验证码由 Auth 与挑战记录原子写入 `mp_notify.native_otp_delivery`。队列区分 email 和 sms，投递凭据有效期沿用对应挑战。使用域分离的租户子密钥和随机 nonce 做 AES-256-GCM，接收地址与验证码均放在密文内。认证数据绑定租户、挑战、投递通道和到期时间。Auth 角色只需向此通知表插入，消费者使用通知领域权限。原生验证码到期后停止投递，挑战清理时级联清除其排队任务。

`native_otp_sender` 用 Notify 领域权限与 PostgreSQL 租约选取任务。它向部署配置的邮件或短信服务各自发送 HTTPS JSON 请求，转发挑战 ID 作为 `Idempotency-Key`。接收服务应以此去重，同一个验证码的重试保持同一 ID。2xx 确认后移除任务。连接或超时错误、408、429 和 5xx 会在 15 秒、60 秒、120 秒后重试，前提是验证码仍有效。过期、无效密文、其他响应及耗尽重试的任务从队列移除。开发模式可使用 HTTP 回环地址。

在有后台 worker 的进程上同时设置 `NATIVE_OTP_EMAIL_URL`、`NATIVE_OTP_SMS_URL` 和 `NATIVE_OTP_DELIVERY_BEARER`，并沿用 Auth 的 `KMS_TENANT_KEY_WRAP_REF` 与 KMS 配置。三个投递参数均缺省时保留入队能力。接收服务接收 `POST`，HTTP 头含 `Authorization: Bearer <凭据>` 与 `Idempotency-Key`，JSON 包含 `destination`、六位字符串 `code` 与 RFC 3339 `expires_at`。接收服务应在到期前处理请求，重复 ID 返回成功回执，响应体不会被读取。

- 模板：`mp_notify.mail_template(template, locale, tenant_id, subject, body, revision)`（schema §11）。平台模板行 `tenant_id` 取 system tenant UUID（`00000000-…`，schema 默认值）；租户覆盖行 `tenant_id = 租户`，v1 只能由 PlatformAdmin 经 `admin.notifications.templates.*`（带 `X-Tenant-Id`）维护，租户无自助入口。查找顺序：(租户, 语言) → (system, 语言) → (system, `zh-CN`)。渲染：`minijinja`（自动 HTML 转义），`body` 存预编译 HTML（MJML 在管理端编译）。语言：收件人 `users.locale` → 租户 `default_locale` → `zh-CN`；缺对应语言模板回落 `zh-CN`。
- `mail_sender` worker：`mail_queue WHERE state='pending' AND next_attempt_at <= now()` 批 100；发送适配 `MailTransport` trait（`smtp`（lettre）/ `ses` / `log`（开发））；失败重试 1m/10m/1h 共 3 次后 `failed`；硬退信（5xx）直接 `failed` 并把地址写入 `mail_suppression`（Redis set，30 天）。
- 发件人：`{tenant branding.app_name 或平台名} <no-reply@{MAIL_FROM_DOMAIN}>`；租户自定义发件域名 v1 不支持。
- 汇总：同一收件人同模板 15 分钟内多条（如 `review.submitted`）合并为一封（worker 按 `(to_addr, template)` 聚合 params 列表）。

## 6. 事件目录与收件人映射

Webhook（对外，catalog §8 目录）：

| 事件 | 触发域 | data |
|---|---|---|
| `user.authorized` | mp-auth（首次 consent） | `{openid, scopes[]}` |
| `authorization.revoked` | mp-auth 撤销链 | `{openid?, reason, scope?}` |
| `user.profile.updated` | mp-dist host session / mp-auth native | `{openid, fields[]}` |
| `user.deleted` | mp-auth R2 | `{openid}` |
| `file.uploaded` | open.files.complete | `{file_ref, openid?, size, content_type}` |
| `im.message.received` | mp-im | `{openid, session_ref, message_ref, text}` |
| `review.decided` | mp-review | `{version_name, stage, decision, reason?}` |
| `release.published` | mp-release | `{version_name, version_code, ratio}` |
| `release.rolled_back` | mp-release | `{from_version_code, to_version_name, version_code}` |
| `app.listing_changed` | mp-release / mp-saas | `{listing, reason}` |
| `ping` | test | `{}` |

控制台（邮件 + 站内）：

| 事件 | 收件人 | 邮件 | 站内 |
|---|---|---|---|
| `org.pending_approval` | 租户 `tenant_admin` | ✓ | ✓ |
| `org.approved/rejected/suspended` | 组织 Owner | ✓ | ✓ |
| `member.invited` | 被邀请邮箱 | ✓ | — |
| `version.validated/invalid` | 上传者 | — | ✓ |
| `review.submitted(tenant/platform)` | 租户审核员 / 平台复核员 | ✓（汇总） | ✓ |
| `review.decided` | 提交人 + 组织 Admin | ✓ | ✓ |
| `review.overdue` | TenantAdmin / PlatformAdmin | ✓ | ✓ |
| `release.*`、`app.listing_changed` | 组织 Admin+（强制下架加 TenantAdmin） | ✓ | ✓ |
| `host_binding.requested/decided` | TenantHostAdmin / 组织 Admin | ✓ | ✓ |
| `host_key.rotated/expiring` | TenantHostAdmin | ✓ | ✓ |
| `im.push_credential_rejected` | 对应宿主名下的活跃 TenantHostAdmin | — | ✓ |
| `approval.requested` | 具备审批角色的其他人 | ✓ | ✓ |
| `tenant.application.*`、`plan.changed`、`tenant.suspended` | PlatformAdmin / TenantOwner | ✓ | ✓ |
| `webhook.disabled` | 组织 Admin | ✓ | ✓ |
| `native.otp` | 终端用户 | ✓（或短信） | — |
| `domain.verified`、`domain.issue_cert` | TenantOwner / PlatformOps | ✓ | ✓ |

收件人解析：`TenantRole(r)` → Casbin `get_users_for_role(r, dom)` [搬: `CasbinRepository::get_users_for_role`]；`OrgRole(org, min)` → `developer_member` 查询；`PlatformRole` → `"*"` 域。

## 7. 站内通知

`mp_notify.inbox_item(id, tenant_id, surface, recipient_user_id, kind, title_key, params, link, read_at, created_at)`（schema §11，不分区；`ttl_cleaner` 批删 90 天前的行）。fan-out：入队时把 `InboxAudience` 展开为 user 列表（上限 500，超出截断并记日志），`surface` 按收件人账号类型取 `dev|tenant|admin`。接口 catalog §8b：`{dev,tenant,admin}.inbox.list?unread=`、`{dev,tenant,admin}.inbox.mark_read{ids[] | all:true}`，只返回 `recipient_user_id = 当前用户 AND surface = 当前面` 的行。前端渲染：`title_key`（= `notify.{kind}`）+ params。实时推送 v1 不做：每 30s 调 `inbox.list?unread=true&page_size=1` 读 `pagination.total` 作为未读数。

`GET /api/v1/tenant/inbox` 支持 `page`、`page_size`、`sort=created_at:asc|desc` 和 `unread=true|false`。默认按创建时间和 ID 降序，`unread=false` 时列出全部。查询在同一 SQL 快照取当前页和总数，超出末页仍返回匹配总数。例如 `GET /api/v1/tenant/inbox?unread=true&page_size=1` 可取一条未读通知以及 `pagination.total`。

`POST /api/v1/tenant/inbox:mark-read` 接受 `{"ids":[23]}` 或 `{"all":true}`，响应 `data.updated` 为本次改为已读的条数。再次提交已读的 ID 返回 0，已读时间保持原值。

两个方法先经控制台鉴权和各自的 Casbin 权限校验。查询和更新同时约束已验证的租户、`tenant` 面和当前账号。服务数据库登录须有切换到 `mp_notify_app` 的授权，仓储仅在收件箱事务内使用这一角色和 RLS 租户上下文。

## 8. 配置

`MAIL_TRANSPORT`（`smtp|ses|log`）、`SMTP_URL`、`MAIL_FROM_DOMAIN`、`WEBHOOK_TIMEOUT_SECS`（10）、`WEBHOOK_MAX_CONCURRENCY`（64）、`WEBHOOK_PER_CLIENT_CONCURRENCY`（4）、`WEBHOOK_DISABLE_AFTER`（50）、`WEBHOOK_ALLOW_HTTP_SANDBOX`（true）、`KMS_WEBHOOK_WRAP_REF`、`SMS_PROVIDER`（`none`）。

原生注册与登录的 `native_registration_otp` 和 `native_login_otp` 共用 `mail_sender` 租约。启用 `MP_ROLE=worker`、`MAIL_TRANSPORT=smtp`，通过 `SMTP_URL` 配置 SMTPS 或强制 STARTTLS，通过 `MAIL_FROM_DOMAIN` 配置 `no-reply` 的发件域名。SMTP worker 使用具有 `mp_platform_app` 和 `mp_notify_worker` 成员权限的数据库登录身份。生产和预发布要求加密传输。开发及测试可以使用免认证的回环 SMTP。SMTP URL 可能包含凭据，只通过 worker 的密钥配置注入。

注册邮件按租户语言模板、系统语言模板和系统 `zh-CN` 模板回退。该邮件单独投递，使用稳定的 `Message-ID`，收到 SMTP 接受回执后记为 `sent`。过期和拒收的邮件停止投递，所有终态清除队列中的验证码明文。临时失败仅在验证码有效期允许时重试。SMTP 确认丢失时仍可能重复投递同一封邮件。

```sh
export MP_ROLE=worker
export MAIL_TRANSPORT=smtp
export MAIL_FROM_DOMAIN=example.org
# Set SMTP_URL from the worker's secret configuration before starting mp-server.
mp-server serve
```

## 9. 指标

`mp_webhook_deliveries_total{event,outcome}`、`mp_webhook_delivery_duration_seconds{event}`（名称以 `ops/observability.md` §3 为准）、`mp_webhook_pending`、`mp_webhook_disabled_clients`、`mp_mail_sent_total{template,result}`、`mp_mail_pending`、`mp_inbox_items_created_total{kind}`。

## 10. 测试点

| 层 | 用例 |
|---|---|
| L0 | 签名向量（与 `@mp/server-sdk` 共用 fixture）；双密钥轮换期两个 v1；重试时间表与抖动边界 |
| L0 | SSRF：`http://169.254.169.254`、解析到 `10.x` 的域名、IPv6 回环均拒绝 |
| L1 | `event_id UNIQUE`：同事件重复入队失败；未订阅事件不写行 |
| L2 | 本地桩服务器返回 500 → 6 次重试后 `failed`；连续 50 次失败 → `disabled` + 邮件；一次 2xx 清零 |
| L2 | redeliver 沿用原 `event_id`；接收方幂等 |
| L2 | 邮件按收件人语言渲染；缺 ja-JP 模板回落 zh-CN；15 分钟汇总 |
| L2 | 业务事务回滚时 webhook / mail / inbox 均不出现（同事务 outbox） |

## 11. 核心结构体

```rust
pub struct WebhookDelivery { pub id: i64, pub tenant_id: Uuid, pub client_id: String, pub event: String, pub event_id: Uuid,
    pub payload: serde_json::Value, pub attempts: i32, pub next_attempt_at: DateTime<Utc>, pub last_status: Option<i32>, pub state: DeliveryState }
pub enum DeliveryState { Pending, Delivered, Failed, Disabled }
pub const RETRY_SCHEDULE: [Duration; 6] = [mins(1), mins(5), mins(30), hours(2), hours(12), hours(24)];
#[async_trait] pub trait WebhookTransport: Send + Sync {    // reqwest 实现 + 测试桩
    async fn post(&self, url: &Url, resolved: IpAddr, headers: HeaderMap, body: Bytes, timeout: Duration) -> Result<u16, TransportError>;
}
#[async_trait] pub trait MailTransport: Send + Sync { async fn send(&self, msg: RenderedMail) -> Result<(), MailError>; }
```

## 12. 事务边界与失败模式

| 场景 | 处理 |
|---|---|
| 业务事务提交 | outbox 行与业务行同时可见；worker 只看到已提交行 |
| worker 发送成功但更新状态前崩溃 | 下次重发同一 `event_id`（至少一次语义）；接收方按 `X-MP-Event-Id` 去重（文档与 server-sdk 要求） |
| 开发者服务器慢（> 10s） | 视为失败重试；per-client 并发上限防止单个慢端点占满全局并发 |
| 邮件服务商不可用 | `mail_queue` 积压，告警 `mp_mail_pending > 1000`；不影响业务 |
| KMS 不可用（取 webhook 密钥） | 本轮跳过该 client，不计 attempts |
