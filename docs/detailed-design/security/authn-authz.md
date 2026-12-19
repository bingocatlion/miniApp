# 认证、授权、密钥与会话

> 版本 v0.1 · 2026-10-29。主体表来自架构 Y 节，角色来自 E 节，token 规则来自 V 节；错误码见 `_conventions/error-codes.md`；表结构见 `db/schema.md` §1、§4、§10。
> [参: `docs/agent-base/detailed-design/security/authn-authz.md`（主体矩阵、token 格式、KMS 层级、轮换 runbook）、`adr/0003-authentication-sessions-devices-workload.md`、`adr/0004-kms-and-secrets.md`] [搬: `crates/backend/src/services/auth.rs`、`middleware/auth.rs`、`casbin/model.conf`、`api/casbin.rs`]。

## 1. 主体 × 凭据矩阵

| 主体 | 入口 / aud | 凭据 | 生命周期（默认值） | 存储 | 撤销 |
|---|---|---|---|---|---|
| 开发者（`users.account_kind=developer`） | `/api/v1/dev`，aud `mp-dev` | 邮箱 + 口令（argon2id）→ JWT access + 不透明 refresh `mpcr_`；`Claims` 字段见 `services/mp-identity.md` §3（`iss, jti, sub, uid, tenant_id, aud, kind, sid, mfa, token_type, iat, exp`） | access 1h；refresh 7d；无空闲限制 | 前端内存 + `localStorage`（D18 首版）；服务端 `mp_identity.console_session` 与 `mp_identity.console_refresh_token` | `auth.logout` 吊销当前会话；改密吊销其他会话；refresh 轮换 |
| 租户人员（`tenant_staff`） | `/api/v1/tenant`，aud `mp-tenant`；租户自定义域名登录 | 同上；Owner / Admin 强制 TOTP | access 1h；refresh 空闲 2h、绝对 12h | 同上 | 同上 + TenantOwner 可踢出成员 |
| 平台运营（`operator`） | `/api/v1/admin`，aud `mp-ops`；企业网入口 | 同上；全员强制 TOTP；高危动作 step-up | access 30 分钟；空闲 30 分钟；绝对 8h | 同上 | PlatformAdmin 禁用账号；`UserDisabled`（1200） |
| 终端用户（`mp_auth.mp_user`） | `/oauth2/*`，`/v1/open/*` | 设备会话（`device_key` Ed25519，私钥在系统安全存储）+ 宿主映射 `host_user_token` 或原生账号（手机 / 邮箱 + 口令 / OTP）；每小程序一族 `mpat_` / `mprt_` | 设备会话 `mpdv_` 24h（到期由设备私钥静默重建）；`mpat_` 15 分钟；`mprt_` 30 天滑动 / 90 天上限（仅 `offline_access`）；`host_user_token` 默认 7 天（`ttl` ≤ 30d） | 端侧安全存储；服务端只存 SHA-256 | consent 撤销 / 设备吊销 / 宿主 `host_sessions.revoke` / 用户删除 → 族吊销 ≤ 5s |
| 宿主 App 服务端 | `/v1/dist`（header） | `X-Host-Key` + `X-Host-Ts` + `X-Host-Sign`，规范串与算法见 `services/mp-identity.md` §9，`sign_key = HKDF(secret)` [参: `hostim-conformance/src/signature.rs`] | 无会话；窗口 ±300s；重放缓存 600s；key 不过期（可设 `expires_at`） | `host_app_key.sign_key_enc`（KMS）+ `secret_hash`（argon2id，人工校验）；明文仅创建时返回 | `rotating` 7 天宽限 → `revoked`；Security 立即 `revoked` |
| 宿主终端（dimina 清单 GET） | `/v1/dist/apps/{appId}/manifest`（query） | 清单令牌 `mt=mpmt_…`（R26），绑定 host_app + 设备；`ts&sign` 可选、不校验 | 30 天；到期前 7 天轮换，新旧并存 7 天 | `mp_dist.manifest_token.token_hash` | 设备吊销 / 重注册 / 宿主封禁时吊销 |
| 启动票据 | SDK 本地桥调用（R28） | `mplt_`，`dist.launch.check` 签发，绑定 miniapp + 设备 | 24h | `mp_dist.launch_ticket` + SDK 本地 | 过期即失效 |
| 开发者服务器 | `/oauth2/token`、`/introspect`、`/revoke`、`/v1/open`（client token） | `client_secret_basic` / `client_secret_post` / `private_key_jwt`（企业版）；`client_credentials` → client token | client token 1h；`client_secret` 无期限（建议 180 天轮换） | `oauth_client.secret_hash`；`jwks` | `dev.oauth_client.secret.rotate`（立即生效，无宽限：schema 只存一个 hash） |
| 开发者业务后端（兼容） | `/v1/dist/auth/code2session` | `app_id` + `app_secret` | code 60s 一次性 | `miniapp.app_secret_hash` | `dev.apps.secret.rotate` |
| worker / 定时任务 | 进程内 | `CRON_AUTH_TOKEN` 注入系统管理员上下文 [搬: `middleware/auth.rs`] | 进程生命周期 | 环境变量（K8s Secret） | 换值重启 |
| 内部健康 / metrics | `/api/v1/health/*`、`/metrics` | 网络层（内网 / NetworkPolicy） | — | — | — |

