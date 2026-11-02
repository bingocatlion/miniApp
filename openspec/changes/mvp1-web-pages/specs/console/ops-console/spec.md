# Spec Delta

## Purpose

定义 Owl 平台管理后台（`apps/operations`，aud `mp-ops`）业务页面的可观察行为：运营登录、按角色门控的首页待办、跨租户小程序管控（含双人审批结果）、运营账号与访问控制（角色、菜单、Casbin 策略）。

## ADDED Requirements

### Requirement: 运营登录强制 TOTP
运营登录页 MUST 只提供口令登录与 TOTP 两个子模块，不提供注册与找回口令入口。提交口令后返回 `1104` 时 SHALL 进入 `totp` 子模块；未登记 TOTP 的运营账号登录后 MUST 进入登记流程（`auth.mfa.enroll` → `auth.mfa.verify`），完成后才加载菜单。

#### Scenario: 已登记账号登录
- **WHEN** 运营人员提交正确口令，`auth.login` 返回 `1104`
- **THEN** 页面切换到 TOTP 输入，提交正确动态码后进入首页并加载菜单

#### Scenario: 首次登录登记 TOTP
- **WHEN** 新建的运营账号首次登录，会话为 MFA 受限状态
- **THEN** 页面显示 TOTP 二维码与恢复码，校验成功后进入首页

### Requirement: 首页待办卡片按角色门控
运营首页 `home` MUST 只显示当前角色可读、且目标路由已存在于当前菜单的待办与统计卡片；卡片对应的读方法不在 `buttons[]` 中时 SHALL 隐藏该卡片，而不是显示后报 `1103`。卡片点击进入对应路由。

#### Scenario: 安全角色首页
- **WHEN** PlatformSecurity 登录后打开首页
- **THEN** 显示「小程序」卡片，点击进入 `/apps`；不显示其不可读的卡片

#### Scenario: 卡片读方法无权限
- **WHEN** 某角色不具备某卡片的读方法
- **THEN** 该卡片不渲染，页面不发出该读方法请求

### Requirement: 跨租户小程序列表
`apps` 页 MUST 以 `admin.apps.list` 列出全平台小程序，顶栏租户切换器选中租户时只显示该租户的数据（请求头 `X-Tenant-Id`），未选中时显示全部租户并显示租户列。行详情以 `admin.apps.get` 加载。列表读方法不在 `buttons[]` 中的角色进入页面时 SHALL 隐藏列表并显示无权限说明。

#### Scenario: 按租户过滤
- **WHEN** PlatformAdmin 在顶栏选择租户「星河零售」
- **THEN** 小程序列表重新请求并只显示星河零售的小程序

#### Scenario: 状态枚举翻译
- **WHEN** 列表中有 `listing=platform_offline` 的小程序
- **THEN** 该列显示 `labels.listing.platform_offline` 的译文，不直出枚举值

### Requirement: 强制下架走双人审批
「强制下架」（`admin.apps.force_offline`）为危险动作，MUST 在确认对话框中填写原因并输入小程序名称二次确认，提交前完成 MFA step-up。服务端返回 `3902` 时 SHALL 显示「已登记，待第二审批」与 `approval_id`，并说明动作尚未执行，列表中该小程序状态不变。无权角色看到禁用的按钮及所需角色说明。

#### Scenario: 发起强制下架
- **WHEN** PlatformSecurity 对 listed 小程序填写原因、确认名称并提交，服务端返回 `3902`
- **THEN** 页面显示待第二审批结果与 `approval_id`，该行 `listing` 仍为 listed

#### Scenario: 审核员无下架权限
- **WHEN** PlatformReviewer 查看小程序列表
- **THEN** 「强制下架」按钮可见但禁用，悬停提示需要 PlatformAdmin 或 PlatformSecurity

### Requirement: 小程序封禁与恢复
「封禁」（`admin.apps.suspend`）为危险动作，需填写原因并确认，对无权角色禁用不隐藏。「恢复」（`admin.apps.restore`）只对 `listing=platform_offline` 的小程序可用。所有 `admin.*` 写操作 MUST 在 5 分钟 step-up 有效期外先完成 TOTP 验证。

