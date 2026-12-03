# Spec Delta

## Purpose

定义开发者、租户、运营三个控制台账号的登录、令牌签发与刷新、会话上限、MFA 基础流程、Casbin 租户域与按钮码下发行为，使三套控制台凭据互不通用且吊销即时可见。

## ADDED Requirements

### Requirement: 三面 audience 隔离
系统 SHALL 按路径前缀确定 audience（`/api/v1/dev` → `mp-dev`，`/api/v1/tenant` → `mp-tenant`，`/api/v1/admin` → `mp-ops`），三个 audience 使用互相独立的签名密钥（`JWT_SECRET_DEV/TENANT/OPS`，各 ≥ 32 字节）签发 HS256 access token；任一面签发的 token 在其他面 MUST 被拒绝并返回 `TokenInvalid`（1102）。

#### Scenario: 开发者 token 访问租户面
- **WHEN** 持 `mp-dev` access token 调用 `GET /api/v1/tenant/user/info`
- **THEN** 响应 HTTP 401、`code=1102`

#### Scenario: 密钥长度不足拒绝启动
- **WHEN** `JWT_SECRET_OPS` 配置为 16 字节
- **THEN** 服务启动失败并在日志中指明该配置项，不监听端口

### Requirement: 登录凭据与账号类型校验
`auth.login` SHALL 用 argon2id 校验口令，并要求账号 `account_kind` 与面匹配（developer↔dev、tenant_staff↔tenant、operator↔ops，运营账号必须属于 system tenant）；口令错误、账号不存在或类型不匹配一律返回 `AuthFailed`（1100），不区分原因。

#### Scenario: 运营账号在开发者面登录
- **WHEN** `account_kind=operator` 的账号以正确口令调用 `POST /api/v1/dev/auth/login`
- **THEN** 响应 `code=1100`，响应体与口令错误时完全相同

#### Scenario: 账号禁用
- **WHEN** `users.status` 非 active 的租户人员以正确口令登录租户面
- **THEN** 响应 `code=1200`（`UserDisabled`）

### Requirement: 登录时的租户状态判定
登录与每次已认证请求 SHALL 检查所属租户状态：`suspended` → `TenantSuspended`（1301），`pending` → `TenantInactive`（1303），`tombstoned` → `TenantNotFound`（1300）；唯一例外是开发者面允许 `pending` 租户的开发者登录以接受邀请。

#### Scenario: 租户封禁后登录
- **WHEN** 所属租户 `state=suspended` 的租户人员登录
- **THEN** 响应 `code=1301`

#### Scenario: pending 租户的开发者
- **WHEN** 所属租户 `state=pending` 的开发者在开发者面登录
- **THEN** 登录成功并签发 token

### Requirement: 登录失败限流
系统 SHALL 以 `aud:username` 为主体记录连续失败：失败 ≥ 5 次后登录请求必须携带 `captcha`，失败 ≥ 10 次锁定 15 分钟（`LOGIN_LOCK_MINUTES`），锁定期内无论口令是否正确均返回 `AuthFailed`（1100）；成功登录清零计数。

#### Scenario: 第 6 次登录未带验证码
- **WHEN** 同一主体已连续失败 5 次，第 6 次请求不带 `captcha`
- **THEN** 响应 `code=1100`，且不校验口令

#### Scenario: 锁定期内口令正确
- **WHEN** 主体已连续失败 10 次，10 分钟后用正确口令登录
- **THEN** 响应 `code=1100`；15 分钟后再次登录成功

### Requirement: 按面的令牌有效期
access token SHALL 为 JWT，`dev`、`tenant` 有效期 1 小时，`ops` 30 分钟；refresh token 有效期为 `dev` 7 天（无空闲限制）、`tenant` 空闲 2 小时且绝对 12 小时、`ops` 空闲 30 分钟且绝对 8 小时；超出任一期限的刷新返回 `TokenExpired`（1101）。

#### Scenario: 运营会话空闲超时
- **WHEN** 运营账号的 refresh token 在最后一次使用 31 分钟后调用 `auth.refresh`
- **THEN** 响应 `code=1101`，需要重新登录

#### Scenario: access token 过期
- **WHEN** 租户面 access token 签发 61 分钟后访问租户面接口
- **THEN** 响应 `code=1101`

### Requirement: 不透明 refresh token 轮换与重用检测
refresh token SHALL 为 `mpcr_` + base64url(32 字节 CSPRNG)，服务端只存 SHA-256；每次 `auth.refresh` 作废旧 refresh 并签发新 refresh（同一会话 `sid`）；已作废的 refresh 再次出现时 MUST 吊销整个会话并返回 `TokenInvalid`（1102）。

#### Scenario: 刷新后重用旧 refresh
- **WHEN** 用 refresh R1 刷新得到 R2 后，再次用 R1 调用 `auth.refresh`
- **THEN** 响应 `code=1102`，且随后用 R2 刷新也返回 `code=1102`

#### Scenario: 库内不存明文
- **WHEN** 登录成功后查询 `mp_identity.console_session` 和 `mp_identity.console_refresh_token`
- **THEN** 表中只有 `token_hash`，不存在以 `mpcr_` 开头的列值

### Requirement: 会话吊销即时生效
access token 校验 SHALL 同时确认其 `sid` 对应会话仍有效；`auth.logout` 吊销当前会话；`auth.password.change` 吊销该用户其他全部会话；账号禁用吊销其全部会话；吊销后已签发的 access token MUST 在 60 秒内被拒绝（1102）。

