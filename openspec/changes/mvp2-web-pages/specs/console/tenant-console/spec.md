# Spec Delta

## Purpose

定义 Owl 租户管理后台（`apps/tenant`）页面的可观察行为：五个租户角色看到的页面与按钮、调用的 `tenant.*` 方法、错误码处理与状态，使租户能管理宿主、审核、开发者组织、设置与运营数据。

## ADDED Requirements

### Requirement: 租户看板
`home` MUST 调用一次 `tenant.dashboard.get` 取汇总，显示 6 个统计卡：小程序数、待审数、宿主 App 数、DAU、MAU、更新成功率。趋势图走 `tenant.analytics.query`：DAU / MAU 趋势（7 / 30 / 90 天）、按宿主 App 启动、版本分布、更新漏斗。`3600` 时图表区显示「统计未开启（套餐）」；`3601` 时保留上次数据并显示内联错误与重试。

#### Scenario: 统计后端不可用
- **WHEN** 看板已显示数据后切换到 90 天，`tenant.analytics.query` 返回 `3601`
- **THEN** 图表保留上次数据，显示内联错误与重试按钮，统计卡不受影响

#### Scenario: 套餐未开启统计
- **WHEN** `tenant.analytics.query` 返回 `3600`
- **THEN** 趋势图区域显示「统计未开启（套餐）」，6 个统计卡照常显示

### Requirement: 看板卡片的角色门控
看板的待审数卡 MUST 只在当前角色能进入 `reviews` 路由时可点击并跳转；配额用量卡 MUST 只在 `buttons[]` 含 `tenant.usage.get` 时显示，用 `tenant.usage.get` 渲染进度条，用量超过 80% 显示黄色、超过 95% 显示红色，颜色之外同时显示百分比文字。

#### Scenario: Auditor 看不到配额卡
- **WHEN** TenantAuditor 打开看板
- **THEN** 不显示配额用量卡，不发出 `tenant.usage.get` 请求，待审数卡不可点击

#### Scenario: 用量接近上限
- **WHEN** TenantOwner 打开看板，某配额已用 96%
- **THEN** 该项进度条为红色并显示「96%」

### Requirement: 配额用量页
`usage` 页 MUST 只对 TenantOwner、TenantAdmin 开放，调用 `tenant.usage.get` 按配额项列出上限、已用量与百分比，阈值着色与看板一致。其他角色直接访问显示 403。

#### Scenario: Reviewer 直接访问
- **WHEN** TenantReviewer 在地址栏打开 `/usage`
- **THEN** 显示 403 页，不发出 `tenant.usage.get` 请求

### Requirement: 开发者组织详情
`developer-orgs_detail` MUST 对 TenantOwner、TenantAdmin 开放，调用 `tenant.developer_orgs.get` 展示组织资料。成员、小程序、用量页签只在其读取方法裁决并进入 catalog 后显示；读取方法不存在时页签隐藏。封禁与解封按钮沿用 `tenant.developer_orgs.suspend/unsuspend` 的门控，封禁属危险动作，无权限时禁用并显示原因。

#### Scenario: 打开组织详情
- **WHEN** TenantAdmin 从开发者组织列表点击某组织
- **THEN** 进入 `/developer-orgs/detail/:org` 并调用 `GET /api/v1/tenant/developer-orgs/{org}`

#### Scenario: 组织不存在
- **WHEN** `tenant.developer_orgs.get` 返回 `1002`
- **THEN** 显示 404 页，不提示该组织是否属于其他租户

### Requirement: 租户内检索
`search` 页 MUST 对全部租户角色开放，调用 `tenant.search{q, type}`，按小程序、组织、版本分页签展示结果并高亮命中词。`3500` 时显示「搜索未开启」且不提供重试；`3501` 时显示可重试错误并保留上次结果；无结果时显示 no-results 状态。

#### Scenario: 搜索不可用
- **WHEN** `tenant.search` 返回 `3501`
- **THEN** 页面显示内联错误与重试按钮，上次结果保留并标注过期

#### Scenario: 不跨租户
- **WHEN** 用户输入 `tenant_id:other`
- **THEN** 关键字按纯文本提交，结果只含本租户数据

### Requirement: 租户统计与导出
`analytics` 页 MUST 对全部租户角色开放，调用 `tenant.analytics.query` 展示统计，支持按宿主 App、小程序下钻。导出按钮 `tenant.analytics.export` 对全部租户角色显示；提交后返回异步任务，页面提示导出已开始、完成后通过站内信通知下载，不在页面内等待文件。

#### Scenario: 发起导出
- **WHEN** TenantReviewer 在统计页点击导出
- **THEN** 调用 `POST /api/v1/tenant/analytics:export`，成功后提示「导出已开始，完成后将通过站内信通知」（AC-ANA-03）

