# mp-identity 身份、租户上下文与权限

> 权威级别：服务端模块设计（第 4 级）。表结构以 `db/schema.md` §1、§4 为准；接口以 `api/catalog.md` §2、§4、§5 为准；错误码以 `error-codes.md` 为准。来源：[搬: `crates/backend/src/services/{auth,user,tenant,menu,casbin_adapter}.rs`、`middleware/{auth,tenant,casbin}.rs`]、[搬: `crates/platform/hostim-conformance/src/signature.rs`]。架构依据 §E、§F、§Y。

## 1. 职责

- 控制台账号（`users`，三类 `account_kind`）的注册、登录、刷新、登出、MFA、口令。
- 三个 audience 的 JWT 签发与校验；刷新会话持久化。
- `TenantContext` 注入、system tenant 处理、`X-Tenant-Id` 切换。
- Casbin（domain = tenant）策略、角色、菜单同步。
- 宿主 App（`host_app`）与 Host Key 管理、分发面 HMAC 签名校验。
- 不负责终端用户（`mp_auth.mp_user`，见 `mp-auth.md`）。

## 2. 模块树

```text
mp-identity/src/
  service/auth.rs          [搬: services/auth.rs] AuthService（§3）
  service/user.rs          [搬: services/user.rs] UserService
  service/tenant.rs        [搬: services/tenant.rs] TenantService + system tenant 常量
  service/menu.rs          [搬: services/menu.rs] MenuService::build_tree / filter_by_permission
  service/casbin.rs        [搬: services/casbin.rs, casbin_adapter.rs] CasbinService、DatabaseAdapter
  service/mfa.rs           [新] TOTP enroll / verify / disable
  service/host_app.rs      [新] HostAppService（§7）
  signature.rs             [搬: hostim-conformance/src/signature.rs] 改为 mp 规范串（§8）
  repository/{user,tenant,menu,casbin,refresh_session,host_app,mfa}.rs  trait + diesel_impl
  api/{auth,user,menu,casbin,host_app}.rs
```

## 3. `AuthService` 与按 audience 的 JWT

[参: `services/auth.rs:35-45` `Claims`、`:223` `login`、`:400` `validate_token`、`:512` `refresh_token`、`:586` `revoke_refresh_token`]。去掉 IM 专属字段（`app_id`、`device_id`、`protocol_session_id`），新增 audience 与账号类型。

```rust
#[derive(Serialize, Deserialize)]
pub struct Claims {
    pub iss: String,            // "mp-platform"
    pub jti: Uuid,
    pub sub: String,            // users.public_id 的 mp_usr_ ref
    pub uid: i64,               // users.id（内部）
    pub tenant_id: Uuid,
    pub aud: Audience,          // mp-dev | mp-tenant | mp-ops
    pub kind: AccountKind,      // developer | tenant_staff | operator
    pub sid: Uuid,              // mp_identity.console_session.id
    pub mfa: bool,              // 本会话已通过 TOTP
    pub exp: i64, pub iat: i64, pub token_type: TokenType /* access | refresh */,
}
pub enum Audience { Dev, Tenant, Ops }
impl Audience {
    pub fn from_path_prefix(path: &str) -> Option<Self>;            // /api/v1/dev → Dev …
    pub fn secret(&self, cfg: &JwtConfig) -> &Secret<String>;       // JWT_SECRET_DEV / _TENANT / _OPS
    pub fn access_ttl(&self) -> Duration { Dev|Tenant => 1h, Ops => 30min }
    pub fn refresh_ttl(&self) -> Duration { Dev => 7d(无空闲限制), Tenant => 绝对 12h(空闲 2h), Ops => 绝对 8h(空闲 30min) }   // 与 security/authn-authz.md §7 一致
    pub fn max_sessions(&self) -> usize { Dev => 10, Tenant => 5, Ops => 2 }
    pub fn mfa_required(&self, user: &UserRoles) -> bool;          // Ops 全部；Tenant 的 tenant_owner/tenant_admin；Dev：是任一 active 组织的 owner；tenant_settings.auth_policy.force_mfa_roles 可追加
}
```

登录算法 `login(aud, username, password, captcha?, totp?)`：

1. `sign_in_throttle` 检查（`subject = aud:username`）：`failures ≥ 5` 要求 `captcha`；`locked_until > now` → `AuthFailed`（不区分，防枚举）[搬: `api/auth.rs` 限流器语义]。
2. 由 `mp_identity.locate_console_account` 按当前面定位账号，再在对应租户读取凭据。
3. argon2id 校验 [搬: `hash_password`:765]；失败 → `failures += 1`。
4. `kind` 与 `aud` 必须匹配（developer↔Dev、tenant_staff↔Tenant、operator↔Ops），否则 `AuthFailed`。
5. 用户 `status != active` → `UserDisabled`；租户 `state` ≠ active → `TenantInactive` / `TenantSuspended`（Dev 面允许 `pending` 租户登录仅为了接受邀请）。
6. `mfa_required && users.mfa_enabled`：无 `totp` → 创建 `mfa_challenge(subject_kind='console', subject_id=uid, method='totp', expires 5min)`，返回 `MfaRequired` 带 `details.challenge_id`；有 `totp` → §4 校验。`mfa_required && !mfa_enabled` → 签发 token 但 `mfa=false`，前端强制进入 enroll；Casbin 中间件对 `mfa=false` 的会话只放行 `auth.mfa.*`、`auth.user_info`、`auth.logout`。
7. 当该账号在当前面到达 `max_sessions` 时，吊销最早创建的会话。创建控制台会话和首代刷新摘要后签发 JWT 与 `mpcr_`，并写入 `auth.login` 审计和 `ConsoleLogin` 分析事件。