#### Scenario: 登出后旧 access token
- **WHEN** 调用 `auth.logout` 后 60 秒，用同一 access token 访问 `auth.user_info`
- **THEN** 响应 `code=1102`

#### Scenario: 改密吊销其他会话
- **WHEN** 用户在设备 A 调用 `auth.password.change` 成功
- **THEN** 设备 B 的 refresh token 刷新返回 `code=1102`，设备 A 会话仍可用

### Requirement: 并发会话上限
同一用户在同一 audience 的有效会话数 SHALL 不超过 `dev` 10、`tenant` 5、`ops` 2；新登录使会话数超限时 MUST 吊销该用户在该面最早创建的会话，而不是拒绝新登录。

#### Scenario: 运营第三次登录
- **WHEN** 运营账号已有 2 个有效会话 S1（较早）与 S2，再次登录
- **THEN** 新会话签发成功，S1 的 refresh 刷新返回 `code=1102`，S2 仍有效

### Requirement: MFA 强制与受限会话
`ops` 全部账号、`tenant_owner`/`tenant_admin`、任一组织 Owner 的开发者 SHALL 被要求 MFA：已启用 TOTP 而登录未带 `totp` → `MfaRequired`（1104）并在 `details.challenge_id` 返回 5 分钟有效的挑战；未启用 TOTP → 签发 `mfa=false` 的 token，该会话只能调用 `auth.mfa.*`、`auth.user_info`、`auth.logout`，其他接口返回 1103。

#### Scenario: 已启用 TOTP 的运营登录
- **WHEN** 已启用 TOTP 的运营账号只提交用户名口令登录
- **THEN** 响应 `code=1104` 且 `details.challenge_id` 非空

#### Scenario: 未启用 TOTP 的受限会话
- **WHEN** 未启用 TOTP 的运营账号登录后调用 `GET /api/v1/admin/menu/user`
- **THEN** 响应 `code=1103`；调用 `POST /api/v1/admin/auth/mfa:enroll` 成功

### Requirement: TOTP 登记与校验
`auth.mfa.enroll` SHALL 生成 20 字节 base32 密钥与 `otpauth://totp/Owl:{username}?issuer=Owl&secret=…` URI 及 10 个一次性恢复码；`auth.mfa.verify` 按 RFC 6238（30 秒步长、允许 ±1 步）校验，同一挑战失败 ≥ 5 次作废；校验成功后签发 `mfa=true` 的 token。

#### Scenario: 相邻时间步
- **WHEN** 提交的 TOTP 为前一个 30 秒步长的值
- **THEN** 校验通过；提交前两个步长的值则失败

#### Scenario: 挑战尝试耗尽
- **WHEN** 同一 `challenge_id` 连续 5 次提交错误 TOTP 后第 6 次提交正确值
- **THEN** 校验失败，需重新登录获取新挑战

#### Scenario: 恢复码一次性
- **WHEN** 同一恢复码第二次用于校验
- **THEN** 校验失败

### Requirement: Casbin 域为租户 UUID
授权判定 SHALL 使用 `dom = 租户 UUID 字符串`、`sub = u:{users.id}` 或角色 id、`obj = 方法 ID`、`act = call`；平台角色只存在于 `*` 域；迁移 `0001b_casbin_domain_uuid` MUST 把旧策略中的域名文本一次性改写为对应租户 UUID，改写后无残留域名文本行。

#### Scenario: 旧策略迁移
- **WHEN** 数据库中存在 `casbin_rule.v1 = 'acme.example.com'` 的旧行并执行迁移
- **THEN** 该行 `v1` 变为对应租户的 UUID 字符串，且 `casbin_rule` 中不再有非 UUID、非 `*` 的域值

#### Scenario: 跨租户域拒绝
- **WHEN** 租户 A 的 `tenant_admin` 以租户 B 的域执行 `enforce(u:{id}, B, tenant.settings.update, call)`
- **THEN** 判定为拒绝，接口返回 `code=1103`

### Requirement: 按钮码与动态菜单下发
`auth.user_info` SHALL 返回 `buttons[]` = 该用户在当前租户域的隐式权限方法 ID 全集；开发者面 `buttons[]` 为全部 `dev.*` 方法 ID，并返回 `orgs[{org_ref, name, my_role}]` 供按组织过滤；`auth.menu` 返回按 `surface` 取出并以菜单 `permission_code` 经 Casbin 过滤后的菜单树。

#### Scenario: 审核员菜单
- **WHEN** 仅有 `tenant_reviewer` 角色的账号调用 `auth.menu`
- **THEN** 菜单树不含 `permission_code = tenant.settings.update` 的节点，`buttons[]` 含 `tenant.reviews.decide`

#### Scenario: 开发者组织角色
- **WHEN** 某开发者在组织 O1 为 owner、在 O2 为 viewer，调用 `auth.user_info`
- **THEN** `orgs[]` 含 `{O1, my_role: owner}` 与 `{O2, my_role: viewer}`，`buttons[]` 含 `dev.apps.delete`

### Requirement: 策略变更跨实例生效
策略、角色或成员变更写库后，所有实例 SHALL 在 5 秒内（Redis 可用时经 `mp:casbin:reload` 广播）或 30 秒内（Redis 不可用时以 `count(*)`、`max(id)` 指纹轮询）重载 enforcer。

#### Scenario: Redis 不可用时授予角色
- **WHEN** Redis 断开期间在实例 1 为用户授予 `tenant_auditor`
- **THEN** 30 秒内该用户在实例 2 调用 `tenant.audit.list` 不再返回 1103
