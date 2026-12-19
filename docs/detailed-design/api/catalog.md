# API 清单（catalog）

> 单源。`docs/contracts/catalog.json` 由本文件生成（P1 生成器），再生成 Rust 路由骨架、`mp-sdk-core::management` 方法、TS 类型、权限码、OpenAPI。每行：方法 ID、HTTP、角色（`permissions.json`）、幂等、关键载荷。信封与分页见 `_conventions/api-conventions.md`。DTO 字段用 snake_case；对外 ref 用前缀 id。

权限码规则：`<surface>.<resource>.<action>`，与方法 ID 相同；前端按钮码 = 方法 ID。

角色简写：`X+` 表示 X 及以上。开发者面顺序 Viewer < Editor < Admin < Owner。租户面 `TenantAuditor+` = TenantAuditor、TenantHostAdmin、TenantReviewer、TenantAdmin、TenantOwner 全部五个租户角色；`TenantAdmin` 列也包含 TenantOwner。仅 Owner 可做的子条件（授予 admin、任免 TenantAdmin）写在 `permissions.json` 的 `conditions` 字段。

## 1. 公开面 `/api/v1/public`（匿名）

| 方法 ID | HTTP | 载荷 | 说明 |
|---|---|---|---|
| `public.tenant_applications.create` | `POST /tenant-applications` | `{company, contact_name, contact_email, contact_phone?, plan_id?, note?, captcha}` | 官网租户申请 |
| `public.tenant_branding.get` | `GET /tenant-branding?domain=` | → `{tenant_ref, name, logo_url, primary_color, locales[], auth_issuer}` | 租户平台启动。`locales` 的第一项是租户默认语言。 |
| `public.announcements.list` | `GET /announcements` | 分页 | 官网公告 |
| `public.locales.get` | `GET /locales` | → `{supported[], default}` | |

官网通过 `GET /api/v1/public/locales` 获取平台提供的语言。公告分页示例为 `GET /api/v1/public/announcements?page=1&page_size=10`。默认按发布时间倒序返回有效公告，并在信封中提供 `pagination.total_pages`。

## 2. 认证（三面共用，aud 由路径决定）`/api/v1/{dev,tenant,admin}/auth` [搬: `api/auth.rs`]

| 方法 ID | HTTP | 载荷 | 说明 |
|---|---|---|---|
| `auth.login` | `POST /auth/login` | `{username, password, captcha?, totp?}` → `{access_token, refresh_token, expires_in, user}`；`MfaRequired` 时 `details.challenge_id` | 登录限流 [搬] |
| `auth.register` | `POST /auth/register`（仅 dev） | `{email, password, display_name, locale, tenant_invite?}` | 邮件验证 |
| `auth.verify_email` | `POST /auth/verify-email` | `{token}` | |
| `auth.refresh` | `POST /auth/refresh` | `{refresh_token}` | 单飞 |
| `auth.logout` | `POST /auth/logout` | — | 吊销会话 [搬: `auth_refresh_sessions`] |
| `auth.mfa.enroll`、`auth.mfa.verify`、`auth.mfa.disable` | `POST /auth/mfa:enroll`、`POST /auth/mfa:verify`、`POST /auth/mfa:disable` | TOTP | Owner/Admin/运营强制 |
| `auth.password.change` | `POST /auth/password:change` | `{old, new}` | 修改当前账号口令，保留当前会话 |
| `auth.password.reset` | `POST /auth/password:reset` | | |
| `auth.user_info` | `GET /user/info` | → `{user_ref, username, roles[], buttons[], home_path, locale, orgs[{org_ref, name, my_role}], i18n_override_etag?}`；开发者面 `buttons[]` 是该账号可调用的全部 `dev.*` 方法 ID，按组织的按钮可见性再按 `orgs[].my_role` 与方法最低角色过滤 [搬: `api/user.rs`] | 前端 `AuthUserDTO`；租户面带 `i18n_override_etag`，变化时前端重拉覆盖词条 |
| `auth.menu` | `GET /menu/user` | → 菜单树 [搬: `api/menu`] | 动态路由 |

`auth.mfa.enroll` 接受空请求体或 `{}`，通过 `data` 返回 `challenge_id`、`otpauth_uri`、`recovery_codes[]` 和 `expires_in`（600 秒）。响应声明 `Cache-Control: no-store`。登记资料绑定当前登录会话，后续验证使用返回的 `challenge_id`。

确认登记时，`auth.mfa.verify` 接收当前会话的 Bearer 凭据和 `{challenge_id, totp}`，返回 `{access_token, expires_in}`。新访问令牌使用同一会话 ID，并以 `mfa=true` 替换旧访问令牌。挑战过期、验证码校验失败或累计失败五次时返回 1104。验证响应声明 `Cache-Control: no-store`。

完成口令登录时，客户端在同一控制台面发送不带 Bearer 凭据的 `auth.mfa.verify`。使用 1104 响应中的 `challenge_id`，提交 `{challenge_id, totp}` 或 `{challenge_id, recovery_code}`，成功响应的 `data` 与 `auth.login` 一致。恢复码与新会话一起提交，一次使用后失效。

`auth.mfa.disable` 接收当前会话的 Bearer 凭据和 `{password, totp}`，成功返回 `{access_token, expires_in}`。新令牌使用原会话 ID 和 `mfa=false`。运营账号、租户 Owner 和活跃开发组织 Owner 返回 1103。响应声明 `Cache-Control: no-store`。

## 3. 开发者面 `/api/v1/dev`

