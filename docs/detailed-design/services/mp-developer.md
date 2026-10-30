# mp-developer 开发者组织、成员与邀请

> 权威级别：服务端模块设计（第 4 级）。表 `db/schema.md` §5（`mp_developer`）；接口 `api/catalog.md` §3 `dev.orgs.*`、`dev.members.*`、`dev.invites.accept`、§4 `tenant.developer_orgs.*`、§5 `admin.developer_orgs.*`；角色 架构 §E。来源：[参: `docs/agent-base/detailed-design/services/ab-core.md` §2 "每组织恰好一个 owner"、`ab_core.developer_org/member/member_invite` 设计]，其余 [新]。

## 1. 职责

开发者组织（`developer_org`）生命周期、成员与组织内角色（owner/admin/editor/viewer）、邀请、所有权转让、租户入驻审批、跨租户封禁（平台）、授权助手 `require_org_role`。开发者账号本身在 `mp-identity`（`users.account_kind=developer`）。

## 2. 模块树

```text
mp-developer/src/
  org.rs           [新] OrgService：create / update / delete / transfer_ownership / approve / suspend / unsuspend
  member.rs        [新] MemberService：list / change_role / remove
  invite.rs        [新] InviteService：invite / accept / revoke / expire worker
  authz.rs         [新] require_org_role、OrgRole 序
  repository/{org,member,invite}.rs   trait + diesel_impl
  api/{dev,tenant,admin}.rs
```

## 3. 领域类型

```rust
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OrgRole { Viewer = 0, Editor = 1, Admin = 2, Owner = 3 }   // 偏序用于 min_role 比较
pub enum OrgState { Pending, Active, Suspended, Tombstoned }
pub struct DeveloperOrg { pub id: Uuid, pub tenant_id: Uuid, pub org_ref: String /* mp_org_ */, pub name: String,
    pub owner_user_id: i64, pub state: OrgState, pub profile: OrgProfile, pub revision: i64 }
pub struct OrgProfile { pub company: Option<String>, pub license_file_id: Option<Uuid>, pub contact: Option<Contact> }
pub struct Member { pub id: Uuid, pub org_id: Uuid, pub user_id: i64, pub role: OrgRole, pub state: MemberState }
pub struct Invite { pub id: Uuid, pub org_id: Uuid, pub email: String, pub role: OrgRole, pub expires_at: DateTime<Utc>, pub state: InviteState }
```

## 4. 授权助手 `require_org_role`

```rust
pub struct OrgAccess { pub org: DeveloperOrg, pub member: Member }

/// 在 TenantTx 内：加载组织（RLS 已限租户）→ 校验状态 → 查成员 → 比较角色。
/// 失败一律 PermissionDenied（不泄露组织是否存在）。
pub fn require_org_role(conn: &mut PgConnection, ctx: &TenantContext, user_id: i64, org_id: Uuid, min_role: OrgRole)
    -> Result<OrgAccess, ErrorCode>;
```

算法：

1. `developer_org` 按 `id`（或 `org_ref` 解码）查；不存在 → `PermissionDenied`（1103）。
2. `state`：`tombstoned` → `PermissionDenied`；`suspended` → `PermissionDenied{details.reason=org_suspended}`（只读接口 `dev.orgs.get` 例外：允许 Viewer+ 读取以看到封禁原因）；`pending` → 仅 Owner 可读写（用于补资料），其他成员拒绝。
3. `developer_member WHERE org_id AND user_id AND state='active'`；无 → `PermissionDenied`。
4. `member.role < min_role` → `PermissionDenied`。
5. 返回 `OrgAccess`；handler 后续用 `access.org.id` 作所有资源的归属过滤（小程序必须 `miniapp.org_id = access.org.id`，否则 `PermissionDenied`，不是 `MiniAppNotFound`）。

通过 `miniapp` 反查的便捷函数 `require_app_role(conn, ctx, user_id, app_id, min_role) -> (OrgAccess, MiniApp)`，供 `mp-miniapp`、`mp-release` 使用。

角色 → 方法最小角色（与 catalog §3 一致）：

| 最小角色 | 方法 |
|---|---|
| Viewer | `dev.orgs.get`、`dev.apps.list/get`、`dev.versions.list/get`、`dev.reviews.get`、`dev.releases.list`、`dev.analytics.query`、`dev.search` |
| Editor | `dev.apps.create/update`、`dev.apps.i18n.put`、`dev.apps.capabilities.request`、`dev.versions.upload/download/submit_review/withdraw` |
| Admin | `dev.orgs.update`、`dev.members.*`、`dev.apps.secret.rotate`、`dev.apps.host_bindings.*`、`dev.releases.*`、`dev.apps.delist/relist`、`dev.oauth_client.*`、`dev.webhooks.*`、`dev.authorizations.*`、`dev.files.*`、`dev.usage.get` |
| Owner | `dev.orgs.transfer_ownership`、`dev.orgs.delete`、`dev.apps.delete`、授予 / 撤销 `admin` 角色 |

