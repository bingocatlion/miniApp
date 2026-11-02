# Spec Delta

## Purpose

定义 Owl 租户管理后台（`web/apps/tenant`）的可观察页面行为：宿主与上架绑定、开发者组织、审核、小程序管控、终端用户、授权策略与租户设置，包括各租户角色可见的页面、按钮门控、调用的方法和错误状态。

## ADDED Requirements

### Requirement: 能力申请页签
`apps_detail` 的能力申请页签 MUST 只在当前用户 `buttons[]` 含 `tenant.apps.capabilities.decide` 时显示，列出开发者待裁决的能力与 scope 申请（申请的能力、scope 与开发者填写的用途）以及已批准项。非 TenantOwner / TenantAdmin 角色 MUST NOT 看到该页签，直接访问 SHALL 渲染 403。

#### Scenario: TenantAdmin 查看待裁决申请
- **WHEN** TenantAdmin 打开有待裁决申请的小程序详情并切到能力申请页签
- **THEN** 页面列出每个待裁决的能力或 scope 及开发者填写的用途

#### Scenario: Reviewer 直达
- **WHEN** TenantReviewer 访问 `/apps/detail/<app>?tab=caps`
- **THEN** 渲染 403 页面

### Requirement: 能力申请裁决
裁决 MUST 调用 `tenant.apps.capabilities.decide{capabilities[], scopes[], decision}`，按钮无权限时隐藏。成功后页签 SHALL 刷新，被批准的项移入已批准列表；返回 `3901`、`1001`、`1103` 时按共享状态组件处理。

#### Scenario: 批准申请
- **WHEN** TenantAdmin 批准 `phone` scope 申请并成功
- **THEN** `phone` 出现在已批准列表，待裁决列表中不再有该项

#### Scenario: 已被他人裁决
- **WHEN** 裁决返回 `3901`
- **THEN** 页面提示数据已变化并提供「查看最新」，刷新后显示最新申请状态

### Requirement: 授权策略页签读写
`settings` 的 auth-policy 页签 MUST 用 `tenant.auth_policy.get` 读取，用 `tenant.auth_policy.update` 保存，并携带 `expected_revision`；可编辑禁用 scope 列表、强制 MFA 的租户角色、终端用户来源默认值。其他设置页签的保存 MUST NOT 提交授权策略字段。页签与保存按钮按 `tenant.auth_policy.get` / `update` 门控。

#### Scenario: 保存强制 MFA 角色
- **WHEN** TenantOwner 勾选 TenantReviewer 为强制 MFA 并保存成功
- **THEN** 只发出 `tenant.auth_policy.update` 一个写请求，页面显示新的 revision

#### Scenario: 其他页签不写授权策略
- **WHEN** TenantOwner 在 branding 页签保存
- **THEN** `tenant.settings.update` 请求体不含授权策略字段

### Requirement: 禁用 scope 的确认
禁用 scope 的可选项 MUST 只包含平台标记为租户可禁用的 scope。保存前若新增了禁用项，页面 SHALL 弹出确认，说明「该租户下已有的这些 scope 授权将被撤销，小程序再请求会返回 3412」，确认后才提交。服务端以 `1001` 拒绝时 MUST 把错误回填到禁用 scope 字段。

#### Scenario: 新增禁用 phone
- **WHEN** TenantOwner 勾选禁用 `phone` 并点击保存
- **THEN** 先出现撤销影响确认框，确认后才发出 `tenant.auth_policy.update`

#### Scenario: 取消禁用确认
- **WHEN** 用户在确认框点击取消
- **THEN** 不发出保存请求，表单保留勾选

### Requirement: 授权策略 step-up 与冲突
保存返回 `1104` 时 MUST 完成 TOTP step-up 后重发；返回 `3901` 时 MUST 保留表单输入并提供「查看最新」。

#### Scenario: 冲突
- **WHEN** `tenant.auth_policy.update` 返回 `3901`
- **THEN** 表单保留勾选，提示已被他人修改，点击「查看最新」后重新读取并更新 `expected_revision`

### Requirement: 终端用户列表与封禁
`users` 页 MUST 调用 `tenant.users.list` 分页展示终端用户与状态（文案经 `labels.*`）。封禁（`tenant.users.ban`）属于危险动作，无权限时 MUST 禁用并显示所需角色，执行前 SHALL 弹出确认框；解封（`tenant.users.unban`）无权限时隐藏。成功后该行状态刷新。

#### Scenario: 封禁用户
- **WHEN** TenantAdmin 对正常用户执行封禁并确认成功
- **THEN** 该行状态变为已封禁，操作列显示解封

#### Scenario: Auditor 无法进入
- **WHEN** TenantAuditor 访问 `/users`
- **THEN** 菜单中没有终端用户，直接访问渲染 403

### Requirement: 终端用户授权记录与撤销
`users_detail` MUST 调用 `tenant.users.get` 与 `tenant.users.authorizations.list` 显示用户资料、状态和其对各小程序的授权（小程序、scope、授权时间）。撤销授权（`tenant.users.authorizations.revoke`）属于危险动作，无权限时 MUST 禁用；执行前 SHALL 确认，成功后该授权从列表移除。详情页同样提供封禁入口。

#### Scenario: 撤销授权
- **WHEN** TenantAdmin 撤销某用户对「城市公交」的授权并成功
- **THEN** 该授权从列表移除，并提示立即生效

#### Scenario: 用户不存在
- **WHEN** `tenant.users.get` 返回 `1002`
- **THEN** 渲染 404 状态，不显示授权列表

### Requirement: 开放能力页面的通用状态
能力申请、授权策略、终端用户页面 MUST 使用共享状态组件覆盖 loading、empty、no-results、`1003` / `1005` 可重试错误、`1103` 的 403、离线时禁用全部写按钮。

#### Scenario: 列表为空
- **WHEN** `tenant.users.list` 返回 0 条且无筛选
- **THEN** 显示空状态说明，不显示批量操作