| 方法 ID | HTTP | 角色 | 幂等 | 载荷 |
|---|---|---|---|---|
| `dev.orgs.create` | `POST /orgs` | DeveloperAccount | ✓ | `{name, tenant_ref, profile}` → org；状态 `pending` 待租户入驻审批 |
| `dev.orgs.list`、`dev.orgs.get` | `GET /orgs`、`/orgs/{org}` | 成员 | | |
| `dev.orgs.update` | `PATCH /orgs/{org}` | Admin+ | ✓ | `{name?, profile?, expected_revision}` |
| `dev.orgs.transfer_ownership` | `POST /orgs/{org}:transfer-ownership` | Owner | ✓ | `{to_user_ref}` |
| `dev.orgs.delete` | `DELETE /orgs/{org}` | Owner | ✓ | 无活动小程序 |
| `dev.members.list`、`dev.members.invite`、`dev.members.change_role`、`dev.members.remove` | `GET /orgs/{org}/members`、`POST /orgs/{org}/invites`、`PATCH /members/{id}`、`DELETE /members/{id}` | Admin+（授 admin 仅 Owner） | ✓ | 邀请 `{email, role}` 7 天 |
| `dev.invites.accept` | `POST /invites:accept` | 任意登录 | ✓ | `{token}` |
| `dev.apps.create` | `POST /orgs/{org}/apps` | Editor+ | ✓ | `{name, category, description, icon_file_id?, app_alias?, i18n?{locale:{name,description}}}` → `{app_id, app_secret}`（secret 仅此一次） |
| `dev.apps.list`、`dev.apps.get` | `GET /apps?org=`、`GET /apps/{app}` | Viewer+ / Editor+ | ✓ | |
| `dev.apps.update` | `PATCH /apps/{app}` | Editor+ | ✓ | `{name?, description?, icon_file_id?, category?, expected_revision}` → `{app_id, name, description?, icon_file_id?, category?, revision}` |
| `dev.apps.delete` | `DELETE /apps/{app}` | Owner | ✓ | |
| `dev.apps.i18n.put` | `PUT /apps/{app}/i18n/{locale}` | Editor+ | ✓ | 套餐 `max_locales` |
| `dev.apps.secret.rotate` | `POST /apps/{app}/secret:rotate` | Admin+ | ✓ | → `{app_secret}` |
| `dev.apps.capabilities.request` | `POST /apps/{app}/capabilities:request` | Editor+ | ✓ | `{capabilities[], scopes[], purpose}` 随下一次审核确认 |
| `dev.apps.host_bindings.request`、`dev.apps.host_bindings.list` | `POST /apps/{app}/host-bindings`、`GET /apps/{app}/host-bindings` | Admin+ | ✓ | `{host_ref}` 待租户批准 |
| `dev.versions.upload` | `POST /apps/{app}/versions`（multipart：`package` zip、`version_name`、`release_notes`、`declared_capabilities[]`、`declared_scopes[]`） | Editor+ | ✓（`request_id` 表单字段） | 单请求上传，包 ≤ 20 MB 时用；异步校验；响应 `{version_ref, state:'validating'}` |
| `dev.versions.upload_sessions.create` | `POST /apps/{app}/version-uploads` | Editor+ | ✓ | `{version_name, size, sha256, release_notes?, declared_capabilities[], declared_scopes[]}` → `{upload_ref, part_size, parts[{n,url}]}`；复用 `mp_file.upload_session` |
| `dev.versions.upload_sessions.complete` | `POST /version-uploads/{upload}:complete` | Editor+ | ✓ | `{etags[]}` → `{version_ref, state:'validating'}` |
| `dev.versions.upload_sessions.abort` | `POST /version-uploads/{upload}:abort` | Editor+ | ✓ | |
| `dev.versions.list`、`dev.versions.get` | `GET /apps/{app}/versions`、`GET /versions/{ver}` | Viewer+ | | `get` 含 `scan_report`、`package{pages,subpackages,sizes}` |
| `dev.versions.download` | `GET /versions/{ver}/package` | Editor+ | | 302 签名 URL |
| `dev.versions.submit_review` | `POST /versions/{ver}:submit-review` | Editor+ | ✓ | `{expected_revision}` |
| `dev.versions.withdraw` | `POST /versions/{ver}:withdraw` | Editor+ | ✓ | 条件：提交人本人，或 Admin+ |
| `dev.reviews.get` | `GET /versions/{ver}/reviews` | Viewer+ | | 两级结果与原因 |
| `dev.releases.create` | `POST /apps/{app}/releases` | Admin+ | ✓ | `{version_ref, ratio, note?, expected_revision}` → 发布记录与应用修订，见 §11 |
| `dev.releases.rollout` | `POST /releases/{rel}:rollout` | Admin+ | ✓ | `{ratio}` → 当前发布与应用修订，见 §13 |
| `dev.releases.rollback` | `POST /apps/{app}/releases:rollback` | Admin+ | ✓ | `{to_version_ref?}` → 新稳定发布与应用修订，见 §14 |
| `dev.releases.list` | `GET /apps/{app}/releases?limit&release_cursor&event_cursor` | Viewer+ | | 发布及事件分别按游标分页，见 §13 |
| `dev.apps.delist`、`dev.apps.relist` | `POST /apps/{app}:delist`、`POST /apps/{app}:relist` | Admin+ | ✓ | `{reason}` |
| `dev.oauth_client.get`、`dev.oauth_client.update` | `GET /apps/{app}/oauth-client?env=`、`PATCH /apps/{app}/oauth-client?env=` | Admin+ | ✓ | `{redirect_uris[], token_endpoint_auth_method, jwks?, allowed_domains{request[],upload[],download[],socket[]}, ip_allowlist[], webhook_url?, webhook_events[], expected_revision}` |
| `dev.oauth_client.secret.rotate` | `POST /apps/{app}/oauth-client:rotate-secret?env=` | Admin+ | ✓ | → `{client_secret}` |
| `dev.oauth_client.webhook.test` | `POST /apps/{app}/oauth-client:test-webhook` | Admin+ | | 发 `ping` |
| `dev.webhooks.deliveries.list`、`dev.webhooks.deliveries.redeliver` | `GET /apps/{app}/webhook-deliveries`、`POST /webhook-deliveries/{id}:redeliver` | Admin+ | ✓ | |
| `dev.authorizations.stats`、`dev.authorizations.list` | `GET /apps/{app}/authorizations/stats`、`GET /apps/{app}/authorizations?openid=` | Admin+ | | 授权用户数、scope 分布、按 openid 查 |
| `dev.analytics.query` | `GET /apps/{app}/analytics/{metric}?from=&to=&group_by=host_app\|version\|day` | Viewer+ | | metric ∈ dau,mau,launches,update_funnel,version_distribution,retention |
| `dev.files.list`、`dev.files.delete` | `GET /apps/{app}/files`、`DELETE /files/{file}` | Admin+ | ✓ | 用户上传文件管理（元数据，不含内容） |
| `dev.search` | `GET /search?q=&type=apps\|versions&page=&page_size=` | Viewer+ | | 当前账号可访问的组织，DTO 见 §10 |
| `dev.usage.get` | `GET /orgs/{org}/usage` | Admin+ | | 配额用量 |

## 4. 租户面 `/api/v1/tenant`