成功登录在同一 PostgreSQL 事务提交会话、首代刷新摘要、成功审计及 `ConsoleLogin`。事件载荷包含 `aud` 和十六进制 `uid_hash`。摘要以部署的 `CONSOLE_THROTTLE_KEY` 派生密钥，按登录分析用途区分域，输入租户 UUID 与内部账号 ID。口令登录、直接 TOTP 登录和完成登录 MFA 挑战都在签发会话时记录事件。刷新和已登录用户的二次认证沿用现有认证审计。分析写入失败时签发事务回滚，客户端收到 1003，可以重试登录。

控制台登录路由由 `mount_login` 在受保护的控制台 scope 前注册。构造 `ConsoleLogin` 时提供 `ConsoleSignInThrottle` 和 `ConsoleLoginPolicy`，策略在口令校验后决定 MFA 状态。返回令牌的响应使用 `Cache-Control: no-store`。

控制台进程使用同一部署密钥对 `aud:规范化用户名` 做 HMAC，数据库保存 `console:mp-<面>:<摘要>`。同一主体的阈值判断、口令校验和失败计数由 PostgreSQL 事务级锁串行。连续 5 次失败后，先通过已注入的 `ConsoleCaptchaVerifier` 验证凭证，再允许校验口令。验证码校验在持锁事务外执行。第 10 次失败后锁定 15 分钟，锁期内所有尝试返回 1100，锁期结束时可从零开始尝试。持久会话签发在同一事务中清零该主体的计数，写入失败时计数随事务一起回滚。

正式进程在三面 Bearer 鉴权前挂载登录、刷新和登录 MFA 验证。签发与鉴权共享 PostgreSQL 会话目录。MFA 登记使用 Redis 和 KMS，已经登记的 MFA 密钥由 KMS 解封后校验。验证码服务接收带服务 Bearer 的 `POST {"response":"<proof>"}`，以 `{"success":true}` 确认可用证明。服务应校验证明的有效期及一次性使用。拒绝返回 1100，超时和网关异常返回 1003。请求最长两秒，跟随重定向被禁用，HTTP 只允许 development 下的回环地址。

开发者使用不区分大小写的邮箱，命中多个账号时返回 1100。租户面使用当前请求的 Host 和启用的 `console` 域名绑定，运营面从系统租户查找用户名。错误口令、未知账号和错误控制台面共用 1100。凭据校验通过后才按账号和租户状态返回相应错误。签发前在账号锁内重查定位、口令散列和 MFA 启用标记，阻止凭据变更期间签发旧会话。

```rust
use mp_server::services::auth::{console_login::ConsoleLogin, console_throttle::ConsoleSignInThrottle};
use mp_server::surfaces::console_login::mount_login;

let throttle = Arc::new(ConsoleSignInThrottle::new(subject_key, clock, captcha));
let login = Arc::new(ConsoleLogin::new(pool, sessions, jwt, throttle, policy));
mount_login(cfg, login);
```

会话签发对同一账号加数据库行锁，在事务内锁定该面的候选会话，再按空闲和绝对期限筛选。Dev、Tenant、Ops 分别保留 10、5、2 个有效会话。淘汰依据创建时间，同一创建时间按会话 ID 排序。刷新会更新最后使用时间，淘汰顺序仍依据创建时间。写入新会话或刷新摘要失败时，已选会话的吊销随事务回滚。

控制台实现位于 `services/auth/console.rs`。验证先按请求所属控制台选密钥，再校验 HS256 签名、`iss`、`aud`、账号类型、系统租户边界和有效期。验签、标识或面校验失败返回 1102，令牌到期返回 1101。通过后，`JwtConsoleTokens` 将可信的 `sid`、账号、租户和面交给会话目录，确认有效后才注入控制台主体。IM 传输登录使用自身的绑定令牌。

`auth.logout` 在 PostgreSQL 事务中吊销当前签名会话。对应的 access token 与 refresh token 随即失效。Redis 按租户、面和会话 ID 保存 60 秒的 `revoked:sid` 标记。缓存未命中或服务不可用时，会话目录查询 PostgreSQL。会话 MFA 状态变化导致旧访问令牌被拒时，当前会话仍可通过新令牌认证。

```rust
use mp_server::services::auth::console::{Audience, ConsoleJwt};
use mp_server::surfaces::console::JwtConsoleTokens;

if let Some(jwt) = ConsoleJwt::from_config(&config.jwt.console, clock)? {
    let bearer = jwt.issue_access(Audience::Tenant, &persisted_identity)?;
    let verifier = JwtConsoleTokens::new(jwt, session_directory);
}
```

刷新通过摘要和预期面定位会话。进入租户事务后先锁定 `mp_identity.console_session`，再读取 `mp_identity.console_refresh_token`。旧摘要标记为已消费、新摘要插入、空闲截止时间续期在同一事务完成。绝对截止时间自登录起算。到达任一期限返回 1101。若再次收到已消费的摘要，事务先提交会话吊销，再返回 1102。已签发的 access token 通过持久会话验证即时看到吊销。