规则：三个 aud 的 JWT 密钥分离（`JWT_SECRET_DEV / TENANT / OPS`），任意一面的 token 在其他面一律 `TokenInvalid`（1102）；控制台 token 与终端用户 token 格式不同（JWT vs `mpat_` 前缀不透明），不可互换。

## 2. token 格式

| token | 格式 | 服务端存储 | 校验 |
|---|---|---|---|
| 控制台 access | JWT HS256，claims 见 `services/mp-identity.md` §3（`sub` = `mp_usr_` ref，`sid` = `mp_identity.console_session.id`） | JWT 签发后通过持久会话检查吊销状态 | 签名 + aud + exp + 会话有效 |
| 控制台 refresh | 32 字节 CSPRNG base64url，前缀 `mpcr_` | `mp_identity.console_refresh_token.token_hash` | 单飞刷新；重用 → 该会话吊销 |
| `mpat_` | 32 字节 CSPRNG，前缀 `mpat_` | `mp_auth.access_token(token_hash PK, kind, scopes, refresh_family_id, generation)` | hash 查表；`revoked_at IS NULL`；`expires_at` |
| `mprt_` | 同上，前缀 `mprt_` | `mp_auth.refresh_token(token_hash, family_id, generation, used_at)` | `used_at IS NULL` 否则整族 `revoked(reason=reuse)` |
| `id_token` | JWT RS256，`kid` 来自 `signing_key`，`iss` = 租户 issuer（`auth_issuer` 自定义域名或 `https://auth.{tenant_ref}.{PLATFORM_AUTH_BASE_DOMAIN}`），claims 见 `services/mp-auth.md` §9，`exp` 15 分钟 | 不存 | 开发者用 JWKS 本地验签 |
| client token | `mpat_`，`kind='client'`，`user_id NULL` | 同 `access_token` | 同上 |
| 设备会话 token | `mpdv_` 前缀不透明 | `mp_auth.device_session.token_hash`（24h） | `Authorization: Device <token>` |
| 清单令牌 | `mpmt_` 前缀不透明 | `mp_dist.manifest_token.token_hash`（30 天） | query `mt` |
| 启动票据 | `mplt_` 前缀不透明 | `mp_dist.launch_ticket.ticket_hash`（24h） | SDK 本地反查 appId |
| 授权码 | 32 字节，前缀 `mpac_` | `authorization_code.code_hash`，`ck_code_ttl ≤ 60s` | S256 PKCE；一次性 |

## 3. Casbin 模型

[搬: `crates/backend/casbin/model.conf`]，域 = 租户：

```ini
[request_definition]
r = sub, dom, obj, act
[policy_definition]
p = sub, dom, obj, act
[role_definition]
g = _, _, _
[policy_effect]
e = some(where (p.eft == allow))
[matchers]
m = g(r.sub, p.sub, r.dom) && (r.dom == p.dom || p.dom == "*") && keyMatch2(r.obj, p.obj) && regexMatch(r.act, p.act)
```

命名：

| 元素 | 规则 | 例 |
|---|---|---|
| `sub`（用户） | `u:{users.id}` | `u:1024` |
| `sub`（角色） | snake_case 角色 id | `developer_account`、`tenant_reviewer`、`platform_ops` |
| `dom` | 租户 UUID 字符串（schema §1 R14）；平台角色 `*` | `0192…` |
| `obj` | 完整方法 ID | `dev.releases.create` |
| `act` | 固定 `call` | `call` |
| `g` | 用户→角色 `g, u:{id}, <role>, <dom>`；角色继承 `g, <role>, <被继承角色>, <dom>` | `g, u:1024, tenant_admin, 0192…` |