| 方法 ID | HTTP | 角色 | 幂等 | 载荷 |
|---|---|---|---|---|
| `tenant.dashboard.get` | `GET /dashboard` | TenantAuditor+ | | 汇总 |
| `tenant.host_apps.list`、`tenant.host_apps.get` | `GET /host-apps`、`GET /host-apps/{host}` | TenantHostAdmin+（TenantHostAdmin 只见 `host_app_admin` 名下的 App） | | |
| `tenant.host_apps.create`、`tenant.host_apps.update`、`tenant.host_apps.suspend`、`tenant.host_apps.unsuspend` | `POST /host-apps`、`PATCH /host-apps/{host}`、`POST /host-apps/{host}:suspend`、`POST /host-apps/{host}:unsuspend` | TenantAdmin | ✓ | `{name, platforms[], bundle_ids, user_source}` |
| `tenant.host_apps.keys.create`、`tenant.host_apps.keys.rotate`、`tenant.host_apps.keys.revoke`、`tenant.host_apps.keys.list` | `POST /host-apps/{host}/keys`、`POST /host-apps/{host}/keys:rotate`、`DELETE /keys/{key}`、`GET /host-apps/{host}/keys` | TenantAdmin / TenantHostAdmin | ✓ | → `{host_key, secret}`（一次） |
| `tenant.host_bindings.list`、`tenant.host_bindings.decide` | `GET /host-bindings?state=`、`POST /host-bindings/{id}:decide` | TenantHostAdmin+ | ✓ | `{decision, reason?}` |
| `tenant.developer_orgs.list`、`tenant.developer_orgs.get`、`tenant.developer_orgs.approve`、`tenant.developer_orgs.suspend`、`tenant.developer_orgs.unsuspend` | `GET /developer-orgs`、`GET /developer-orgs/{org}`、`POST /developer-orgs/{org}:approve`、`POST /developer-orgs/{org}:suspend`、`POST /developer-orgs/{org}:unsuspend` | TenantAdmin | ✓ | 入驻审批 |
| `tenant.apps.list`、`tenant.apps.get`、`tenant.apps.force_offline`、`tenant.apps.restore`、`tenant.apps.suspend`、`tenant.apps.unsuspend` | `GET /apps`、`GET /apps/{app}`、`POST /apps/{app}:force-offline`、`POST /apps/{app}:restore`、`POST /apps/{app}:suspend`、`POST /apps/{app}:unsuspend` | TenantAdmin | ✓ | `{reason}` |
| `tenant.apps.capabilities.decide` | `POST /apps/{app}/capabilities:decide` | TenantAdmin | ✓ | `{capabilities[], scopes[], decision}` |
| `tenant.reviews.list`、`tenant.reviews.get`、`tenant.reviews.claim`、`tenant.reviews.release`、`tenant.reviews.decide` | `GET /reviews?state=&stage=tenant`、`GET /reviews/{id}`、`POST /reviews/{id}:claim`、`POST /reviews/{id}:release`、`POST /reviews/{id}:decide` | TenantReviewer / TenantAdmin | ✓ | decide `{decision:'approve'\|'reject', reason?, checklist, expected_revision}` |
| `tenant.review_templates.list`、`tenant.review_templates.get` | `GET /review-templates`、`GET /review-templates/{id}` | TenantReviewer / TenantAdmin | | 审核工作台需要 |
| `tenant.review_templates.create`、`tenant.review_templates.update`、`tenant.review_templates.delete` | `POST /review-templates`、`PATCH /review-templates/{id}`、`DELETE /review-templates/{id}` | TenantAdmin | ✓ | |
| `tenant.users.list`、`tenant.users.get`、`tenant.users.ban`、`tenant.users.unban` | `GET /users`、`GET /users/{usr}`、`POST /users/{usr}:ban`、`POST /users/{usr}:unban` | TenantAdmin | ✓ | 终端用户 |
| `tenant.users.authorizations.list`、`tenant.users.authorizations.revoke` | `GET /users/{usr}/authorizations`、`DELETE /users/{usr}/authorizations/{id}` | TenantAdmin | ✓ | |
| `tenant.auth_policy.get`、`tenant.auth_policy.update` | `GET /auth-policy`、`PATCH /auth-policy` | TenantAdmin | ✓ | `{disabled_scopes[], force_mfa_roles[], user_source_default, expected_revision}`；存 `tenant_settings.auth_policy` |
| `tenant.featured.list`、`tenant.featured.set` | `GET /featured`、`PUT /featured/{slot}` | TenantAdmin | ✓ | 推荐位：`{slot, host_ref?, items[{app_id, order}]}`；`dist.apps.list` 用 `?featured=slot` 读取；存 `mp_saas.featured_slot` |
| `tenant.settings.get`、`tenant.settings.update` | `GET /settings`、`PATCH /settings` | TenantAdmin（Owner 改审核模式） | ✓ | `{review_mode_override?, locales[], default_locale, branding, auth_policy, notify_channels, expected_revision}` |
| `tenant.domains.create`、`tenant.domains.verify`、`tenant.domains.delete` | `POST /domains`、`POST /domains/{id}:verify`、`DELETE /domains/{id}` | TenantOwner | ✓ | DNS TXT 验证 |
| `tenant.i18n_overrides.list` | `GET /i18n?locale=` | TenantAuditor+ | | 前端启动时合并 |
| `tenant.i18n_overrides.put`、`tenant.i18n_overrides.delete` | `PUT /i18n/{locale}/{key}`、`DELETE /i18n/{locale}/{key}` | TenantAdmin | ✓ | |
| `tenant.host_apps.push_credentials.put`、`tenant.host_apps.push_credentials.delete` | `PUT /host-apps/{host}/push/{provider}`、`DELETE /host-apps/{host}/push/{provider}` | TenantHostAdmin+ | ✓ | feature im |
| `tenant.members.list`、`tenant.members.add`、`tenant.members.change_role`、`tenant.members.remove` | `GET /members`、`POST /members`、`PATCH /members/{id}`、`DELETE /members/{id}` | TenantOwner / TenantAdmin（Owner 任免 Admin） | ✓ | 角色 ∈ tenant_admin, tenant_reviewer, tenant_host_admin, tenant_auditor |
| `tenant.search` | `GET /search?q=&type=apps\|orgs\|versions&page=&page_size=` | TenantAuditor+ | | 当前租户，DTO 见 §10 |
| `tenant.analytics.query`、`tenant.analytics.export` | `GET /analytics/{metric}`、`POST /analytics:export` | TenantAuditor+ | ✓ | 导出 CSV 异步任务 |
| `tenant.audit.list`、`tenant.audit.export` | `GET /audit`、`POST /audit:export` | TenantAuditor+ | ✓ | |
| `tenant.usage.get` | `GET /usage` | TenantAdmin | | 配额 |
| `tenant.tombstone.request` | `POST /tenant:request-tombstone` | TenantOwner | ✓ | `{reason, export_before_delete: bool}` → 生成 `approval`（平台双人审批后执行 `admin.tenants.tombstone`） |

## 5. 运营面 `/api/v1/admin`

> 命名：方法 ID 与路径用 `admin.*` / `/api/v1/admin`；SDK 与架构文档中的 `ops` namespace 指同一面（`ManagementClient.ops` → `admin.*`）。

运营台切换器使用 `GET /api/v1/admin/tenants?state=active&page=1&page_size=100` 读取活动租户。分页响应中的每条记录包含 `tenant_ref`、`name` 与 `state`。