`POST /api/v1/{dev|tenant|admin}/auth/refresh` 接收 `{refresh_token}`，成功返回 `access_token`、`refresh_token`、`expires_in` 和 `user`。该入口允许访问令牌已过期的客户端更新凭据。

```rust
use mp_server::repository::diesel_impl::console_sessions::PgConsoleSessions;
use mp_server::services::auth::console::Audience;

let sessions = PgConsoleSessions::new(pool, clock);
let grant = sessions.rotate(Audience::Tenant, presented_refresh).await?;
let access_token = jwt.issue_access(Audience::Tenant, &grant.identity)?;
```

`auth.password.change` 接收 `{old, new}`，按签名会话定位当前账号。新口令至少六个字符，沿用注册校验规则。服务在事务外校验旧口令并生成带随机盐的 Argon2id 散列，随后在账号锁内复核散列和当前会话。同一事务更新口令并吊销其他会话，其访问令牌和刷新令牌立即失效。当前会话可继续访问和刷新。如果两次改密同时使用同一份旧口令，只有第一个提交可成功。

`auth.password.reset` 先发送邮件 token（Redis `mp:pwreset:{sha256}`，30 分钟有效，一次性），再接受 token 和新口令并吊销全部会话。`auth.verify_email` 见 §10，`auth.menu` 见 §6。

## 4. MFA / TOTP

[参: `0019_mfa_challenge` 设计稿；`db/schema.md` `mp_auth.mfa_challenge`]。

- 访问限制在控制台鉴权阶段应用。会话目录先核对 JWT 与持久会话，再通过租户事务读取账号当前的 MFA 要求。运营账号、租户 Owner/Admin、活跃开发组织的 Owner、租户策略指定的角色以及已登记 MFA 的账号都需要验证。角色或登记状态变化后，仍持有 `mfa=false` 凭据的用户在下一次请求收到相应限制。白名单精确匹配控制台的 HTTP 方法和目录路径。
- 登录挑战绑定租户、账号和控制台面。创建前在原租户事务内锁定账号并复核主凭据、账号状态和限流状态。已登记 MFA 且未提交 TOTP 的登录返回 1104 和 `details.challenge_id`。同一账号并发发起挑战时共享当前的五分钟有效期，重复请求不会延长有效期。
- enroll：生成 20 字节 secret（base32），在 `otpauth://totp/Owl:{username}?issuer=Owl&secret=…` 中对账号标签进行 URL 编码。Redis 键 `mp:mfa:enroll:{uid}:{tenant_id}:{sid}` 保存待确认挑战、KMS 密钥信封和十个 Argon2id 恢复码哈希，十分钟后过期。同一会话重新发起登记会替换先前挑战，明文恢复码只随登记响应返回。确认成功后将信封及恢复码哈希持久化到 `users.mfa_secret_enc` 与 `users.mfa_recovery_hashes`，并设置 `mfa_enabled = true`。
- verify（enroll 确认或登录）：RFC 6238，30s 步长，允许 ±1 步；`mfa_challenge.attempts ≥ 5` → 作废；成功 `verified_at=now`，登录路径随后签发 `mfa=true` 的 token。
- 登记确认读取当前会话的 Redis 条目，在 PostgreSQL 租户事务中重新验证会话、记录挑战尝试并启用认证器。成功时将认证器、恢复码哈希和已用时间步写入账号，并将原会话的 MFA 状态升级为 true。新 access token 使用原 `sid`，旧 access token 由于 MFA 状态变化失效。提交成功后按 Redis 原值清理待确认条目。
- 登录路径从 KMS 信封读取 TOTP 密钥，在租户事务内再次核对口令证明和信封。数据库按账号记录已接受的最大 TOTP 步，在同一事务验证挑战、更新步数、签发新会话并清除口令失败计数。错误码或重放只记录挑战失败次数，五次失败后的挑战保持锁定直至原到期时间。
- 登录挑战也可由不带 Bearer 凭据的 `auth.mfa.verify` 完成。验证时核对面、当前租户域名、账号状态和签发时的凭据摘要。恢复码先与 Argon2id 哈希校验，成功时在一次事务中消费恢复码和挑战、签发会话并清零口令失败计数。口令、账号标识或认证器变更后，关联的旧挑战失效。
- step-up（`security/authn-authz.md` §7 敏感动作）：每次 TOTP 校验成功写 Redis `mp:stepup:{sid}`（TTL 300s）；敏感动作的 handler 检查该键，不存在 → 创建 `mfa_challenge` 并返回 `MfaRequired`（1104，`details.challenge_id`），前端用 `auth.mfa.verify{challenge_id, totp}` 完成后重放原请求。Redis 不可用时敏感动作一律要求 step-up（失败关闭）。
- 敏感写入先检查同面、同身份租户、同账号与同会话的证明，再进入业务幂等事务。未通过时签发用途为 `step_up_totp` 的五分钟挑战，并发或重复签发沿用未到期挑战及其截止时间。客户端先完成 TOTP，再使用原 `X-Request-Id` 重放敏感操作。
- 已通过 MFA 的会话调用 `auth.mfa.verify` 时，服务验证 Bearer 凭据及当前会话，再按挑战绑定读取 KMS 信封。数据库事务重新核对会话、账号和信封，沿用登录共用的账号 TOTP 时间步及挑战的五次尝试上限。挑战消费、账号时间步和审计提交成功后才写入 Redis 证明，并以原 `sid` 返回访问令牌。若 Redis 写入失败，返回 503/1003，已消费的挑战仍然有效阻止重放，客户端可重新发起挑战。
- 登录直接提交 TOTP、通过无 Bearer 的登录挑战提交 TOTP、首次登记成功，均在会话事务提交后按该次验证时间保存五分钟证明。恢复码登录和刷新不会创建或续期证明。登录或登记后的证明写入失败时仍按原合同返回已提交会话的凭据，敏感操作继续要求有效证明。
- `auth.mfa.disable` 要求当前口令和未使用的有效 TOTP。运营账号、租户 Owner 及活跃开发组织 Owner 返回 1103。口令或验证码失败共享五分钟内最多五次的验证预算。成功时在同一事务内清除密钥信封、恢复码哈希和 TOTP 步，将当前会话改为 `mfa=false`，并吊销该账号其他已通过 MFA 的会话。