#### Scenario: 导出限流
- **WHEN** 导出返回 `1005`，`Retry-After: 60`
- **THEN** 导出按钮禁用并显示 60 秒倒计时

### Requirement: 租户审计
`audit` 页 MUST 对全部租户角色开放，调用 `tenant.audit.list` 分页展示本租户审计记录（操作者、方法 ID、对象、原因、`request_id`、时间），点击行在抽屉中以只读 JSON 显示详情。导出按钮 `tenant.audit.export` 按 permissions.json 门控，提交后同样是异步任务。

#### Scenario: 查看审计详情
- **WHEN** 用户点击一条审计记录
- **THEN** 抽屉以 JSON 显示该记录的完整内容，不提供编辑

#### Scenario: 导出审计
- **WHEN** 有导出权限的用户点击导出
- **THEN** 调用 `POST /api/v1/tenant/audit:export` 并提示异步导出已开始

### Requirement: 审核模式设置
`settings?tab=review-mode` MUST 对 TenantOwner、TenantAdmin 显示当前审核模式；只有 TenantOwner 可修改，TenantAdmin 只读。可选模式包括 `tenant_then_platform`。保存调用 `tenant.settings.update`（带 `expected_revision`），要求 MFA step-up：返回 `1104` 时弹出 TOTP 输入，通过后重提。套餐不允许的模式返回 `1001` 时显示字段错误。

#### Scenario: Admin 只读
- **WHEN** TenantAdmin 打开审核模式页签
- **THEN** 模式选项全部禁用，并提示「只有租户所有者可修改」

#### Scenario: Owner 切换到两级审核
- **WHEN** TenantOwner 选择 `tenant_then_platform` 并保存，服务端先返回 `1104`
- **THEN** 弹出 TOTP 输入框，验证通过后重新提交并显示保存成功

#### Scenario: 套餐不允许
- **WHEN** 保存返回 `1001`
- **THEN** 审核模式字段显示错误，选择保持为用户刚选的值（AC-SET-01）

### Requirement: 平台复核去向提示
在 `tenant_then_platform` 模式下，租户审核工作台通过裁决后若版本进入平台复核，页面 MUST 显示「已转平台复核（抽审命中）」；未命中抽审时显示已通过。租户面 SHALL 只显示 `stage=tenant` 的审核单与结论，不显示平台复核的结论。

#### Scenario: 抽审命中
- **WHEN** 租户审核员通过某版本，返回结果表明已建立平台复核单
- **THEN** 工作台转只读并显示「已转平台复核（抽审命中）」

#### Scenario: 队列只含租户阶段
- **WHEN** 租户审核员打开审核队列
- **THEN** 请求 `tenant.reviews.list` 带 `stage=tenant`，列表中没有平台阶段的审核单

### Requirement: 品牌设置
`settings?tab=branding` MUST 允许 TenantOwner、TenantAdmin 编辑名称、主色与 Logo，并实时预览。主色与白色文字的对比度低于 4.5:1 时 SHALL 显示警告，并在预览与生效后的界面中自动改用深色文字（AC-SET-02）。保存调用 `tenant.settings.update`，`3901` 时保留输入并提供「查看最新」。

#### Scenario: 低对比主色
- **WHEN** 用户把主色设为 `#ffd400`
- **THEN** 页签显示对比度警告，预览中主色按钮的文字变为深色

#### Scenario: 并发修改
- **WHEN** 保存返回 `3901`，`details.current_revision=8`
- **THEN** 表单保留输入并显示冲突提示，点击「查看最新」后重新加载并以 revision 8 作为 `expected_revision`

### Requirement: 自定义域名
`settings?tab=domains` MUST 只对 TenantOwner 显示。添加调用 `tenant.domains.create`，显示 DNS TXT 记录说明；验证调用 `tenant.domains.verify`，失败（`1001`，`details.reason='txt_not_found'`）时提示记录未生效；删除属危险动作，需二次确认。基础版添加返回 `1304`（`custom_domain`）时显示配额提示。验证通过后提示「待平台激活证书」。

#### Scenario: Admin 看不到域名页签
- **WHEN** TenantAdmin 打开设置页
- **THEN** 页签栏中没有「自定义域名」，直接访问 `?tab=domains` 显示 403

#### Scenario: 基础版添加域名
- **WHEN** TenantOwner 添加域名，返回 `1304`，`details.quota.name='custom_domain'`
- **THEN** 页签显示配额警告并链接到 `usage`（AC-SET-04）

#### Scenario: TXT 记录未生效
- **WHEN** 验证返回 `1001`，`details.reason='txt_not_found'`
- **THEN** 页面提示 TXT 记录未找到，域名保持未验证状态