| 方法 ID | HTTP | 角色 | 幂等 | 说明 |
|---|---|---|---|---|
| `admin.tenants.create`、`admin.tenants.list`、`admin.tenants.get`、`admin.tenants.update` | `POST /tenants`、`GET /tenants`、`GET /tenants/{tnt}`、`PATCH /tenants/{tnt}` [搬: `api/tenant.rs`] | PlatformAdmin | ✓ | create `{name, tenant_ref?, plan_id, owner_email, default_locale}` |
| `admin.tenants.suspend`、`admin.tenants.unsuspend` | `POST /tenants/{tnt}:suspend`、`POST /tenants/{tnt}:unsuspend` | PlatformAdmin / Security（第二审批） | ✓ | ADR-0006；state-machines §5 |
| `admin.tenants.tombstone` | `POST /tenants/{tnt}:tombstone` | PlatformAdmin（第二审批） | ✓ | |
| `admin.tenants.plan.set` | `PUT /tenants/{tnt}/plan` | PlatformAdmin / Finance | ✓ | |
| `admin.tenant_applications.list`、`admin.tenant_applications.decide` | `GET /tenant-applications`、`POST /tenant-applications/{id}:decide` | PlatformAdmin | ✓ | approve → 建租户 + 邀请 Owner |
| `admin.plans.list`、`admin.plans.get`、`admin.plans.create`、`admin.plans.update`、`admin.plans.delete` | `GET /plans`、`GET /plans/{id}`、`POST /plans`、`PATCH /plans/{id}`、`DELETE /plans/{id}` | PlatformAdmin / Finance | ✓ | |
| `admin.domains.list`、`admin.domains.activate` | `GET /domains`、`POST /domains/{id}:activate` | PlatformOps | ✓ | 证书 |
| `admin.reviews.list`、`admin.reviews.claim`、`admin.reviews.release`、`admin.reviews.decide` | `GET /reviews?stage=platform`、`POST /reviews/{id}:claim`、`POST /reviews/{id}:release`、`POST /reviews/{id}:decide` | PlatformReviewer / Admin | ✓ | |
| `admin.apps.list`、`admin.apps.get` | `GET /apps`、`GET /apps/{app}` （跨租户，`X-Tenant-Id` 可选） | PlatformAdmin / Reviewer / Security | | ADR-0006 |
| `admin.apps.force_offline` | `POST /apps/{app}:force-offline` | PlatformAdmin / Security（第二审批） | ✓ | |
| `admin.apps.restore`、`admin.apps.suspend` | `POST /apps/{app}:restore`、`POST /apps/{app}:suspend` | PlatformAdmin / Security | ✓ | |
| `admin.host_apps.keys.revoke` | `DELETE /host-apps/{host}/keys/{key}`（跨租户） | PlatformSecurity | ✓ | 立即吊销（state-machines §6），无宽限 |
| `admin.developer_orgs.list`、`admin.developer_orgs.suspend`、`admin.developer_orgs.unsuspend` | `GET /developer-orgs`、`POST /developer-orgs/{org}:suspend`、`POST /developer-orgs/{org}:unsuspend` | PlatformAdmin / Security | ✓ | |
| `admin.users.list`、`admin.users.get`、`admin.users.create`、`admin.users.update`、`admin.users.disable`、`admin.users.enable`、`admin.users.reset_password` | `GET /users`、`GET /users/{id}`、`POST /users`、`PATCH /users/{id}`、`POST /users/{id}:disable`、`POST /users/{id}:enable`、`POST /users/{id}:reset-password` [搬: `admin_impl/users.rs`] | PlatformAdmin | ✓ | 控制台账号 |
| `admin.policies.list`、`admin.policies.create`、`admin.policies.delete`、`admin.roles.list`、`admin.roles.create`、`admin.roles.update`、`admin.roles.delete`、`admin.roles.assign`、`admin.roles.unassign`、`admin.menus.list`、`admin.menus.create`、`admin.menus.update`、`admin.menus.delete`、`admin.menus.sync_policies` | `GET /policies`、`POST /policies`、`DELETE /policies/{id}`、`GET /roles`、`POST /roles`、`PATCH /roles/{id}`、`DELETE /roles/{id}`、`POST /roles/{id}:assign`、`POST /roles/{id}:unassign`、`GET /menus`、`POST /menus`、`PATCH /menus/{id}`、`DELETE /menus/{id}`、`POST /menu/sync-policies` [搬: `api/casbin.rs`、`api/menu`] | PlatformAdmin | ✓ | |
| `admin.scopes.list`、`admin.scopes.create`、`admin.scopes.update`、`admin.scopes.deprecate` | `GET /oauth/scopes`、`POST /oauth/scopes`、`PATCH /oauth/scopes/{scope}`、`POST /oauth/scopes/{scope}:deprecate` （不提供删除，见 mp-auth §13） | PlatformAdmin | ✓ | scope 目录 |
| `admin.signing_keys.list`、`admin.signing_keys.rotate` | `GET /oauth/keys`、`POST /oauth/keys:rotate` | PlatformOps（紧急轮换第二审批） | ✓ | |
| `admin.search.indexes.list`、`admin.search.indexes.rebuild`、`admin.search.indexes.health` | `GET /search/indexes`、`POST /search/indexes/{index}:rebuild`、`GET /search/health` | PlatformOps | ✓ | |
| `admin.analytics.backend.get`、`admin.analytics.backend.switch`、`admin.analytics.backend.backfill` | `GET /analytics/backend`、`POST /analytics/backend:switch`、`POST /analytics/backend:backfill` （switch 需第二审批） | PlatformOps | ✓ | |
| `admin.analytics.query` | `GET /analytics/{metric}?tenant=` | PlatformAdmin / Auditor | | 全平台 |
| `admin.i18n.messages.list`、`admin.i18n.messages.put`、`admin.i18n.messages.delete` | `GET /i18n/messages`、`PUT /i18n/messages/{locale}/{key}`、`DELETE /i18n/messages/{locale}/{key}` | PlatformAdmin | ✓ | 后端词条热更新 |
| `admin.approvals.list` | `GET /approvals` | PlatformAdmin / Security / Auditor | | 双人审批；ADR-0006 |
| `admin.approvals.approve`、`admin.approvals.reject` | `POST /approvals/{id}:approve`、`POST /approvals/{id}:reject` | PlatformAdmin / Security | ✓ | 审批人 ≠ 申请人 |
| `admin.realtime.credentials.issue` | `POST /realtime/credentials` | PlatformReviewer / PlatformAdmin（第二审批） | ✓ | → `{token, expires_at, url}`；运营后台实时窗专用取证会话（P7，feature im） |
| `admin.audit.list`、`admin.audit.export` | `GET /audit`、`POST /audit:export` | PlatformAuditor+ | ✓ | |
| `admin.system.health`、`admin.system.metrics`、`admin.system.settings` | `GET /health`、`GET /metrics`、`PATCH /settings` | PlatformOps | ✓ | `platform_settings` |
| `admin.notifications.templates.list`、`admin.notifications.templates.get`、`admin.notifications.templates.put`、`admin.notifications.templates.delete` | `GET /notify/templates`、`GET /notify/templates/{id}`、`PUT /notify/templates/{id}`、`DELETE /notify/templates/{id}` | PlatformAdmin | ✓ | |

## 6. 分发面 `/v1/dist`（Host Key 签名）