## 5. Casbin 模型与策略命名

模型 [搬: `crates/backend/casbin/model.conf`]，文本见 `security/authn-authz.md` §3（权威）：`r = sub, dom, obj, act`；只有一个 `g = _, _, _`，用户→角色与角色→角色继承都用 `g` 表达；`"*"` 域为平台角色。

本平台约定（[新]，策略由 `docs/product/permissions.json` 生成，`scripts/dd/product-check.mjs` 校验覆盖率 [搬]）：

| 项 | 规则 |
|---|---|
| `dom` | 租户 uuid 字符串（不再用 `tenant.domain` 文本，`resolve_casbin_domain` [搬: `middleware/casbin.rs:63`] 改为直接返回 `tenant_id.to_string()`）；system tenant 的运营角色用 `"*"` |
| `sub` | 用户：`u:{users.id}`；角色：snake_case 角色 id |
| 角色 id | 架构 §E 的 16 个：`developer_account`、`developer_owner`、`developer_admin`、`developer_editor`、`developer_viewer`、`tenant_owner`、`tenant_admin`、`tenant_reviewer`、`tenant_host_admin`、`tenant_auditor`、`platform_admin`、`platform_reviewer`、`platform_finance`、`platform_security`、`platform_auditor`、`platform_ops` |
| `obj` | 方法 ID（`api/catalog.md` 权限码，如 `dev.releases.create`），不是 URL；`CasbinGuard` 从路由的 `resource` 属性读取方法 ID [参: `middleware/casbin.rs:182 with_action`] |
| `act` | 固定 `call`（方法 ID 已含动作） |
| 继承 | `g, tenant_owner, tenant_admin, {dom}`、`g, platform_admin, <其他 platform_* 角色>, *`（角色→角色行，种子生成） |
| 开发者角色 | 每个开发者账号在其租户域只有 `g, u:{id}, developer_account, {dom}`；`developer_account` 的 `p` 行覆盖全部 `dev.*` 方法。**组织内角色**（owner/admin/editor/viewer）不进 Casbin，由 `developer_member.role` 经 `require_org_role` 判定（`mp-developer.md` §4，最小角色表即 `security/authn-authz.md` §4 的 `developer_*` 行）。因此开发者面 `auth.user_info.buttons[]` = 全部 `dev.*`，按组织的按钮显隐由前端用 `orgs[].my_role` 与生成的 `role → 方法` 映射计算 |
| 宿主级角色 | `tenant_host_admin` 的 App 范围由 `host_app_admin(host_app_id, user_id)` 表限定（`0003` 迁移补充），服务层校验 |

判定顺序（架构 §Y）：面匹配 → 租户状态 → 套餐配额（`mp-saas.md` QuotaGuard）→ Casbin → 资源归属 → 附加条件（非本人审核、第二审批人）。

`scripts/gen-sdk.mjs` 会从权限单源生成方法策略和内置角色继承。PostgreSQL 启动时先初始化平台 `*` 域，再通过身份库的受限分页入口为已有租户填充策略。创建租户时，租户记录与生成的策略在同一事务提交。控制台按 `u:{id}`、租户 UUID 或平台 `*`、方法 ID 与 `call` 执行授权。

策略缓存使用每个 API 实例的内存 enforcer。PostgreSQL 在规则写入事务内更新修订号，规则包含权限、角色及成员绑定。Redis 可用时，实例每秒检查修订号，发现变化后向命名空间内的 `mp:casbin:reload` 广播。订阅者重新读取 PostgreSQL 并使用加载完整的新 enforcer 替换旧实例。Redis 不可用时，每 25 秒检查修订号、`count(*)` 和 `max(id)`。修订号覆盖行数和最大 ID 不变的更新。

`init_default_policies(domain)` [搬: `CasbinService`]：对每个新租户写入 `permissions.json` 中租户面角色 → 方法 ID 的 `p` 行；平台面角色只在 `"*"` 域写一次。

## 6. 菜单同步

[搬: `services/menu.rs`、`api/menu`、`admin.menus.sync_policies`]。`routers`（menus）表按 `tenant_id` 保存三套菜单树（`surface ∈ {dev, tenant, admin}` 各一棵，schema §1）；`get_user_menu_tree(user, aud)`：取该 surface 全部菜单 → `filter_by_permission` 用 enforcer 对每个菜单的 `permission_code`（= 方法 ID）判定 → `build_tree`。`sync_policies` 把菜单上的按钮码补齐为 `p` 行（幂等）。