#### Scenario: step-up 过期后封禁
- **WHEN** step-up 已过期的 PlatformAdmin 提交封禁，服务端返回 `1104`
- **THEN** 弹出 TOTP 输入，验证成功后自动重新提交封禁请求

#### Scenario: 恢复按钮可用性
- **WHEN** 小程序 `listing=tenant_offline`
- **THEN** 「恢复」按钮不可用

### Requirement: 运营账号管理
`users` 页 MUST 以 `admin.users.list/get` 展示运营账号与角色、状态，并以 `admin.users.create/update/disable/enable/reset_password` 维护；仅 PlatformAdmin 可进入。停用与重置口令为需确认的动作，确认后才发出请求。

#### Scenario: 停用账号
- **WHEN** PlatformAdmin 对某运营账号点击「停用」并确认
- **THEN** 调用 `admin.users.disable`，该行状态变为停用并出现「启用」

#### Scenario: 取消停用
- **WHEN** PlatformAdmin 点击「停用」后在确认对话框点击取消
- **THEN** 不发出 `admin.users.disable` 请求，账号状态不变

### Requirement: 角色、菜单与 Casbin 策略
`access_roles`、`access_menus`、`access_policies` MUST 分别以 `admin.roles.*`、`admin.menus.*`、`admin.policies.*` 读写，仅 PlatformAdmin 可进入。菜单页以树展示三个面的菜单，修改后通过 `admin.menus.sync_policies` 同步策略并提示结果。种子策略 SHALL 只读显示，不提供删除。删除角色、菜单、策略为危险动作，需确认。

#### Scenario: 同步菜单策略
- **WHEN** PlatformAdmin 修改菜单后点击「同步策略」
- **THEN** 调用 `admin.menus.sync_policies`，成功后提示同步完成

#### Scenario: 种子策略只读
- **WHEN** PlatformAdmin 在策略列表中查看种子策略行
- **THEN** 该行没有删除操作，并标记为种子策略

#### Scenario: 分配角色
- **WHEN** PlatformAdmin 在角色页把用户分配到某角色并确认
- **THEN** 调用 `admin.roles.assign`，角色成员列表出现该用户

### Requirement: 页面状态与多语言
运营后台 MVP1 页面 MUST 使用共享状态组件呈现 loading、empty、no-results、可重试错误（`1003`/`1005`）、403（`1103`）、`3901` 冲突、`3902` 待审批与离线；正文与枚举 MUST 使用 `page.*`、`labels.*`、`error.*` 词条，三种语言 key 集合相等，对外名称为 Owl。

#### Scenario: 菜单修改冲突
- **WHEN** 编辑菜单项保存时返回 `3901`
- **THEN** 表单保留输入，显示「已被他人修改」与「查看最新」

#### Scenario: 英文界面
- **WHEN** 运营人员切换为 en-US 后打开 `access_roles`
- **THEN** 页面正文与按钮显示英文，无残留中文

### Requirement: MVP1 最小审批页
平台管理后台 MUST 在 MVP1 提供 `approvals` 页，以 `admin.approvals.list` 列出待第二审批的动作（动作、目标、发起人、原因、到期时间）。本人发起的审批行 SHALL 禁用批准与驳回按钮。批准调用 `admin.approvals.approve`（需 step-up），驳回调用 `admin.approvals.reject` 且原因必填。过滤、详情与顶栏徽标不在 MVP1 范围。

#### Scenario: 不能批准本人发起的审批
- **WHEN** 运营 A 强制下架某小程序得到 `3902`，随后打开 `approvals`
- **THEN** 该审批行的批准与驳回按钮处于禁用状态，并提示不能审批本人发起的动作

#### Scenario: 另一运营批准后生效
- **WHEN** 有审批权限的运营 B 在 `approvals` 批准该审批并完成 step-up
- **THEN** 审批行变为 `executed`，该小程序在 `apps` 列表中显示为 `platform_offline`

#### Scenario: 驳回必须填写原因
- **WHEN** 运营 B 点击驳回但未填写原因
- **THEN** 不发出 `admin.approvals.reject` 请求，原因字段标红提示必填