权限码 = 方法 ID（`catalog.md` 规则），因此 `p` 行由 `docs/product/permissions.json` 生成：每个方法 ID 展开为 `p, <role>, <dom>, <method_id>, call`（下表的前缀写法由生成器展开为具体方法 ID，`p` 行不含通配）；命名与 `services/mp-identity.md` §5 一致；`scripts/dd/product-check.mjs` [参] 校验每个方法 ID 至少有一个角色。

开发者面：Casbin 中每个开发者只有 `developer_account` 角色（其 `p` 行覆盖全部 `dev.*`）；组织内角色（owner/admin/editor/viewer）不进 Casbin，由 `require_org_role` 按 §4 的 `developer_*` 行判定（`services/mp-developer.md` §4），因为同一用户在不同组织角色不同，单个 Casbin 域无法表达。

## 4. 角色 → 策略种子

| 角色 | dom | 允许的方法前缀（`p` 行） |
|---|---|---|
| `developer_account`（唯一的开发者 Casbin 角色） | tenant | 全部 `dev.*`、`auth.*`；以下 `developer_*` 四行是 `require_org_role` 的组织角色最小权限表，不写入 Casbin |
| `developer_viewer` | tenant | `dev.orgs.(list\|get)`、`dev.apps.(list\|get)`、`dev.versions.(list\|get)`、`dev.reviews.get`、`dev.releases.list`、`dev.analytics.query`、`dev.search` |
| `developer_editor` | tenant | viewer + `dev.apps.(create\|update)`、`dev.apps.i18n.put`、`dev.apps.capabilities.request`、`dev.versions.(upload\|download\|submit_review\|withdraw)` |
| `developer_admin` | tenant | editor + `dev.members.(list\|invite\|change_role\|remove)`（不得授 admin）、`dev.orgs.update`、`dev.apps.secret.rotate`、`dev.apps.host_bindings.*`、`dev.releases.(create\|rollout\|rollback)`、`dev.apps.(delist\|relist)`、`dev.oauth_client.*`、`dev.webhooks.*`、`dev.authorizations.*`、`dev.files.*`、`dev.usage.get` |
| `developer_owner` | tenant | admin + `dev.members.change_role`（授 admin）、`dev.orgs.(transfer_ownership\|delete)`、`dev.apps.delete` |
| `end_user` | —（不入 Casbin） | 仅 `/oauth2`、`/v1/open` 由 scope 判定 |
| `tenant_auditor` | tenant | `tenant.dashboard.get`、`tenant.search`、`tenant.analytics.(query\|export)`、`tenant.audit.(list\|export)`（与 catalog `TenantAuditor+` 一致；`tenant.apps/developer_orgs/host_apps/users.*` 在 catalog 中为 TenantAdmin，不授予） |
| `tenant_host_admin` | tenant | auditor + `tenant.host_apps.keys.*`、`tenant.host_bindings.*`、`tenant.host_apps.push_credentials.*`（限 `host_app_admin` 中自己负责的 host，§5 第 5 步） |
| `tenant_reviewer` | tenant | auditor + `tenant.reviews.(list\|get\|claim\|release\|decide)`、`tenant.review_templates.(list\|get)`（审核单详情自带小程序与版本信息） |
| `tenant_admin` | tenant | auditor + host_admin + reviewer + `tenant.host_apps.*`、`tenant.developer_orgs.*`、`tenant.apps.*`、`tenant.apps.capabilities.decide`、`tenant.review_templates.*`、`tenant.users.*`、`tenant.settings.(get\|update)`、`tenant.i18n_overrides.*`、`tenant.members.(list\|add\|change_role\|remove)`（不得任免 admin）、`tenant.usage.get` |
| `tenant_owner` | tenant | admin + `tenant.settings.update`（`review_mode_override`）、`tenant.domains.*`、`tenant.members.change_role`（任免 admin）。租户 tombstone 由 TenantOwner 调 `tenant.tombstone.request` 生成审批，平台双人审批后执行 `admin.tenants.tombstone` |
| `platform_auditor` | `*` | `admin.audit.(list\|export)`、`admin.analytics.query`、`admin.approvals.list` |
| `platform_reviewer` | `*` | `admin.reviews.(list\|claim\|release\|decide)`、`admin.apps.(list\|get)` |
| `platform_finance` | `*` | `admin.plans.*`、`admin.tenants.plan.set` |
| `platform_security` | `*` | `admin.apps.(list\|get\|force_offline\|suspend\|restore)`、`admin.developer_orgs.list`（只读访问依 ADR-0006 补齐）、`admin.developer_orgs.(suspend\|unsuspend)`、`admin.tenants.(suspend\|unsuspend)`（经第二审批，state-machines §5）、`admin.audit.*`、`admin.approvals.*`。跨租户立即吊销 Host Key 用 `admin.host_apps.keys.revoke`（state-machines §6） |
| `platform_ops` | `*` | `admin.domains.*`、`admin.signing_keys.*`、`admin.search.indexes.*`、`admin.analytics.backend.*`、`admin.system.*` |
| `platform_admin` | `*` | 以上全部 + `admin.tenants.*`、`admin.tenant_applications.*`、`admin.users.*`、`admin.policies.*`、`admin.roles.*`、`admin.menus.*`、`admin.scopes.*`、`admin.i18n.messages.*`、`admin.notifications.templates.*`；高危项走 §7 审批 |