`auth.user_info` 返回 `buttons[]` = 对该用户 `enforcer.get_implicit_permissions_for_user(sub, dom)` 中的方法 ID 全集。

控制台资料按签发会话的账号标识读取。开发者面下发全部 `dev.*` 按钮和活跃组织中该账号的角色，组织权限由成员关系决定。租户和运营按当面方法 ID 执行同一 Casbin 判定以计算按钮。租户 i18n 覆盖摘要随词条内容变化。菜单查询只读取当前面、当前租户及全局菜单，按 `permission_code` 过滤，并保留有可见子项的目录。

开发种子使用三个前端 `menu-keys.json` 生成随服务编译的 `*_menu_seeds.json`，校验与 Elegant Router 的 key、层级及路径一致。菜单可见性由各节点绑定的 catalog 方法决定，清单里的前端角色不会产生后端授权。纯目录由有权限的子项决定是否显示，常量路由由客户端注册。开发账号通过 `mp-server seed console-demo` 安装到指定的开发库。开发者归属示例租户及其组织，租户员工为审核员，运营账号归属系统租户并按现有流程完成 MFA。种子在一个事务内写入，并校验环境、既有账号身份与菜单字段，重复执行时保留账号密码和 MFA 状态。

## 7. `TenantContext`、`TenantTx` 使用规则与 system tenant

[搬: `middleware/tenant.rs`]。`TenantContext{tenant_id, tenant_domain, tenant_status, is_system_admin}` 保留；`SYSTEM_ADMIN_TENANT_ID = 0000…` [搬]。

- 中间件行为：无 `AuthenticatedUser` → 跳过（公开接口）[搬]；`user.tenant_id == system` → `is_system_admin=true`；**admin 面**且带 `X-Tenant-Id` → 校验目标租户存在，`TenantContext.tenant_id = 目标`，`acting_as = Some(target)`；非 system tenant 用户带此头 → 忽略（api-conventions §6）。
- 租户状态：`suspended` → `TenantSuspended`；`pending` → `TenantInactive`（Dev 面登录与邀请接受除外）；`tombstoned` → `TenantNotFound`。
- 使用规则：handler 用 `TenantTx::run(conn, ctx.tenant_id, …)`；`is_system_admin && acting_as.is_none()` 的跨租户列表用 `TenantTx::run_system(OpsReadonly)`；写操作在 system 上下文下只允许 `db/schema.md` §12 白名单。
- Dist 面：`HostSignature` 中间件校验后注入 `TenantContext{tenant_id = host_app.tenant_id, is_system_admin=false}` 和 `HostContext{host_app_id, host_key_id, environment}`。

## 8. 宿主 App 与 Host Key

### 宿主仓储

`HostAppRepository` 接收调用方的数据库连接，创建、查找与子表写操作都用 `TenantTx` 固定租户。外层事务回滚会一起撤销宿主和密钥写入。管理员授权同时核对宿主和用户的租户。读取管理员时按同一规则忽略历史错配记录。管理侧的密钥列表只返回元数据，例如环境、状态和到期时间。

```rust
use mp_server::repository::{diesel_impl::host_app::DieselHostAppRepository, HostAppRepository};

let repo = DieselHostAppRepository;
if let Some(host) = repo.find_host(connection, tenant_id, host_ref)? {
    let administrators = repo.admin_ids(connection, tenant_id, host.id)?;
    let keys = repo.list_keys(connection, tenant_id, host.id)?;
}
```

分发鉴权前还没有可信租户。`mp_dist.lookup_host_signing_key` 以一个 `host_key` 精确查找，用于返回真实租户、宿主状态和 KMS 信封。分发角色通过此函数查找签名材料，宿主密钥表的直接读取授权继续遵守域边界。轮换密钥只在到期时刻之前可读，吊销、过期及无到期时间的轮换密钥均返回空。宿主密钥编号、摘要和信封参数在 Diesel SQL 探针中脱敏。

### 宿主服务

`HostAppService`（[新]，表 `mp_identity.host_app`、`host_app_key`）：

```rust
pub struct HostAppService { repo: Arc<dyn HostAppRepository>, quota: Arc<dyn QuotaGuard>, audit: Arc<AuditLogManager> }
impl HostAppService {
    pub async fn create(&self, ctx: &TenantContext, actor: i64, req: CreateHostApp) -> Result<HostApp, ErrorCode>;       // 配额 max_host_apps
    pub async fn create_key(&self, ctx, actor, host_app_id, env: Environment) -> Result<(HostKey, Secret<String>), ErrorCode>;
    pub async fn rotate_key(&self, ctx, actor, key_id) -> Result<(HostKey, Secret<String>), ErrorCode>;  // 旧 key → rotating，expires_at = now+7d
    pub async fn revoke_key(&self, ctx, actor, key_id) -> Result<(), ErrorCode>;
    pub async fn suspend(&self, ctx, actor, host_app_id, reason) -> Result<(), ErrorCode>;              // 分发面返回 HostAppSuspended；吊销该宿主全部 manifest_token、device_session 与 refresh family（mp-auth 撤销链 R8）
    pub async fn unsuspend(&self, ctx, actor, host_app_id) -> Result<(), ErrorCode>;                   // 不恢复已吊销 token，SDK 重新建立设备会话
}
```

