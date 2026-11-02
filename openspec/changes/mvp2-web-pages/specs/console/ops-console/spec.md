# Spec Delta

## Purpose

定义 Owl 平台管理后台（`apps/operations`）页面的可观察行为：各平台角色看到的页面与按钮、调用的 `admin.*` 方法、高危动作的第二审批与 MFA step-up、错误码处理与状态，使平台运营方能开通与管控租户、复核版本并处理高危操作。

## ADDED Requirements

### Requirement: 运营写操作的 MFA step-up
运营后台的 `admin.*` 写操作返回 `1104 MfaRequired`（带 `details.challenge_id`）时，页面 MUST 弹出 TOTP 输入框，验证通过后用同一 `request_id` 重提原请求，已填的表单与原因保留；用户取消时不重提，原弹窗保持打开。

#### Scenario: 封禁前需要 step-up
- **WHEN** PlatformSecurity 提交封禁租户，服务端返回 `1104`
- **THEN** 弹出 TOTP 输入框；输入正确后原请求以同一 `request_id` 重新提交

#### Scenario: 取消 step-up
- **WHEN** TOTP 输入框弹出后用户点击取消
- **THEN** 不发出重提请求，封禁弹窗中已填的原因仍然保留

### Requirement: 第二审批登记结果
任何 `admin.*` 写操作返回 HTTP 202 与 `3902 SecondApprovalRequired` 时，页面 MUST 显示「已登记，待第二审批」结果并展示 `details.approval_id`，SHALL NOT 提示动作已执行，也不改变列表中目标对象的状态；同时把该 `approval_id` 加入本人发起的待审批集合。

#### Scenario: 封禁租户进入审批
- **WHEN** PlatformAdmin 提交封禁租户，返回 `3902`，`details.approval_id='apv_1'`
- **THEN** 弹窗显示「已登记，待第二审批（apv_1）」，租户列表中该租户仍为 `active`（AC-TNT-07）

#### Scenario: 不重复执行
- **WHEN** 收到 `3902` 后用户关闭结果弹窗
- **THEN** 页面不自动重提原请求

### Requirement: 本人发起的待审批徽标
顶栏 MUST 显示本人发起、仍处于 `pending` 的审批数量。当前用户的 `buttons[]` 含 `admin.approvals.list` 时，页面每 15 秒调用一次 `admin.approvals.list`，在客户端按 `approval_id` 匹配状态；审批变为 `executed`、`rejected` 或 `expired` 时从徽标移除并给出通知。

#### Scenario: 审批被执行
- **WHEN** 徽标中有 `apv_1`，下一次轮询返回 `apv_1` 的状态为 `executed`
- **THEN** 徽标数减 1，并提示「审批 apv_1 已执行」

#### Scenario: 审批过期
- **WHEN** 轮询返回 `apv_1` 的状态为 `expired`
- **THEN** 徽标数减 1，并提示该审批已过期、需要重新发起

### Requirement: 双人审批队列
`approvals` 页 MUST 调用 `admin.approvals.list` 列出审批：动作、目标对象、发起人、原因、发起时间、到期时间（24 小时）与状态（`pending`、`approved`、`executed`、`rejected`、`expired`）。只有 `pending` 行显示批准与驳回按钮；按钮只对 `buttons[]` 含 `admin.approvals.approve/reject` 的角色（PlatformAdmin、PlatformSecurity）显示，PlatformAuditor 只读。

#### Scenario: Auditor 只读
- **WHEN** PlatformAuditor 打开 `approvals`
- **THEN** 能看到审批列表，但没有批准与驳回按钮

#### Scenario: 非 pending 行
- **WHEN** 列表中某行状态为 `executed`
- **THEN** 该行不显示批准与驳回按钮，只能查看详情

### Requirement: 本人发起的审批不能自批
`approvals` 页中发起人为当前用户的 `pending` 行 MUST 高亮，批准与驳回按钮禁用，悬停显示「requested_by = me」。服务端仍以 `1103` 拒绝自批时，页面显示权限错误且不改变该行状态（AC-TNT-08）。

#### Scenario: 发起人看到自己的审批
- **WHEN** PlatformSecurity 打开 `approvals`，某 `pending` 行的发起人是自己
- **THEN** 该行的批准与驳回按钮禁用，悬停显示「requested_by = me」