`admin.policies.*` 只能改 `tenant_*` / `developer_*` 的自定义追加策略，种子策略只读（CI 从 `permissions.json` 重新生成，手改失效）。

## 5. 授权判定顺序

每个请求在 `Casbin` 中间件与服务层共同完成，任一步拒绝即返回，不继续：

| 步 | 检查 | 失败码 |
|---|---|---|
| 1 面匹配 | 路径前缀 ↔ `aud`；分发面签名或清单令牌；开放面 Bearer 前缀 | 1102 / 3400 / 3401 / 3404 |
| 2 租户状态 | `TenantContext.tenant_status`：`pending` → 1303；`suspended` → 1301；分发面按路由策略：`launch.check` 200 `allowed=false`、清单 3301（ADR-0003）；`tombstoned` → 1300 | |
| 3 套餐配额 | 创建类动作对照 `tenant_plan.*` 与 `quota_usage` | 1304 |
| 4 Casbin | `enforce(sub, dom, obj, act)` | 1103 |
| 5 资源归属 | 开发者：`miniapp.org_id ∈ 我的组织且组织角色 ≥ 要求`；租户：资源 `tenant_id = ctx.tenant_id`（RLS 兜底）；`tenant_host_admin`：`host_app_id ∈ 我负责的 host`；运营：`X-Tenant-Id` 仅 system tenant 可用 | 1103 / 1302 |
| 6 附加条件 | 非本人审核（3202）；已 claim（3204）；第二审批人 ≠ 申请人（3902）；状态守卫（3103）；开放 API scope（3419）；capability（3004） | 对应码 |

开放 API 的判定：token 有效 → `kind` 匹配（user / client）→ scope 包含 → `consent.revoked_at IS NULL` → 资源归属（`openid` 属于该 `client_id` 对应 miniapp）。

## 6. 密钥管理

| 密钥 | 位置 | 用途 | 轮换（默认值） | 影响 |
|---|---|---|---|---|
| `JWT_SECRET_DEV / TENANT / OPS` | K8s Secret（external-secrets 同步） | 控制台 JWT HS256 | 90 天；双密钥期 1h（新签旧验） | 轮换后旧 access 最长 1h 失效，refresh 不受影响 |
| `OAUTH_SIGNING_KEY_REF` → `signing_key(kid)` | KMS 非对称 RSA-2048 / ES256；`tenant_id NULL` 为平台默认，企业版每租户一把 | `id_token` 签名、JWKS | 每 90 天：T-7d 生成 `next` 并发布 JWKS → T 原子切换（next → `current`，旧 current → `retired`）→ `retired` 在 JWKS 保留到 T+7d 后移除（state-machines §7、`services/mp-auth.md` §12） | 开发者 JWKS 缓存 ≤ 10 分钟 |
| 签名密钥紧急轮换 | 同上 | 泄露 | `admin.signing_keys.rotate{emergency}` + 第二审批；立即 next → current，泄露的旧 key 立即移出 JWKS（不保留验签期） | SEV2 |
| Host Key secret | `host_app_key.sign_key_enc`（KMS）+ `secret_hash`；明文只返回一次 | HMAC 派生 | 租户自助 `tenant.host_apps.keys.rotate`：新 `active`、旧 `rotating` 7 天 | 宿主 App 发版周期内完成 |
| `app_secret` | `miniapp.app_secret_hash` | `code2session` | 自助；无宽限（兼容路径不建议长期使用） | 开发者后端重配 |
| `client_secret` | `oauth_client.secret_hash` | token 端点 | 自助；立即生效无宽限 | 开发者服务器重配 |
| webhook secret | `oauth_client.webhook_secret_enc`（KMS） | `X-MP-Signature` | 更换 `webhook_url` 时重新生成；v1 无双签名期 | 开发者同步更新 |
| 清单令牌 `mpmt_` | `manifest_token.token_hash` | 清单 GET | 30 天，提前 7 天轮换并存 | SDK 自动 |
| `CDN_SIGN_KEY_REF` | KMS | 签名 URL | 180 天；双 key 10 分钟重叠（= URL TTL） | — |
| `tenant_key`（HMAC 派生 openid / device_hash） | KMS 派生，每租户 | 稳定映射 | **不轮换**（轮换会改变 openid）；泄露时只能迁移租户 | — |
| 日志 HMAC key（类 B） | 环境变量 | `tenant_hash` 等 | 季度 | 跨季度哈希不可比对 |
| TOTP 密钥 | `users.mfa_secret_enc`（KMS 信封） | MFA | 用户重新 enroll | — |
| DB / Redis / S3 凭据 | K8s Secret（引导凭据） | 连接 | 180 天 | 滚动重启 |