密钥生成：`host_key = "hk_" + base32(15 随机字节)`（`hk_` + 24 字符）；`secret = base64url(32 随机字节)`，返回明文一次；存 `secret_hash = argon2id(secret)`。**签名密钥派生**：`sign_key = HKDF-SHA256(ikm = secret, salt = host_key, info = "mp-host-sign-v1")`。IKM 和 salt 均使用交付字符串的 UTF-8 字节。服务端存储 KMS 包装后的 `sign_key_enc`。宿主与 SDK 持有 `host_key` 与 `secret`，按同一算法派生签名密钥。 [派生固定向量](../../contracts/fixtures/host-key-kdf.json)

当前 F3 服务用可信租户 ID 调用 `create(tenant_id, profile)` 和 `create_key(tenant_id, host_id, environment)`。登记时，同一数据库事务中的租户级锁覆盖实时计数与写入。签发时先检查槽位，再准备 Argon2id 摘要和 KMS 信封，最后在宿主行锁下重查槽位并写入。只有提交成功才返回明文。管理列表继续从仓储读取元数据。

```rust
let host = service.create(tenant_id, profile).await?;
let issued = service.create_key(tenant_id, host.id, HostKeyEnvironment::Production).await?;
let secret_for_one_time_response = issued.secret.expose().as_str();
```

每个宿主环境最多保留一把 `active` 密钥和一把 `rotating` 密钥。`create_key` 在已有 `active` 时返回 1304，`details.quota.name` 为 `host_keys`。轮换在宿主行锁下先吊销先前的 `rotating` 密钥，再把指定活动密钥设为 `rotating`，最后插入新密钥。服务取得宿主行锁后用注入时钟计算 168 小时宽限截止，并以同一时刻记录轮换审计。旧目标已经轮换时返回 3400。显式吊销可重试，并保留原宽限期供审计。宿主级管理员范围表 `host_app_admin` 见 schema §4。

```rust
let replacement = service.rotate_key(tenant_id, issued.key.id).await?;
service.revoke_key(tenant_id, replacement.key.id).await?;
```

配置 Redis 后，服务在 PostgreSQL 提交后删除每把变更密钥的 `mp:hostkey:{host_key}`。随后在当前部署命名空间发布 `mp:hostkey:evict`，载荷为密钥 UUID 文本。Redis 超时会计量并记录脱敏日志，调用者仍收到已提交的结果。分发面接入进程缓存时必须以当前的数据库状态为准，防止遗漏通知后继续接受已吊销的密钥。

`host_key_expirer` 由 worker 角色启动，每分钟检查宽限期。每个持有有效租约的批次最多处理 16 把 `expires_at < now` 的 `rotating` 密钥。它在同一个事务中将密钥置为 `revoked` 并写 `host_key.revoke` 状态审计，原因记录为 `grace_expired`。审计写失败时回滚该批次。Redis 配置启用时，提交后沿用显式吊销的缓存失效通知。

`HostAppService::suspend(tenant_id, host_app_id)` 将宿主状态变更与 R8 入队放在同一事务。并发或重复封禁仅提交一条待处理任务。分发鉴权立即看到暂停状态。worker 完成后，`unsuspend(tenant_id, host_app_id)` 恢复宿主访问，原清单令牌仍返回撤销状态。两个方法通过布尔值报告状态是否发生变化。

## 9. HMAC 签名校验算法（分发面）

宿主请求签名使用以下规范串。

```text
canonical = METHOD ‖ "\n" ‖ path ‖ "\n" ‖ canonical_query ‖ "\n" ‖ ts ‖ "\n" ‖ hex(sha256(body))
canonical_query = 按解码后的 key 字节序稳定排序，再用 RFC 3986 编码 key 和 value，以 "&" 连接 "k=v"
sign = lowercase_hex(HMAC-SHA256(sign_key, canonical))
```

签名保留路径的转义拼写和时间戳原文。GET 使用空 body 摘要，POST 使用原始 body 字节。查询解码将 `+` 视为空格，字面加号使用 `%2B`。规范串排除名为 `sign` 的参数。同名参数维持原有值顺序。参与签名的查询字段出现畸形转义或无效 UTF-8 时拒绝。

列表和搜索 GET 使用查询参数 `host`、`ts`、`sign`。服务端 POST 使用 `X-Host-Key`、`X-Host-Ts`、`X-Host-Sign` 请求头。两者采用同一算法。清单 GET 使用 R26 的设备清单令牌。

例如 `tag=b&q=a+b&sign=example&tag=a` 规范化为 `q=a%20b&tag=b&tag=a`。从仓库根目录运行 `scripts/dd/host-sign-vector.sh` 可用 OpenSSL 核对三个固定向量。 [签名向量](../../contracts/fixtures/host-sign-vectors.json)

宿主签名资源在解析正文前运行 `HostSignatureMiddleware`。中间件在 PostgreSQL 确认密钥有效，核对含边界的时间窗，并读取至多 1 MiB 的原始正文。验签通过后把同一份字节交给资源。解封后的 32 字节签名材料按密钥 UUID 缓存 5 分钟，仅保存在进程中。每次请求仍以数据库的当前密钥状态为准。