| 方法 ID | HTTP | 载荷 | 说明 |
|---|---|---|---|
| `dist.manifest.get` | `GET /apps/{appId}/manifest?mt=<mpmt_…>&lang=`（dimina 原样请求；`mt` 绑定 host_app + device + 允许的 appId 集合；可选 `ts&sign` 由 Android / Harmony 宿主每次启动重建，服务端不强制） | → 信封 `data{schema_version, appId, name, path, versionCode, versionName, packageUrl, sha256, size, minDimina?, capabilities[], scopes[]}`（后两项为已批准能力与 scope，SDK 运行期据此做 3004 拦截；dimina 忽略未知字段）；Web 宿主另返回 `webBaseUrl`（dimina Web 只读 `appId`、`path` 并从 `webBaseUrl` 加载静态文件）。**失败一律非 2xx + 信封**：dimina 原生端遇非 2xx 或缺 `packageUrl` 时保持本地包运行（已有包）或中止启动（无包），不崩溃 | 灰度分桶：`xxh64(device_hash ‖ miniapp_id) % 100 < ratio` → candidate；否则 stable；无 → `NotInRollout` / `MiniAppDelisted`；`Cache-Control: no-store` |
| `dist.apps.list` | `GET /apps?host&…&cursor&limit&category` | → `items[{appId, name, icon_url, category, versionCode}]` | 该宿主已上架 |
| `dist.search` | `GET /search?host&q&lang&cursor&limit` | DTO 见 §10 | 套餐 `search_tier` |
| `dist.events.batch` | `POST /events`（header 签名） | `{device, sdk, dimina, os, events[{event_id?, type, app_id, version_code, scene, ts, locale, reason?}]}` ≤ 500 条；`event_id` 存在时作为去重键 | 由 `miniapp-distribution` 装配，写 `sdk_event_inbox` 和分析 outbox。IM 专用宿主返回 404 / 1002 |
| `dist.host_sessions.issue` | `POST /host-sessions:issue`（服务端到服务端） | `{host_user_id, profile?{nickname, avatar_url, phone?}, ttl?}` → `{host_user_token, expires_at}` | 宿主映射用户 upsert `mp_user(source=host)` |
| `dist.host_sessions.revoke` | `POST /host-sessions:revoke` | `{host_user_id}` | 宿主退出 → 吊销设备族 |
| `dist.auth.code2session` | `POST /auth/code2session` | `{app_id, app_secret, code}` → `{openid, unionid?, session_key}` | 兼容路径；`code` 来自 `MPAuth.login`（= scope openid 授权码） |
| `dist.device.register` | `POST /device:register` | `{device, public_key, platform, sdk}` → `{device_key_ref, manifest_token: mpmt_…, manifest_token_expires_at}` | 首次启动；`manifest_token` 30 天，到期前 7 天 SDK 用 `dist.manifest_token.rotate` 换新，新旧并存 7 天 |
| `dist.manifest_token.rotate` | `POST /manifest-token:rotate`（Host 签名 + 设备签名） | `{device_key_ref}` → `{manifest_token, expires_at}` | 由 `miniapp-distribution` 装配。IM 专用宿主返回 404 / 1002 |
| `dist.launch.check` | `POST /launch:check`（Host 签名） | `{app_id, device_key_ref, installed_version_code?}` → `{allowed: bool, reason?: 'delisted'\|'suspended'\|'host_not_bound'\|'dimina_too_old', action?: 'uninstall'\|'keep', launch_ticket: mplt_…, ticket_expires_at, app_id（规范 `mp_app_…`，别名启动时归一）, path, version_code, version_name, capabilities[], scopes[], allowed_domains{request[],upload[],download[],socket[]}}`（后三项是 SDK 运行期能力拦截 3004 与域名白名单 3416 的**权威来源**，每次启动刷新；清单里的 `capabilities[]` / `scopes[]` 仅供无 SDK 场景参考） | **宿主每次启动小程序前必调**。dimina 清单失败时会继续运行本地包，所以下架 / 封禁的强制执行在这里：`allowed=false` 时 SDK 拒绝启动，`action=uninstall` 时调 dimina `uninstallMiniProgram`。离线时按上次结果放行（缓存 24h，下架状态不过期） |

清单令牌绑定的设备为 iOS 或 Harmony 时，`dist.manifest.get` 的 `path` 是所选发布包的入口页。Android 和 Web 清单使用空 `path`。 [分发清单字段](../services/mp-dist.md)

## 7. 授权中心 `/oauth2`、`/.well-known`

| 方法 ID | HTTP | 认证 | 载荷 |
|---|---|---|---|
| `oauth.discovery` | `GET /.well-known/openid-configuration` | 匿名 | issuer、endpoints、`scopes_supported`、`code_challenge_methods_supported:[S256]`、`token_endpoint_auth_methods_supported` |
| `oauth.jwks` | `GET /.well-known/jwks.json` | 匿名 | current + next |
| `oauth.authorize` | `POST /oauth2/authorize` | 设备会话（`Authorization: Device <device_token>`） | `{client_id, scope, code_challenge, code_challenge_method?:'S256', nonce?, state?, prompt?:'none', redirect_uri?}` → `{status:'login_required'\|'consent_required'\|'code', user_source?:'host'\|'native', consent?{scopes[{scope,title,description}], app{name,icon?}}, consent_ref?, code?, expires_in?, state?}`。服务端要求 S256，缺省返回 3411。SDK 公共子客户端采用静默授权 |
| `oauth.authorize.consent` | `POST /oauth2/authorize:consent` | 设备会话 | `{consent_ref, granted_scopes[], decision:'approve'\|'deny'}` → `{status:'code'\|'denied', code?, expires_in?, granted_scopes?[]}`。批准返回授权码、有效期及该码的实际 scope。拒绝仅返回状态。 |
| `oauth.token` | `POST /oauth2/token`（form） | 客户端凭据 | `grant_type=authorization_code&code&code_verifier&redirect_uri?` / `refresh_token` / `client_credentials&scope` → `{access_token, token_type:'Bearer', expires_in, refresh_token?, id_token?, scope}` |
| `oauth.token.device` | `POST /oauth2/token`（form，`client_id=<app_id>.sdk`） | 设备会话（`Authorization: Device …`，无 client secret） | `{client_id, grant_type:'authorization_code'\|'refresh_token', code?, code_verifier?, redirect_uri?, refresh_token?, scope?}` → `{access_token, token_type:'Bearer', expires_in, refresh_token?, scope}`。公用 PKCE 子客户端签发用户 `mpat_`，权限限于同意范围。离线授权的刷新族绑定 `device_key` |
| `oauth.introspect` | `POST /oauth2/introspect` | 客户端凭据 | `{token}` → RFC 7662 `{active, scope, client_id, sub(openid), exp, tenant}` |
| `oauth.revoke` | `POST /oauth2/revoke` | 客户端凭据 | `{token, token_type_hint?}` |
| `oauth.userinfo` | `GET /oauth2/userinfo` | 用户 token | 按 scope：`sub, name, picture, locale, phone_number?, email?, unionid?` |
| `oauth.device.challenge` | `POST /oauth2/device:challenge` | Host Key 签名 | `{device_key_ref}` → `{challenge, expires_in}`（设备私钥签名挑战） |
| `oauth.device.session` | `POST /oauth2/device:session` | Host Key 签名 + 设备签名 | `{device_key_ref, challenge, signature, host_user_token?}` → `{device_session: mpdv_…, expires_in, user_ref?}`；source=host 时用 `host_user_token` 绑定用户 |
| `oauth.im.credentials` | `POST /oauth2/im:credentials` | 设备会话 `Device mpdv_…`（已绑定 mp_user；F 主路径）或用户 token（`im.session`，MVP3 起）（ADR-0001） | → `{protocol_token, expires_in, im_app_id, im_user_id, im_device_id, endpoint, wire_major, server_static_key, device_certificate?}`（租户启用 P2P 时返回证书，见 ADR-0003）；`protocol_token` 为 JWT `aud=mp-im`、TTL 900s（feature im） |
| `oauth.native.register`、`oauth.native.login`、`oauth.native.otp` | `POST /oauth2/native:register`、`POST /oauth2/native:login`、`POST /oauth2/native:otp` | 设备会话 | 平台原生账号（source=native）；`{login_id, password \| otp}` → 设备用户绑定 |
| `oauth.session.me`、`oauth.session.logout` | `GET /oauth2/session`、`POST /oauth2/session:logout` | 设备会话 | SDK 用户会话 |
| `oauth.session.devices` | `GET /oauth2/session/devices` | 设备会话 | → `{devices[{device_key_ref, is_current:bool, platform?, last_registered_at?, revision:string}]}`。仅当前原生账号在同宿主绑定的设备 |
| `oauth.session.devices.logout` | `POST /oauth2/session/devices:logout` | 设备会话 | `{device_key_ref, revision:string}` → `{}`。退出同账号同宿主的另一设备，版本变化时要求刷新。 |