### Requirement: 批准与驳回审批
批准 MUST 先弹出确认框显示动作、目标与发起原因，确认后调用 `admin.approvals.approve`（要求 MFA step-up）；成功后该行变为 `executed`。执行失败时审批保持 `pending`，页面显示该错误码对应的文案。驳回调用 `admin.approvals.reject`，原因必填；成功后该行变为 `rejected`。

#### Scenario: 另一审批人批准封禁
- **WHEN** PlatformAdmin B 批准 A 发起的封禁租户审批
- **THEN** 该行变为 `executed`，租户列表中该租户变为 `suspended`（AC-TNT-08）

#### Scenario: 执行失败
- **WHEN** 批准返回 `3103`
- **THEN** 该行仍为 `pending`，页面显示状态不允许的错误文案

#### Scenario: 驳回缺原因
- **WHEN** 审批人未填原因就点击驳回确认
- **THEN** 原因字段标红，不发出请求

### Requirement: 平台复核队列
`reviews` 页 MUST 只对 PlatformReviewer、PlatformAdmin 开放，使用与租户审核相同的队列组件，以 `admin.reviews.list?stage=platform` 取数，并额外显示「抽审」标签。行操作：领取（`admin.reviews.claim`）、释放（领取人本人或 PlatformAdmin，`admin.reviews.release`）、进入工作台。他人已领取的行显示领取人与 2 小时自动释放倒计时，领取按钮禁用。

#### Scenario: 抽审标签
- **WHEN** 队列中某审核单 `sampled=true`
- **THEN** 该行显示「抽审」标签

#### Scenario: 他人已领取
- **WHEN** 审核单已被另一复核员领取
- **THEN** 该行显示领取人与自动释放倒计时，当前用户的领取按钮禁用

#### Scenario: 其他角色直接访问
- **WHEN** PlatformFinance 在地址栏打开 `/reviews`
- **THEN** 显示 403 页

### Requirement: 平台复核工作台裁决
`reviews_detail` MUST 使用与租户审核相同的工作台组件，以 `stage=platform` 调用 `admin.reviews.claim/release/decide`。未领取时右栏禁用并提示先领取（`3204`）；`3201` 时刷新并转只读；`3901` 时保留勾选与原因并提供「查看最新」；驳回原因必填。裁决通过后版本变为 `approved`（AC-REV-14）。工作台数据来源与 checklist 模板来源以 O-G01、O-G02 的裁决为准。

#### Scenario: 未领取直接裁决
- **WHEN** 复核员在未领取的审核单上提交裁决，返回 `3204`
- **THEN** 右栏转为禁用并提示「请先领取」

#### Scenario: 已被裁决
- **WHEN** 提交裁决返回 `3201`
- **THEN** 工作台刷新并转为只读，显示已有的裁决结果

#### Scenario: 复核通过
- **WHEN** 复核员领取后勾选全部必填项并选择通过
- **THEN** 调用 `POST /api/v1/admin/reviews/{id}:decide`，成功后提示通过并让队列重新取数

### Requirement: 入驻申请审批
`tenant-applications` 页 MUST 只对 PlatformAdmin 开放，调用 `admin.tenant_applications.list` 列出官网提交的申请（企业、联系人、邮箱、意向套餐、备注、提交时间、状态）。批准调用 `admin.tenant_applications.decide{decision:'approve', plan_id?, tenant_ref?}`，套餐默认取意向套餐；驳回时 `note` 必填。

#### Scenario: 批准申请
- **WHEN** PlatformAdmin 选择套餐后批准一条 `submitted` 申请
- **THEN** 该行变为 `approved`，页面提示已创建租户（`pending`）并已向申请邮箱发送 Owner 邀请（AC-TNT-03）

#### Scenario: 驳回缺说明
- **WHEN** PlatformAdmin 驳回时未填写说明
- **THEN** 说明字段标红，不发出请求

#### Scenario: 新申请可见
- **WHEN** 官网提交一条申请成功后，PlatformAdmin 刷新 `tenant-applications`
- **THEN** 列表中出现该申请，状态为待处理（AC-TNT-01）