```rust
let guard = HostSignatureMiddleware::new(dist_pool, kms, key_ref, clock, 300);
let signed_route = web::resource("/v1/dist/launch:check")
    .app_data(web::PayloadConfig::new(1024 * 1024))
    .wrap(guard);
```

用 `with_redis(client, metrics)` 启用共享元数据。Redis 条目仅包含密钥 UUID、租户 UUID、宿主 UUID、密钥状态和环境，60 秒后过期。命中共享元数据及进程材料时，PostgreSQL 仍核对这些字段与有效期，响应只带核对结果。Redis 缺失、不可用或条目不匹配时回查完整记录。同行可通过 `subscribe_invalidations()` 订阅变更，用 `apply_next()` 清除本地签名材料。遗漏失效通知时，当前数据库状态仍会拒绝旧密钥。

配置 Redis 时，验签通过的请求用 `SET NX EX` 原子登记重放标记。并发提交同一签名时只有首次登记成功，重复请求返回 3401 `replay`。验签失败的请求不登记。Redis 无法确认登记结果时允许已验签的请求继续，并递增 `mp_host_sig_replay_check_skipped_total`。构造中间件时可用 `with_replay_ttl_secs(config.dist.host_sig_replay_ttl_secs)` 读取配置，默认 600 秒。

`/metrics` 的 `mp_host_signature_failures_total` 累计 3400 和 3401 拒绝，包括密钥无效、时间窗拒绝和重放拒绝。每次凭据拒绝写一条带错误码的运行日志，成功认证以 1% 概率记录。日志省略签名、密钥、请求正文和账号信息。签名校验结果无需新增业务审计行。

校验步骤（`HostSignatureMiddleware`）：

1. 取 `host`/`X-Host-Key`；缺失 → `HostKeyInvalid`（3400）。
2. `host_app_key` 查找（Redis 缓存 `mp:hostkey:{host_key}` 60s，只含 `key_id`、`tenant_id`、`host_app_id`、`state`、`environment`，**不含密钥**；吊销 / 轮换时主动删缓存；`sign_key` 由 `sign_key_enc` 经 KMS 解密后只放进程内缓存 5 分钟，按 `key_id` 索引，schema §4）：不存在或 `revoked` → `HostKeyInvalid`；`host_app.state=suspended` → `HostAppSuspended`（3403）；租户 `suspended` 时中间件只把状态写入 `HostContext`、不拒绝，由路由策略决定（ADR-0003）：`dist.launch.check` 返回 200 `allowed=false, reason=suspended`；清单返回 3301；其余路径 1301。
3. 本中间件只用于 POST 接口与 `dist.apps.list` / `dist.search`；清单 GET 用 `mp-dist.md` §4.1 的清单令牌，可选 `ts&sign` 不强制校验。`ts` 必须是整数秒；`|now − ts| > HOST_SIGN_WINDOW_SECS(300)` → `SignatureInvalid`（3401，`details.reason=stale`）。
4. 读 body（≤ 1 MiB，事件批次上限）计算 SHA-256，将请求变成规范串后用 HMAC 的常量时间校验比较签名。签名只接受 64 个小写十六进制字符，保证重放检查只有一种文本表示。校验失败返回 `SignatureInvalid`。
5. 重放缓存：`SET mp:hostsig:{sign} 1 NX EX 600`；已存在 → `SignatureInvalid`（`details.reason=replay`）。Redis 不可用时**跳过重放检查并计数** `mp_host_sig_replay_check_skipped_total`（可用性优先，时间窗仍限制重放范围）。
6. 注入 `HostContext`，更新 `last_used_at`（异步、每 key 每分钟最多一次）。

`HostSignatureMiddleware` 同时注入 `TenantContext`。两个上下文都来自 PostgreSQL 核实过的宿主密钥记录。Redis 命中时也读取当前状态。普通资源拒绝挂起租户，启动检查资源可以显式选择 `TenantSuspendedPolicy::PassThrough` 并按业务契约返回结果。

```rust,ignore
web::resource("/launch:check")
    .wrap(host_signature.with_tenant_suspended_policy(TenantSuspendedPolicy::PassThrough))
```

`0035_host_signing_key_usage` 在数据库中合并 60 秒内同一密钥的使用时间写入。分发角色通过限定租户、宿主和密钥的函数更新 `last_used_at`。

## 10. 控制台账号生命周期

- Dev 注册 `auth.register`：邮箱验证 token（Redis 24h）；`account_kind=developer`，`tenant_id` 由 `tenant_invite` 或注册页选择的租户决定（开发者属于一个租户，架构 §F）。
- 租户成员 `tenant.members.add`：创建 `tenant_staff` 账号 + 邀请邮件；角色写 `g`。
- 运营账号 `admin.users.*` [搬: `admin_impl/users.rs`]：`operator`，`tenant_id = system`。
- `public.users` 从启用转为禁用或被软删除时，数据库触发器在同一事务内按租户和账号撤销 `mp_identity.console_session`。旧 access 和 refresh 令牌返回 1102。恢复账号可重新登录，原会话保持已撤销，原角色关系继续有效。迁移同时处理已禁用或已软删除账号的存量会话。

## 11. 事件与审计