`oauth.im.credentials` 请求须携带 `X-Wire2-Device-Key` 和 `X-Wire2-Device-Proof`。使用 `Bearer mpat_…` 时同时提交 `X-Device-Session: mpdv_…`。签名输入、编码和请求示例见 [IM 凭据](../services/mp-im.md#31-设备会话换取-im-凭据)。

## 8. 开放 API `/v1/open`（开发者服务器 / 用户 token）

| 方法 ID | HTTP | token | scope | 载荷 |
|---|---|---|---|---|
| `open.users.me` | `GET /users/me` | user | `openid` | `{openid, unionid?, profile?}` |
| `open.users.get` | `GET /users/{openid}` | client | `openid` | 该小程序的用户（仅已授权） |
| `open.users.phone` | `POST /users/{openid}/phone:reveal` | client | `phone` | 二次确认记录 |
| `open.files.presign` | `POST /files:presign` | user/client | `file.write` | `{filename, size, content_type, sha256?, upload_session_ref?}` → `{upload_session_ref, parts[{n,url}], complete_url, uploaded_parts?[{n,etag}]}` |
| `open.files.complete` | `POST /files/{file}:complete` | user/client | `file.write` | `{etags[]}` |
| `open.files.get`、`open.files.download`、`open.files.delete`、`open.files.list` | `GET /files/{file}`、`GET /files/{file}:download`、`DELETE /files/{file}`、`GET /files?owner=` （download 返回 302） | user/client | `file.read` / `file.write` | |
| `open.store.sync.push`、`open.store.sync.pull` | `POST /store:push`、`GET /store?since=` | user | `store.sync` | KV 增量同步（可选能力） |
| `open.im.messages.send` | `POST /im/messages:send` | client | `im.session` | `{openid, content}`（feature im） |
| `open.notify.send` | `POST /notify:send` | client | `im.session` | 通知会话 |
| `open.stickers.packs.list` | `GET /stickers/packs` | user/client | — | feature animation |
| `open.authorizations.list`、`open.authorizations.revoke` | `GET /authorizations`、`DELETE /authorizations/{id}` | user | — | 我的授权（SDK 页 + 账户 H5） |
| `open.authorizations.webhook_events` | — | — | — | 事件目录：`user.authorized`、`authorization.revoked`、`user.profile.updated`、`user.deleted`、`file.uploaded`、`im.message.received`、`review.decided`、`release.published`、`release.rolled_back`、`app.listing_changed`、`ping` |

授权列表的 `.sdk` 用户 Bearer、`view` 及游标约定见 [Auth 服务详细设计](../services/mp-auth.md#14-userinfo-与开放-api-鉴权)。

Webhook 载荷：`{event_id, event, occurred_at, tenant_ref, app_id, data{…}}`；头 `X-MP-Signature: t=<ts>,v1=<hex HMAC-SHA256(secret, ts ‖ "." ‖ body)>`、`X-MP-Event-Id`；重试 1m/5m/30m/2h/12h/24h 共 6 次后 `failed`；连续 50 次失败 `disabled` 并通知。

## 8b. 站内信（三个控制台共用，路径前缀随面）

| 方法 ID | HTTP | 说明 |
|---|---|---|
| `{dev,tenant,admin}.inbox.list` | `GET /inbox?unread=` | 分页 |
| `{dev,tenant,admin}.inbox.mark_read` | `POST /inbox:mark-read` | `{ids[] \| all:true}` |

## 9. 健康与内部

`GET /api/v1/health/live`、`/ready`（DB、Redis、S3、搜索（可选）、分析（可选）、审计）[搬: `monitoring/mod.rs`]；`GET /metrics` Prometheus；`GET /api/v1/version` → `{build, contract_release_id, min_sdk_version}`。

## 10. 搜索 DTO

`request` 描述 GET 查询，`response` 描述成功信封的 `data`，`pagination` 描述控制台成功信封的同名顶层字段。`highlight` 的片段按显示顺序排列，客户端以纯文本渲染。目录引用及分页按 [ADR-0012](../../adr/0012-search-query-contracts.md) 和 [API 约定](../_conventions/api-conventions.md) 执行。

```json catalog-dtos
{
  "$defs": {
    "keyword": { "type": "string", "description": "去除首尾空白后为 1 至 64 个字符" },
    "page": { "type": "integer", "minimum": 1, "default": 1 },
    "page_size": { "type": "integer", "minimum": 1, "maximum": 200, "default": 20 },
    "pagination": {
      "type": "object",
      "required": ["page", "page_size", "total", "total_pages"],
      "properties": {
        "page": { "type": "integer" }, "page_size": { "type": "integer" },
        "total": { "type": "integer" }, "total_pages": { "type": "integer" }, "estimated": { "type": "boolean" }
      }
    },
    "highlight": {
      "type": "array",
      "items": {
        "type": "object", "required": ["text", "matched"],
        "properties": { "text": { "type": "string" }, "matched": { "type": "boolean" } }
      }
    },
    "app_id": { "type": "string", "pattern": "^mp_app_[0-9A-HJKMNP-TV-Z]{26}$" },
    "app": {
      "type": "object", "required": ["kind", "app_id", "name", "highlight"],
      "properties": {
        "kind": { "type": "string", "const": "app" }, "app_id": { "$ref": "#/$defs/app_id" },
        "name": { "type": "string" }, "highlight": { "$ref": "#/$defs/highlight" }
      }
    },
    "org": {
      "type": "object", "required": ["kind", "org_id", "name", "highlight"],
      "properties": {
        "kind": { "type": "string", "const": "org" },
        "org_id": { "type": "string", "pattern": "^mp_org_[0-9A-HJKMNP-TV-Z]{26}$" },
        "name": { "type": "string" }, "highlight": { "$ref": "#/$defs/highlight" }
      }
    },
    "version": {
      "type": "object", "required": ["kind", "app_id", "version_id", "version_code", "name", "highlight"],
      "properties": {
        "kind": { "type": "string", "const": "version" }, "app_id": { "$ref": "#/$defs/app_id" },
        "version_id": { "type": "string", "pattern": "^mp_ver_[0-9A-HJKMNP-TV-Z]{26}$" },
        "version_code": { "type": ["integer", "null"], "description": "最近分配的发布版号，未发布时为 null" },
        "name": { "type": "string" }, "highlight": { "$ref": "#/$defs/highlight" }
      }
    }
  },
  "dev.search": {
    "request": {
      "type": "object", "required": ["q", "type"],
      "properties": {
        "q": { "$ref": "#/$defs/keyword" }, "type": { "type": "string", "enum": ["apps", "versions"] },
        "page": { "$ref": "#/$defs/page" }, "page_size": { "$ref": "#/$defs/page_size" }
      }
    },
    "response": {
      "type": "object", "required": ["items", "fallback"],
      "properties": {
        "items": { "type": "array", "items": { "oneOf": [{ "$ref": "#/$defs/app" }, { "$ref": "#/$defs/version" }] } },
        "fallback": { "type": "boolean" }
      }
    },
    "pagination": { "$ref": "#/$defs/pagination" }
  },
  "tenant.search": {
    "request": {
      "type": "object", "required": ["q", "type"],
      "properties": {
        "q": { "$ref": "#/$defs/keyword" }, "type": { "type": "string", "enum": ["apps", "orgs", "versions"] },
        "page": { "$ref": "#/$defs/page" }, "page_size": { "$ref": "#/$defs/page_size" }
      }
    },
    "response": {
      "type": "object", "required": ["items", "fallback"],
      "properties": {
        "items": { "type": "array", "items": { "oneOf": [{ "$ref": "#/$defs/app" }, { "$ref": "#/$defs/org" }, { "$ref": "#/$defs/version" }] } },
        "fallback": { "type": "boolean" }
      }
    },
    "pagination": { "$ref": "#/$defs/pagination" }
  },
  "dist.search": {
    "request": {
      "type": "object", "required": ["host", "q"],
      "properties": {
        "host": { "type": "string" }, "q": { "$ref": "#/$defs/keyword" }, "lang": { "type": "string" },
        "cursor": { "type": "string" }, "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
      }
    },
    "response": {
      "type": "object", "required": ["items", "next_cursor"],
      "properties": {
        "items": {
          "type": "array",
          "items": {
            "type": "object", "required": ["appId", "name", "icon_url", "category", "versionCode", "highlight"],
            "properties": {
              "appId": { "$ref": "#/$defs/app_id" }, "name": { "type": "string" },
              "icon_url": { "type": ["string", "null"] }, "category": { "type": ["string", "null"] },
              "versionCode": { "type": "integer" }, "highlight": { "$ref": "#/$defs/highlight" }
            }
          }
        },
        "next_cursor": { "type": ["string", "null"] }
      }
    }
  }
}
```

## 11. 发布创建 DTO

`revision` 是小程序写入后的修订号。返回的 `release_ref` 可作为后续放量操作的路径参数。

使用开发者组织 Owner 或 Admin 的控制台会话。请求头 `X-Request-Id` 使用 UUID v7。同样的请求重试时使用同一请求 ID，服务端在核对当前组织权限后重放已提交的响应。

```sh
curl --fail-with-body --request POST \
  "$MP_CONSOLE_ORIGIN/api/v1/dev/apps/$MP_APP_REF/releases" \
  --header "Authorization: Bearer $MP_DEV_TOKEN" \
  --header "X-Request-Id: $MP_REQUEST_ID" \
  --header 'Content-Type: application/json' \
  --data "{\"version_ref\":\"$MP_VERSION_REF\",\"ratio\":100,\"expected_revision\":4}"
```

示例中的修订号应替换为应用当前修订。对象存储与 `PACKAGE_BUCKET` 使用同一已配置的包桶。

```json catalog-dtos
{
  "dev.releases.create": {
    "request": {
      "type": "object", "required": ["version_ref", "ratio", "expected_revision"],
      "properties": {
        "version_ref": { "type": "string", "pattern": "^mp_ver_[0-7][0-9A-HJKMNP-TV-Z]{25}$" },
        "ratio": { "type": "integer", "minimum": 1, "maximum": 100 },
        "note": { "type": "string" },
        "expected_revision": { "type": "integer" }
      }
    },
    "response": {
      "type": "object", "required": ["release", "revision"],
      "properties": {
        "release": {
          "type": "object",
          "required": ["release_ref", "version_ref", "version_name", "version_code", "slot", "ratio", "state", "created_at"],
          "properties": {
            "release_ref": { "type": "string", "pattern": "^mp_rel_[0-7][0-9A-HJKMNP-TV-Z]{25}$" },
            "version_ref": { "type": "string", "pattern": "^mp_ver_[0-7][0-9A-HJKMNP-TV-Z]{25}$" },
            "version_name": { "type": "string" },
            "version_code": { "type": "integer" },
            "slot": { "type": "string", "enum": ["stable", "candidate"] },
            "ratio": { "type": "integer", "minimum": 1, "maximum": 100 },
            "state": { "type": "string", "enum": ["active"] },
            "note": { "type": "string" },
            "created_at": { "type": "string", "format": "date-time" }
          }
        },
        "revision": { "type": "integer" }
      }
    }
  }
}
```

## 12. 开发者下架 DTO

组织 Owner 或 Admin 提交非空原因，服务端去除首尾空白。下架成功后应用转为 `delisted`，活动发布槽与版本号保留。下架事件引用 `event_ref` 用于关联发布历史。处于其他上架状态的应用返回 3300，已成功请求可使用同一 UUID v7 请求 ID 重放。

```sh
curl --fail-with-body --request POST \
  "$MP_CONSOLE_ORIGIN/api/v1/dev/apps/$MP_APP_REF:delist" \
  --header "Authorization: Bearer $MP_DEV_TOKEN" \
  --header "X-Request-Id: $MP_REQUEST_ID" \
  --header 'Content-Type: application/json' \
  --data '{"reason":"暂停向新用户分发"}'
```

```json catalog-dtos
{
  "dev.apps.delist": {
    "request": {
      "type": "object",
      "required": ["reason"],
      "properties": { "reason": { "type": "string", "minLength": 1 } }
    },
    "response": {
      "type": "object",
      "required": ["listing", "revision", "event_ref"],
      "properties": {
        "listing": { "type": "string", "enum": ["delisted"] },
        "revision": { "type": "integer" },
        "event_ref": { "type": "string", "pattern": "^[0-9]+$" }
      }
    }
  }
}
```

## 13. 发布历史与灰度放量 DTO

历史接口返回所属组织的小程序发布记录和事件时间线。两条时间线均按创建时间、记录 ID 倒序。默认每条时间线最多 20 条，`limit` 可设为 1–100。把 `next_release_cursor` 或 `next_event_cursor` 回传到对应参数以继续读取该时间线。两类游标各自绑定租户、应用及账号。

```sh
curl --fail-with-body \
  "$MP_CONSOLE_ORIGIN/api/v1/dev/apps/$MP_APP_REF/releases?limit=20" \
  --header "Authorization: Bearer $MP_DEV_TOKEN"

curl --fail-with-body --request POST \
  "$MP_CONSOLE_ORIGIN/api/v1/dev/releases/$MP_RELEASE_REF:rollout" \
  --header "Authorization: Bearer $MP_DEV_TOKEN" \
  --header "X-Request-Id: $MP_REQUEST_ID" \
  --header 'Content-Type: application/json' --data '{"ratio":30}'
```

放量要求活动候选发布。比例保持相等时返回当前发布，范围以外或缩量请求返回 3303。放量至 100 时沿用候选号，并将该发布晋升为稳定槽。

```json catalog-dtos
{
  "$defs": {
    "release": {
      "type": "object",
      "required": ["release_ref", "version_ref", "version_name", "version_code", "slot", "ratio", "state", "created_at"],
      "properties": {
        "release_ref": { "type": "string", "pattern": "^mp_rel_[0-7][0-9A-HJKMNP-TV-Z]{25}$" },
        "version_ref": { "type": "string", "pattern": "^mp_ver_[0-7][0-9A-HJKMNP-TV-Z]{25}$" },
        "version_name": { "type": "string" },
        "version_code": { "type": "integer" },
        "slot": { "type": "string" },
        "ratio": { "type": "integer" },
        "state": { "type": "string" },
        "note": { "type": "string" },
        "created_at": { "type": "string", "format": "date-time" }
      }
    }
  },
  "dev.releases.list": {
    "request": {
      "type": "object", "required": [],
      "properties": {
        "limit": { "type": "integer", "minimum": 1, "maximum": 100 },
        "release_cursor": { "type": "string" },
        "event_cursor": { "type": "string" }
      }
    },
    "response": {
      "type": "object", "required": ["releases", "events"],
      "properties": {
        "releases": { "type": "array", "items": { "$ref": "#/$defs/release" } },
        "events": {
          "type": "array",
          "items": {
            "type": "object", "required": ["event_ref", "kind", "payload", "created_at"],
            "properties": {
              "event_ref": { "type": "string" },
              "release_ref": { "type": "string" },
              "kind": { "type": "string" },
              "payload": { "x-loose": true },
              "created_at": { "type": "string", "format": "date-time" }
            }
          }
        },
        "next_release_cursor": { "type": "string" },
        "next_event_cursor": { "type": "string" }
      }
    }
  },
  "dev.releases.rollout": {
    "request": {
      "type": "object", "required": ["ratio"],
      "properties": { "ratio": { "type": "integer", "minimum": 1, "maximum": 100 } }
    },
    "response": {
      "type": "object", "required": ["release", "revision"],
      "properties": {
        "release": { "$ref": "#/$defs/release" },
        "revision": { "type": "integer" }
      }
    }
  },
  "dev.releases.rollback": {
    "request": {
      "type": "object", "required": [],
      "properties": {
        "to_version_ref": { "type": "string", "pattern": "^mp_ver_[0-7][0-9A-HJKMNP-TV-Z]{25}$" }
      }
    },
    "response": {
      "type": "object", "required": ["release", "revision"],
      "properties": {
        "release": { "$ref": "#/$defs/release" },
        "revision": { "type": "integer" }
      }
    }
  }
}
```

## 14. 回滚与重新上架

回滚默认撤销活动灰度并恢复当前稳定包。没有灰度时，默认恢复最近曾全量发布的可回滚稳定包。可指定本小程序的 `to_version_ref`。回滚创建新的稳定发布和更新后的版本号。

重新上架要求应用由组织主动下架并处于 `delisted`。服务端校验非空原因，清除当前下架原因并按原活动槽恢复稳定或候选版本，版本号保持原值。

```sh
curl --fail-with-body --request POST \
  "$MP_CONSOLE_ORIGIN/api/v1/dev/apps/$MP_APP_REF/releases:rollback" \
  --header "Authorization: Bearer $MP_DEV_TOKEN" \
  --header "X-Request-Id: $MP_ROLLBACK_REQUEST_ID" \
  --header 'Content-Type: application/json' --data '{}'

curl --fail-with-body --request POST \
  "$MP_CONSOLE_ORIGIN/api/v1/dev/apps/$MP_APP_REF:relist" \
  --header "Authorization: Bearer $MP_DEV_TOKEN" \
  --header "X-Request-Id: $MP_RELIST_REQUEST_ID" \
  --header 'Content-Type: application/json' --data '{"reason":"恢复对外分发"}'
```

```json catalog-dtos
{
  "dev.apps.relist": {
    "request": {
      "type": "object", "required": ["reason"],
      "properties": { "reason": { "type": "string", "minLength": 1 } }
    },
    "response": {
      "type": "object", "required": ["listing", "revision", "event_ref"],
      "properties": {
        "listing": { "type": "string", "enum": ["listed"] },
        "revision": { "type": "integer" },
        "event_ref": { "type": "string", "pattern": "^[0-9]+$" }
      }
    }
  }
}
```

## 15. Open Store 增量同步

服务端从有效的用户 Bearer 确定租户、应用和账号，按实时有效的 `store.sync` scope 放行。写入携带 `X-Request-Id`，相同请求成功后可重放。单批最多 100 个不同的键，键最长 1024 个 UTF-8 字节，每个 JSON 值序列化后最多 64 KiB。

`base_version: 0` 表示尚无服务端记录，`value: null` 表示删除。写入返回成功更新的键和版本，以及不匹配的当前服务端版本与值。删除保留版本和墓碑。首次读取可以省略 `since`，后续使用返回的 `next_since`，按 `has_more` 继续分页。

```json catalog-dtos
{
  "open.store.sync.push": {
    "request": {
      "type": "object", "required": ["items"],
      "properties": {
        "items": { "type": "array", "maxItems": 100, "items": {
          "type": "object", "required": ["key", "value", "base_version"],
          "properties": {
            "key": { "type": "string", "minLength": 1, "maxLength": 1024 },
            "value": { "x-loose": true },
            "base_version": { "type": "integer", "minimum": 0 }
          }
        } }
      }
    },
    "response": {
      "type": "object", "required": ["applied", "conflicts"],
      "properties": {
        "applied": { "type": "array", "items": {
          "type": "object", "required": ["key", "version"],
          "properties": { "key": { "type": "string" }, "version": { "type": "integer" } }
        } },
        "conflicts": { "type": "array", "items": {
          "type": "object", "required": ["key", "server_value", "server_version"],
          "properties": {
            "key": { "type": "string" }, "server_value": { "x-loose": true },
            "server_version": { "type": "integer" }
          }
        } }
      }
    }
  },
  "open.store.sync.pull": {
    "request": {
      "type": "object", "required": [],
      "properties": { "since": { "type": "integer", "minimum": 0 } }
    },
    "response": {
      "type": "object", "required": ["items", "next_since", "has_more"],
      "properties": {
        "items": { "type": "array", "items": {
          "type": "object", "required": ["key", "value", "version", "deleted"],
          "properties": {
            "key": { "type": "string" }, "value": { "x-loose": true },
            "version": { "type": "integer" }, "deleted": { "type": "boolean" }
          }
        } },
        "next_since": { "type": "integer" },
        "has_more": { "type": "boolean" }
      }
    }
  }
}
```