### Requirement: 租户列表与开通
`tenants` 页 MUST 调用 `admin.tenants.list` 列出租户及其状态（`pending`、`active`、`suspended`、`tombstoned`）与套餐。开通按钮只对 PlatformAdmin 显示，提交 `admin.tenants.create{name, tenant_ref?, plan_id, owner_email, default_locale}`；编辑调用 `admin.tenants.update`。`tenants_detail` 调用 `admin.tenants.get` 展示套餐配额等页签，其余页签的数据来源以 O-G03 的裁决为准。

#### Scenario: 开通租户
- **WHEN** PlatformAdmin 填写名称、套餐、Owner 邮箱与默认语言后提交
- **THEN** 列表中出现该租户，状态为 `pending`

#### Scenario: Finance 看不到开通按钮
- **WHEN** PlatformFinance 打开 `tenants`
- **THEN** 页面没有开通与编辑按钮

### Requirement: 租户高危动作
`tenants` 与 `tenants_detail` 的封禁、解封、tombstone MUST 按 permissions.json 门控（封禁与解封为 PlatformAdmin、PlatformSecurity，tombstone 仅 PlatformAdmin），无权限时按钮禁用并显示原因。三者都需原因并输入租户名称二次确认，提交结果按「第二审批登记结果」处理。

#### Scenario: 名称确认
- **WHEN** PlatformAdmin 发起 tombstone，输入的租户名称与实际不一致
- **THEN** 确认按钮保持禁用

#### Scenario: Finance 看到禁用的封禁按钮
- **WHEN** PlatformFinance 在租户详情看到封禁按钮
- **THEN** 按钮禁用，悬停提示需要 PlatformAdmin 或 PlatformSecurity

### Requirement: 租户套餐设置
租户的改套餐按钮 MUST 只对 `buttons[]` 含 `admin.tenants.plan.set` 的角色（PlatformAdmin、PlatformFinance）显示，提交 `admin.tenants.plan.set`；载荷字段以 O-G05 的裁决为准。

#### Scenario: Finance 改套餐
- **WHEN** PlatformFinance 为某租户选择新套餐并提交
- **THEN** 调用 `PUT /api/v1/admin/tenants/{tnt}/plan`，成功后详情页显示新套餐

### Requirement: 套餐模板
`plans` 页 MUST 对 PlatformAdmin、PlatformFinance 开放，调用 `admin.plans.list/get` 展示套餐与配额项，提供新建（`admin.plans.create`）、编辑（`admin.plans.update`）、删除（`admin.plans.delete`，危险动作，需二次确认）。表单配额项与在用套餐的删除规则以 O-C12、O-G23 的裁决为准。

#### Scenario: 删除需确认
- **WHEN** PlatformFinance 点击删除某套餐
- **THEN** 弹出确认框，要求输入套餐名称后才能确认

### Requirement: 跨租户开发者组织
`developer-orgs` 页 MUST 对 PlatformAdmin、PlatformSecurity 开放，调用 `admin.developer_orgs.list` 列出各租户的开发者组织，可按顶栏所选租户过滤。封禁与解封调用 `admin.developer_orgs.suspend/unsuspend`，原因必填；返回 `3902` 时按「第二审批登记结果」处理。

#### Scenario: 按租户过滤
- **WHEN** 用户在顶栏选择租户「星河零售」
- **THEN** 请求带 `X-Tenant-Id`，列表只显示该租户的组织

### Requirement: 平台审计
`audit` 页 MUST 对 PlatformAuditor、PlatformAdmin、PlatformSecurity 开放，调用 `admin.audit.list` 分页展示审计记录，点击行以只读 JSON 显示详情。导出调用 `admin.audit.export`，返回异步任务，页面提示导出已开始、完成后通过站内信通知。

#### Scenario: 发起导出
- **WHEN** PlatformAuditor 点击导出
- **THEN** 调用 `POST /api/v1/admin/audit:export` 并提示异步导出已开始（AC-AUD-04）

### Requirement: 平台统计
`analytics` 页 MUST 调用 `admin.analytics.query` 展示全平台统计，顶栏选择租户时按 `?tenant=` 查询该租户。读方法不在 `buttons[]` 中的角色，页面主体隐藏。`3600` 显示「统计未开启」，`3601` 保留上次数据并提供重试。

#### Scenario: 按租户查看
- **WHEN** PlatformAuditor 在顶栏选择某租户
- **THEN** 统计请求带 `tenant=<该租户>`，图表只显示该租户数据