## 5. 组织创建与入驻审批

`dev.orgs.create{name, tenant_ref, profile}`（DeveloperAccount，即任意已登录开发者）：

1. `tenant_ref` 解码 → 目标租户必须 `active`；开发者 `users.tenant_id` 必须等于该租户（开发者账号归属一个租户，架构 §F；跨租户开发需另注册账号）。
2. `QuotaGuard::check(tenant, Orgs, +1)`；`(tenant_id, name)` 唯一冲突 → `InvalidParams{fields:[name], reason=taken}`。
3. 同事务：`developer_org(state=pending, owner_user_id=actor)`、`developer_member(role=owner)`、`org_ref = mp_org_ + base32(id)`；审计 `org.create`；通知 TenantAdmin（邮件 + 站内）`org.pending_approval`。
4. 返回 org；`pending` 期间不能建小程序（`dev.apps.create` 守卫 `org.state=active`）。

`tenant.developer_orgs.approve{decision, reason?}`（TenantAdmin）：`pending → active`（approve）或 `pending → tombstoned`（reject，`profile.reject_reason`）；审计；邮件给 Owner `org.approved|rejected`。

租户可配置自动审批：`tenant_settings.notify_channels.auto_approve_orgs=true`（放在 settings jsonb，避免加列；经 `tenant.settings.update` 的 `notify_channels` 字段写入）→ 创建即 `active`。

## 6. 成员与邀请

`dev.members.invite{email, role}`（Admin+；`role=admin` 需 Owner）：

1. `QuotaGuard::check(tenant, Seats, +1)`（邀请时预检，接受时再 `reserve`）。
2. 同 org 同 email 的 `pending` 邀请存在 → 返回原邀请（幂等）。
3. `token = base64url(32 随机字节)`，存 `token_hash=sha256(token)`，`expires_at = now + 7d`；邮件 `member.invited{org_name, inviter, accept_url}`（按收件人语言；未知时用租户默认）。

`dev.invites.accept{token}`（任意登录用户）：

1. `sha256(token)` 查 `pending` 且未过期；否则 `ResourceNotFound`。
2. 接受者 `users.email` 必须等于 `invite.email`（大小写不敏感）且 `users.tenant_id = org.tenant_id`；否则 `PermissionDenied{reason=email_mismatch}`。
3. 同事务：`developer_member` upsert（曾 `removed` 的恢复为 `active` 并更新 role）、`invite.state=accepted, accepted_user_id`、`QuotaGuard::reserve(Seats)`；审计；通知邀请人。

`dev.members.change_role{role}`：Admin+ 可改 viewer/editor；授 / 撤 admin 仅 Owner；不能改 owner（走转让）；不能改自己。
`dev.members.remove`：Admin+ 可移除 viewer/editor；Owner 可移除 admin；不能移除 owner；不能移除自己（Owner 需先转让）；`state=removed`，`QuotaGuard::release(Seats)`；该用户在本组织的 `developer_member` 行保留（审计需要）。

`invite_expirer`（并入 `ttl_cleaner` worker）：`pending AND expires_at < now` → `expired`，每批 1000。

## 7. 所有权转让

`dev.orgs.transfer_ownership{to_user_ref}`（Owner，需 `mfa=true` 会话）：

1. 目标必须是本组织 `active` 成员且 `role ∈ {admin, editor}`。
2. 同事务，锁 `developer_org FOR UPDATE`：旧 owner 行 `role=admin`；目标行 `role=owner`；`developer_org.owner_user_id = target`；`revision += 1`。唯一索引 `ux_org_single_owner` 保证中间态不出现两个 owner（先降后升，同事务）。
3. 审计 `org.ownership_transferred{from,to}`；邮件通知双方；`unionid` 不变（按 `org_id` 派生，`mp-auth.md`）。

## 8. 组织删除与封禁

- `dev.orgs.delete`（Owner）：守卫 `miniapp WHERE org_id AND state ≠ tombstoned` 为 0；→ `tombstoned`；成员全部 `removed` 并 `release(Seats)`；`release(Orgs)`；30 天后物理删除（并入 `ttl_cleaner`）。
- `tenant.developer_orgs.suspend{reason}`（TenantAdmin）/ `admin.developer_orgs.suspend`（PlatformAdmin 或 Security，跨租户：admin 面带 `X-Tenant-Id` 进入目标租户上下文写入，不走 `run_system`）：`active → suspended`；副作用：该组织所有 `miniapp.state=active → suspended`（级联调用 `mp-miniapp::suspend`，带原因 `org_suspended`），从而触发 OAuth 撤销链 R3；审计；邮件 Owner。
- `unsuspend`：恢复 `org.state=active`，并只恢复因组织封禁级联挂起的小程序：判据为该小程序最近一条 `audit_log(action='miniapp.suspend')` 的 `after.reason = 'org_suspended'`（`miniapp` 表无挂起原因列，不复用 `listing_reason`，它只描述上下架）；人工挂起的保持 `suspended`。