控制台的 `auth.login`、`auth.login.locked`、`auth.refresh`、`auth.logout` 和 `auth.mfa.enroll|verify|disable` 使用 AUTH 审计列。已识别的会话或 MFA 挑战使用签名或数据库核实的租户与账号。未经认证的登录失败归入系统租户的 `anonymous`，每次进入锁定状态额外写入一条 `auth.login.locked`。记录包含控制台面、连接对端 IP、有限长度的 User-Agent 和结果码。请求中的账号输入、口令、令牌和验证因子仅用于认证。

会话签发、轮换、吊销及 MFA 凭据变更与权威审计写入在同一 PostgreSQL 事务内完成。由 Redis 保存的待登记挑战在成功设置后追加审计，随后才返回登记凭据。`AUDIT_BACKEND=file|quickwit` 沿用权威行与异步镜像同事务入队。显式关闭审计的本地配置沿用原有语义。

其他审计动作包括 `user.create|disable`、`role.grant|revoke`、`host_app.create|suspend|unsuspend`、`host_key.create|rotate|revoke` 和 `push_credential.put|delete`。

宿主注册、封禁和解封与 STATE 审计在同一 PostgreSQL 事务提交。样例播种也记录首次注册。服务签发、轮换或吊销 Host Key 时同事务写 SECRET 审计，载荷只有内部密钥 ID 和 `[REDACTED]`。轮换行以原密钥为资源，载荷记录新密钥 ID。同一轮换中提前吊销的旧宽限密钥另有吊销记录。重复封禁、解封或吊销保持幂等，只有实际状态变化产生记录。这些内部操作使用系统主体 `host_identity`。本次操作的审计写入失败时，业务写入和撤销任务一起回滚。审计及结构化日志将 `host_key_secret` 和 `sign_key` 遮盖。

推送凭据（由 `mp-im` 实现，ADR-0001；本节仅描述存储与加密约定）`tenant.host_apps.push_credentials.put/delete`（TenantHostAdmin+，feature `im`）：凭据 KMS 信封加密写 `mp_identity.push_credential.credential_enc`，`revision += 1`；明文永不返回。登录分析 outbox 使用 `ConsoleLogin{tenant_id, aud, uid_hash}`。通知：`host_key.rotated`（邮件给 TenantHostAdmin）、`host_key.expiring`（到期前 1 天）。

`PUT /api/v1/tenant/host-apps/{host}/push/{provider}` 使用通道的 JSON 凭据对象。APNs 要求 `team_id`、`key_id`、`topic` 和 `private_key`。FCM 要求 `project_id`、`client_email` 和 `private_key`。Harmony NEXT 服务账号格式要求 `project_id`、`key_id`、`sub_account` 和 `private_key`。必填字段应为非空字符串，缺失返回 1001。宿主管理员只能管理登记在 `host_app_admin` 中的宿主，租户管理员和所有者限本租户，越权统一返回 1103。 [华为服务账号凭据](https://developer.huawei.com/consumer/en/doc/harmonyos-guides/push-jwt-token/)

例如首次写入 APNs 返回 `data={"revision":1}`，替换后返回 `data={"revision":2}`。同路径 `DELETE` 清空密文并推进版本，返回 `data={"deleted":true}`。重复删除返回 `data={"deleted":false}`。每次实际变更与凭据审计同事务写入，审计只写宿主、通道与遮盖标记。

## 12. 配置

控制台启用时需构建 `redis-cache`，使用 PostgreSQL 和 `CACHE_BACKEND=redis`，并配置 `JWT_SECRET_DEV/TENANT/OPS`（各 ≥ 32 字节且互异）、`CONSOLE_THROTTLE_KEY`（≥ 32 字节，跨实例稳定）、`CONSOLE_CAPTCHA_VERIFY_URL`、`CONSOLE_CAPTCHA_VERIFY_BEARER`、`KMS_BACKEND` 与 `KMS_CONSOLE_MFA_WRAP_REF`。三面签名密钥全部省略时，进程以未启用控制台认证的模式运行。

其他身份配置包括 `JWT_ACCESS_TTL_*`、`HOST_SIGN_WINDOW_SECS`（300）、`HOST_SIG_REPLAY_TTL_SECS`（600）、`MFA_ISSUER`（`Owl`，ADR-0008）、`LOGIN_LOCK_MINUTES`（15）和 `KMS_HOST_KEY_WRAP_REF`。

## 13. 测试点

| 层 | 用例 |
|---|---|
| L0 | 签名：固定向量（method/path/query/ts/body）与 `openssl dgst` 对照；query 排序与编码；`sign` 参数排除；±300s 边界恰好接受；篡改 body 拒绝 |
| L0 | `Audience` 交叉：用 `mp-dev` token 访问 `/api/v1/tenant` → `TokenInvalid`；TOTP ±1 步窗口；恢复码一次性 |
| L1 | 控制台会话吊销后 access token 60s 内失效；`host_app_key` rotating 期间两 key 均可签名，到期后旧 key 拒绝 |
| L1 | Casbin：`permissions.json` 全部方法 ID 在至少一个角色策略中；`tenant_reviewer` 不能调用 `tenant.settings.update` |
| L2 | 登录限流：5 次失败要求验证码，10 次锁 15 分钟；admin 面 `X-Tenant-Id` 切换后 RLS 看到目标租户数据 |
| L2 | 重放：同一 `sign` 第二次请求 401 reason=replay；Redis 断开时第二次放行且指标递增 |