轮换 runbook [参: agent-base authn-authz §7]：申请（高危项第二审批）→ 写新版本（状态 rotating）→ 重叠窗口"新签旧验"→ 探活（签发 / 验签成功率 ≥ 99.9%，1h）→ 吊销旧版 → 验证泄漏扫描零命中；疑似泄露跳过重叠窗口，SEV2。

## 7. 会话策略与 MFA step-up

| 面 | 空闲 | 绝对 | 并发会话 | MFA |
|---|---|---|---|---|
| dev | 无 | refresh 7d | 10 默认值 | 任一组织 Owner 强制；其他可选 |
| tenant | 2h | 12h | 5 | Owner / Admin 强制；`force_mfa_roles` 可扩展 |
| ops | 30 分钟 | 8h | 2 | 全员强制 |
| 终端用户 | `mprt_` 30d 滑动 | 90d | 每用户 10 设备 默认值（`tenant_plan.max_devices_per_user`，超限 `DeviceLimitExceeded` 1206） | 原生账号可选 OTP |

MFA step-up（5 分钟内需重新 TOTP，`MfaRequired` 1104 带 `challenge_id`，机制见 `services/mp-identity.md` §4）的敏感动作清单：`tenant.host_apps.keys.(create|rotate|revoke)`、`tenant.settings.update`（审核模式 / auth_policy）、`tenant.domains.*`、`tenant.members.change_role`、`dev.apps.secret.rotate`、`dev.oauth_client.secret.rotate`、`dev.orgs.transfer_ownership`、`admin.*` 全部写操作、`admin.approvals.approve`。

第二审批（`approval`，SM §8）动作：平台强制下架、封禁租户、封禁开发者组织（跨租户）、租户 tombstone、签名密钥紧急轮换、分析后端切换。审批人角色 = 申请人同级或 PlatformAdmin，且 `approved_by ≠ requested_by`。

## 8. 审计要求（按动作类）

| 类 | 动作 | `audit_log` 必填 | 保留 |
|---|---|---|---|
| AUTH | 登录成功 / 失败、MFA、刷新、登出、锁定 | `actor_id`、`ip`、`ua`、`outcome`；失败原因只记码 | 365d |
| ADMIN | 角色 / 策略 / 菜单 / 套餐 / 设置变更 | `before`、`after`、`request_id` | 365d |
| STATE | 所有状态机转换（版本、审核、发布、上下架、租户、宿主 key） | `resource_ref`、`from`、`to`、`reason` | 365d |
| SECRET | 密钥创建 / 轮换 / 吊销 | 仅 key id 与掩码，**不记明文** | 365d |
| PII | `pii.reveal`（phone/email）、用户导出 / 删除 | `openid_hash`、scope、`client_id` | 365d |
| APPROVAL | 申请 / 批准 / 拒绝 / 执行 | `approval_id`、两名 actor | `audit_log` 行按 `audit_retention_days`；`mp_audit.approval` 行永久保留（随租户删除） |
| DIST | 签名失败、清单令牌无效、Host Key 吊销后调用 | 不写 `audit_log`（量大）：指标 `mp_host_signature_failures_total` + 日志（失败 100%、成功采样 1%） | 日志 90d |
| OAUTH | code 重放、refresh 重用、consent 撤销 | `client_id`、`family_id` | 365d |

审计写入与业务同事务（`mp_audit.audit_log`，worker 角色跨租户可读）；`AUDIT_BACKEND=file|quickwit` 时异步镜像但 DB 行仍为权威。

写入审计前递归检查快照与详情中的字段名和字符串。敏感字段值、九类平台令牌和 PEM 私钥会替换为 `[REDACTED]`。对标识符、状态和密钥引用保留可追溯信息。数据库的 `AuditWriter`、兼容数据库写入器、文件 JSONL 与 Quickwit NDJSON 共享同一脱敏规则。
