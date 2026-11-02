# Spec Delta

## Purpose

定义 Owl 平台管理后台（`web/apps/operations`）的可观察页面行为：租户与套餐、跨租户小程序与组织、复核、双人审批、运营账号与权限，以及授权中心运维，包括各平台角色可见的页面、按钮门控、调用的方法和错误状态。

## ADDED Requirements

### Requirement: scope 目录列表
`oauth_scopes` 页 MUST 只对 `buttons[]` 含 `admin.scopes.list` 的角色在菜单中下发，其余角色直接访问渲染 403。列表 MUST 调用 `admin.scopes.list` 展示 scope、当前语言标题与说明、`min_auth_tier`、是否需要同意、是否每次确认、是否租户可禁用、弃用状态；布尔与枚举列 MUST 使用 `labels.*` 文案。

#### Scenario: 无权角色
- **WHEN** PlatformFinance 访问 `/oauth/scopes`
- **THEN** 菜单中没有 scope 目录，页面渲染 403，没有 `admin.scopes.list` 请求

#### Scenario: 列表渲染
- **WHEN** PlatformAdmin 打开 scope 目录，目录中有一个已弃用的 scope
- **THEN** 该行显示「已弃用」文字标签，而不只靠颜色区分

### Requirement: scope 新增与编辑
新增（`admin.scopes.create`）与编辑（`admin.scopes.update`）表单 MUST 包含三种语言的标题与说明、`consent_required`、`reconfirm_each_time`、`tenant_disableable`、`min_auth_tier`；scope 名称只在新增时可填，编辑时只读。按钮无权限时隐藏。服务端 `1001` 的 `details.fields[]` MUST 回填到对应字段。

#### Scenario: 编辑时名称只读
- **WHEN** PlatformAdmin 打开 `phone` 的编辑表单
- **THEN** scope 名称字段不可编辑，其余字段可编辑

#### Scenario: 缺少日语标题
- **WHEN** 新增时未填 ja-JP 标题并提交，服务端返回 `1001`，`details.fields=["title_i18n.ja-JP"]`
- **THEN** ja-JP 标题输入框显示错误

### Requirement: scope 弃用
页面 MUST NOT 提供删除 scope 的操作。弃用（`admin.scopes.deprecate`）执行前 SHALL 确认，并说明「弃用后不再出现在新的授权与同意页，已有授权保持」；成功后该行显示已弃用。

#### Scenario: 弃用 scope
- **WHEN** PlatformAdmin 确认弃用 `im.session` 并成功
- **THEN** 该行状态变为已弃用，页面上没有任何删除按钮

### Requirement: 签名密钥列表
`oauth_keys` 页 MUST 只对 `buttons[]` 含 `admin.signing_keys.list` 的角色下发菜单。列表 MUST 调用 `admin.signing_keys.list` 展示 kid、算法、归属（平台默认或租户）、状态（next / current / retired，经 `labels.*`）、创建时间、激活时间、退役时间，支持按归属和状态筛选。页面 MUST 显示服务端返回的算法值，不在前端写死算法。

#### Scenario: 状态展示
- **WHEN** PlatformOps 打开签名密钥页，平台默认有 next、current、retired 各一把
- **THEN** 三行分别显示对应状态的文字标签与时间

#### Scenario: 按归属筛选
- **WHEN** 选择某个企业版租户作为归属筛选
- **THEN** 列表只显示该租户的密钥

### Requirement: 签名密钥紧急轮换
紧急轮换（`admin.signing_keys.rotate{emergency:true}`）属于危险动作，无权限时 MUST 禁用并显示所需角色。执行前 SHALL 弹出确认框，要求填写原因并说明「已签发的 id_token 立即失效，旧 key 立即移出 JWKS」。服务端返回 `1104` 时 MUST 完成 step-up 后重发；返回 `3902` 时 MUST 显示「已登记，待第二审批」与 `approval_id`，并计入顶栏待审批徽标。

#### Scenario: 进入第二审批
- **WHEN** PlatformOps 填写原因并确认紧急轮换，服务端返回 `3902` 与 `approval_id`
- **THEN** 页面显示待第二审批结果与 `approval_id`，顶栏待审批徽标加一，密钥列表不变

#### Scenario: 无权角色
- **WHEN** 拥有页面读权限但没有 `admin.signing_keys.rotate` 的角色查看页面
- **THEN** 紧急轮换按钮可见但禁用，悬停显示所需角色

### Requirement: 授权中心页面的通用状态
scope 目录与签名密钥页 MUST 使用共享状态组件覆盖 loading、empty、`1003` / `1005` 可重试错误、`1103` 的 403、`3901` 冲突和离线时禁用全部写按钮；所有写操作返回 `1104` 时 MUST 走 TOTP step-up。

#### Scenario: 离线
- **WHEN** 页面打开后网络断开
- **THEN** 顶部出现离线横幅，新增、编辑、弃用、轮换按钮全部禁用