## 9. 事务与并发

- 所有写操作一个 `TenantTx::run`；锁序：`developer_org` → `developer_member` → `member_invite`。
- `(org_id, user_id)` 唯一约束兜底并发接受同一邀请。
- 幂等：`request_id` 由 `Idempotency` 中间件处理（`mp-server.md` §5）。

## 10. outbox 事件

| 通道 | 事件 | 收件人 |
|---|---|---|
| notify(mail/in-app) | `org.pending_approval`、`org.approved`、`org.rejected`、`org.suspended`、`member.invited`、`member.joined`、`org.ownership_transferred` | TenantAdmin 组 / Owner / 被邀请人 |
| analytics | `OrgCreated{tenant_id, org_id}`、`MemberJoined{tenant_id, org_id, role}` | 运营看板 |
| search | `upsert orgs_{tenant}` 文档（create / update / approve / suspend）、`delete`（tombstone） | `mp-search` |

## 11. 配置

`INVITE_TTL_HOURS`（168）、`ORG_TOMBSTONE_RETENTION_DAYS`（30）、`ORG_AUTO_APPROVE_DEFAULT`（false）。

## 12. 测试点

| 层 | 用例 |
|---|---|
| L0 | `OrgRole` 偏序；`require_org_role` 对 suspended / pending / removed 成员的分支；邮箱大小写比较 |
| L1 | `ux_org_single_owner`：直接 SQL 插入第二个 owner 被拒；转让事务中间态不违反 |
| L1 | RLS：组织 A 的成员在租户 B 上下文下查询为 0 行 |
| L2 | 邀请：过期 token、邮箱不匹配、重复接受；席位配额在接受时拒绝 |
| L2 | 封禁组织 → 小程序挂起 → 清单 `MiniAppSuspended` → introspect `active=false`；解封后小程序恢复但 token 不恢复 |

## 13. DTO 与接口映射

```rust
#[derive(Serialize)]
pub struct OrgDto { pub org_ref: String, pub name: String, pub state: OrgState, pub my_role: OrgRole,
    pub profile: OrgProfile, pub member_count: i64, pub app_count: i64, pub revision: i64, pub created_at: DateTime<Utc> }
#[derive(Serialize)]
pub struct MemberDto { pub id: String, pub user_ref: String, pub display_name: String, pub email_masked: String,
    pub role: OrgRole, pub state: MemberState, pub joined_at: DateTime<Utc> }
#[derive(Deserialize)]
pub struct UpdateOrgReq { pub name: Option<String>, pub profile: Option<OrgProfile>, pub expected_revision: i64 }
```

| 方法 ID | 服务方法 | 事务内锁 | 审计 action |
|---|---|---|---|
| `dev.orgs.create` | `OrgService::create` | — | `org.create` |
| `dev.orgs.update` | `OrgService::update`（`expected_revision` 不符 → `RevisionConflict`） | org | `org.update` |
| `dev.orgs.transfer_ownership` | `OrgService::transfer_ownership` | org → member×2 | `org.ownership_transferred` |
| `dev.orgs.delete` | `OrgService::delete` | org | `org.delete` |
| `dev.members.invite` | `InviteService::invite` | org(FOR SHARE) | `member.invite` |
| `dev.members.change_role` | `MemberService::change_role` | org → member | `member.role_changed` |
| `dev.members.remove` | `MemberService::remove` | org → member | `member.remove` |
| `dev.invites.accept` | `InviteService::accept` | invite → member | `member.join` |
| `tenant.developer_orgs.approve` | `OrgService::approve` | org | `org.approve` / `org.reject` |
| `tenant/admin.developer_orgs.suspend/unsuspend` | `OrgService::suspend/unsuspend` | org → miniapp* | `org.suspend` / `org.unsuspend` |

列表接口：`dev.orgs.list` 只返回当前用户 `active` 成员身份所在组织（JOIN `developer_member`）；`tenant.developer_orgs.list` 支持 `state`、`q`（名称 ILIKE 或搜索引擎 `orgs_{tenant}`）过滤；`admin.developer_orgs.list` 跨租户走 `run_system(OpsReadonly)`。

## 14. 失败模式

- 邮件服务不可用：邀请仍成功写库（邮件进 `mail_queue` 重试），接口返回 `invite_url` 供管理员手工转发。
- 并发转让与移除：两者都锁 `developer_org`，后到者在 `revision` 校验或成员状态校验处失败（`RevisionConflict` / `PermissionDenied`）。
- 组织封禁级联：小程序状态在同事务内用一条 `UPDATE mp_miniapp.miniapp SET state='suspended', revision=revision+1 WHERE org_id=$1 AND state='active'` 完成（单租户单组织行数有限，配额上限内可接受），逐个写审计；耗时的令牌吊销不在事务内做，而是每个小程序写一条 `mp_auth.revocation_job(reason='miniapp_suspended')`（撤销链 R3）由 `oauth_revocation` worker 分批执行；提交后对这些小程序做发布快照失效。