### Requirement: 语言与文案覆盖
`settings?tab=locales` MUST 允许 TenantOwner、TenantAdmin 选择租户启用的语言与默认语言。`settings?tab=i18n` MUST 调用 `tenant.i18n_overrides.list` 按语言列出覆盖词条，新增或修改调用 `tenant.i18n_overrides.put`，删除调用 `tenant.i18n_overrides.delete`；只允许覆盖 `page.*` 与 `labels.*`，选择 `error.*` key 时 SHALL 在前端拒绝且不发请求。

#### Scenario: 覆盖页面标题
- **WHEN** TenantAdmin 为 zh-CN 覆盖 `page.home.title` 并保存
- **THEN** 调用 `PUT /api/v1/tenant/i18n/zh-CN/page.home.title`，成员下次登录后看到新标题（AC-I18N-02）

#### Scenario: 拒绝覆盖错误词条
- **WHEN** 用户尝试新增 key `error.rate_limited` 的覆盖
- **THEN** 表单显示该 key 不可覆盖，不发出请求

### Requirement: 通知设置
`settings?tab=notify` MUST 允许 TenantOwner、TenantAdmin 查看并修改租户通知渠道，保存调用 `tenant.settings.update` 并带 `expected_revision`；字段结构以 T-39 的裁决为准。TenantAuditor 等无设置权限的角色进入不了 `settings`。

#### Scenario: 保存通知设置
- **WHEN** TenantAdmin 修改通知渠道并保存
- **THEN** 调用 `PATCH /api/v1/tenant/settings`，请求体带 `expected_revision`，且不含 `auth_policy` 字段

### Requirement: 推荐位排序
`featured` 页 MUST 对 TenantOwner、TenantAdmin 开放，调用 `tenant.featured.list` 按 slot 展示推荐小程序，支持拖拽和键盘（上移 / 下移）两种排序方式。保存调用 `tenant.featured.set`；含非 `listed` 小程序时返回 `1001`，页面标出出错的条目（AC-LST-07）。

#### Scenario: 键盘排序
- **WHEN** 用户用键盘把第 3 项上移一位并保存
- **THEN** 提交的 `items[]` 中该项 `order` 变为 2，保存成功后列表按新顺序显示

#### Scenario: 含已下架小程序
- **WHEN** 保存返回 `1001`，`details.fields` 指向某一项
- **THEN** 该项标红并提示只能推荐已上架的小程序，其余排序保留

### Requirement: 站内信抽屉
租户管理后台顶栏 MUST 对全部登录角色显示站内信铃铛，定时调用 `tenant.inbox.list?unread=true` 更新未读数。抽屉中点击单条调用 `tenant.inbox.mark_read{ids:[id]}` 并跳转到该条的 `link`；「全部已读」调用 `tenant.inbox.mark_read{all:true}`，之后未读数为 0（AC-SET-07）。

#### Scenario: 全部已读
- **WHEN** 有 5 条未读时用户点击「全部已读」
- **THEN** 调用 `POST /api/v1/tenant/inbox:mark-read`，请求体 `{all:true}`，铃铛未读数变为 0

#### Scenario: 点击单条
- **WHEN** 用户点击一条带 `link='/reviews/detail/rv_1'` 的站内信
- **THEN** 该条标为已读并跳转到 `/reviews/detail/rv_1`

### Requirement: 租户注销申请
租户注销申请 MUST 只对 TenantOwner 可用：提交 `tenant.tombstone.request{reason, export_before_delete}`，`reason` 与 `export_before_delete` 均必填，提交前要求输入租户名称二次确认。TenantAdmin 看到的注销按钮 SHALL 禁用并显示「需要 TenantOwner」。页面入口与提交后的展示以 T-38 的裁决为准。

#### Scenario: Admin 不能注销
- **WHEN** TenantAdmin 看到注销按钮
- **THEN** 按钮禁用，悬停提示「需要 TenantOwner（当前 TenantAdmin）」

#### Scenario: 名称确认不一致
- **WHEN** TenantOwner 填写原因后输入的租户名称与实际名称不一致
- **THEN** 确认按钮保持禁用，不发出请求

### Requirement: 组织入驻自动审批开关
租户管理后台 `settings` MUST 提供「组织入驻自动审批」开关，仅对可调用 `tenant.settings.update` 的角色可编辑，保存带 `expected_revision`。开关开启后，新建的开发者组织直接为 `active`，不出现在 `developer-orgs` 的待审批筛选中；`developer-orgs` 页 SHALL 显示当前是否自动审批。

#### Scenario: 开启自动审批
- **WHEN** TenantAdmin 开启自动审批后，开发者新建组织
- **THEN** 该组织状态为 `active`，`developer-orgs` 待审批筛选中没有该组织

#### Scenario: 保存冲突
- **WHEN** 保存开关时返回 `3901`
- **THEN** 页面保留当前选择并提供「查看最新」