### Requirement: 搜索运维
`search-ops` 页 MUST 只对 PlatformOps 开放，调用 `admin.search.indexes.list` 与 `admin.search.indexes.health` 展示索引与健康状态。重建调用 `admin.search.indexes.rebuild`，需二次确认；重建进行中页面显示进度，旧索引继续服务（AC-SRCH-06）。

#### Scenario: 重建索引
- **WHEN** PlatformOps 确认重建某租户索引
- **THEN** 调用 `POST /api/v1/admin/search/indexes/{index}:rebuild`，该索引行显示重建中

### Requirement: 分析运维
`analytics-ops` 页 MUST 只对 PlatformOps 开放，调用 `admin.analytics.backend.get` 显示当前分析后端。切换调用 `admin.analytics.backend.switch`，补数调用 `admin.analytics.backend.backfill`，都需二次确认；切换返回 `3902` 时按「第二审批登记结果」处理（AC-ANA-05）。

#### Scenario: 切换后端进入审批
- **WHEN** PlatformOps 提交切换到 ClickHouse，返回 `3902`
- **THEN** 页面显示待第二审批，当前后端仍显示原值

### Requirement: 自定义域名证书激活
`domains` 页 MUST 只对 PlatformOps 开放，调用 `admin.domains.list` 列出租户自定义域名及验证状态。已验证的域名提供激活按钮，调用 `admin.domains.activate`，载荷以 O-G15 的裁决为准；激活成功后状态变为 `active`。

#### Scenario: 激活域名
- **WHEN** PlatformOps 激活一个已验证域名
- **THEN** 调用 `POST /api/v1/admin/domains/{id}:activate`，成功后该行状态为 `active`（AC-SET-03）

### Requirement: 平台词条与通知模板
`i18n` 页 MUST 只对 PlatformAdmin 开放，调用 `admin.i18n.messages.list` 列出后端词条，编辑调用 `admin.i18n.messages.put`，删除覆盖调用 `admin.i18n.messages.delete`，保存后提示 60 秒内生效（AC-I18N-03）。`notify-templates` 页只对 PlatformAdmin 开放，调用 `admin.notifications.templates.list/get` 并以 `put` / `delete` 维护模板。

#### Scenario: 修改后端词条
- **WHEN** PlatformAdmin 修改 ja-JP 的某条词条并保存
- **THEN** 调用 `PUT /api/v1/admin/i18n/messages/ja-JP/{key}`，成功后提示 60 秒内生效

### Requirement: 系统设置与公告维护
`system` 页 MUST 只对 PlatformOps 开放，调用 `admin.system.health` 与 `admin.system.metrics` 展示实例健康、worker 租约与 outbox 积压。平台设置（含 `announcements` 公告条目）通过 `admin.system.settings` 写入并带 `expected_revision`，`3901` 时保留输入并提供「查看最新」。设置的读取来源以 O-G26 的裁决为准。

#### Scenario: 发布公告
- **WHEN** PlatformOps 新增一条带三语标题与正文、过期时间的公告并保存
- **THEN** 调用 `PATCH /api/v1/admin/settings`，成功后官网公告页在缓存到期后显示该公告

#### Scenario: 设置冲突
- **WHEN** 保存返回 `3901`
- **THEN** 编辑器保留输入并显示冲突提示，「查看最新」后以最新 revision 重提

### Requirement: 站内信抽屉
平台管理后台顶栏 MUST 对全部登录角色显示站内信铃铛，定时调用 `admin.inbox.list?unread=true` 更新未读数。抽屉中点击单条调用 `admin.inbox.mark_read{ids:[id]}` 并跳转到该条的 `link`；「全部已读」调用 `admin.inbox.mark_read{all:true}`，之后未读数为 0。

#### Scenario: 全部已读
- **WHEN** 有 3 条未读时用户点击「全部已读」
- **THEN** 调用 `POST /api/v1/admin/inbox:mark-read`，请求体 `{all:true}`，铃铛未读数变为 0

#### Scenario: 点击单条
- **WHEN** 用户点击一条带 `link` 的未读消息
- **THEN** 调用 `admin.inbox.mark_read{ids:[该条 id]}` 并跳转到 `link`，未读数减 1

