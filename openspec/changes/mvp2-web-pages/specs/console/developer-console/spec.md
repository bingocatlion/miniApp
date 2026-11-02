# Spec Delta

## Purpose

定义 Owl 开发者后台（`apps/developer`）页面的可观察行为：各角色看到的页面与按钮、调用的 catalog 方法、错误码处理与加载 / 空 / 错误状态，使开发者能完成组织、小程序、版本、发布与运营数据的自助管理。

## ADDED Requirements

### Requirement: 组织用量页签
`orgs_detail` 的用量页签 MUST 只在当前用户的 `buttons[]` 含 `dev.usage.get`（DeveloperOwner、DeveloperAdmin）时显示，否则隐藏该页签，直接访问 `?tab=usage` 显示 403。页签调用 `dev.usage.get` 展示配额项的上限与已用量，覆盖 loading、error 可重试与 offline 状态。工作台的配额卡沿用同一门控。

#### Scenario: Editor 看不到用量
- **WHEN** DeveloperEditor 打开组织详情
- **THEN** 页签栏中没有「用量」，且不发出 `dev.usage.get` 请求

#### Scenario: Admin 查看用量
- **WHEN** DeveloperAdmin 打开 `orgs_detail?tab=usage`
- **THEN** 页面调用 `GET /api/v1/dev/orgs/{org}/usage` 并按配额项逐行显示上限与已用量

### Requirement: 全局搜索
`search` 页 MUST 调用 `dev.search{q, type}` 检索当前组织的小程序与版本，结果高亮命中词，点击进入对应的 `apps_detail` 或 `versions_detail`。`3500 SearchDisabled` 时 SHALL 显示「搜索未开启」且不提供重试；`3501 SearchUnavailable` 时显示可重试错误并保留上次结果；有关键字但无结果时显示 no-results 状态与「清除条件」。

#### Scenario: 搜索引擎不可用
- **WHEN** `dev.search` 返回 `3501`
- **THEN** 页面显示内联错误与重试按钮，上一次的结果仍然可见并标注过期

#### Scenario: 搜索未开启
- **WHEN** `dev.search` 返回 `3500`
- **THEN** 页面显示「搜索未开启」的说明，不显示重试按钮

#### Scenario: 过滤表达式按纯文本处理
- **WHEN** 用户输入 `tenant_id:other`
- **THEN** 请求的 `q` 原样为该字符串，结果只来自当前组织（AC-SRCH-02）

### Requirement: 小程序统计页签
`apps_detail?tab=analytics` MUST 对 DeveloperViewer 及以上全部角色显示，调用 `dev.analytics.query{metric, from, to, group_by}` 展示 DAU / MAU、启动、更新漏斗与版本分布。`3600 AnalyticsDisabled` 时 SHALL 显示「统计未开启（套餐）」；`3601 AnalyticsUnavailable` 时保留上次数据并显示内联错误与重试。

#### Scenario: 统计后端不可用
- **WHEN** 已显示 30 天趋势后切换时间范围，请求返回 `3601`
- **THEN** 图表保留上次数据，旁边显示内联错误与重试按钮（AC-ANA-04）

#### Scenario: 套餐未开启统计
- **WHEN** `dev.analytics.query` 返回 `3600`
- **THEN** 统计页签显示「统计未开启（套餐）」，不显示图表

### Requirement: 小程序多语言页签
`apps_detail?tab=i18n` MUST 对全部组织角色显示各语言的名称与简介；编辑与保存按钮只在 `buttons[]` 含 `dev.apps.i18n.put`（DeveloperEditor 及以上）时显示，DeveloperViewer 看不到。保存调用 `dev.apps.i18n.put`，超出套餐 `max_locales` 时 SHALL 显示配额提示（`1304`，`details.quota`）。

#### Scenario: Viewer 只读
- **WHEN** DeveloperViewer 打开多语言页签
- **THEN** 页面显示各语言文案，没有编辑或保存按钮

#### Scenario: 超出语言数配额
- **WHEN** DeveloperEditor 新增一种语言并保存，返回 `1304`，`details.quota.name='max_locales'`
- **THEN** 页面显示配额警告，列出上限与已用量，已填内容保留

### Requirement: 站内信抽屉
开发者后台顶栏 MUST 对全部登录角色显示站内信铃铛，定时调用 `dev.inbox.list?unread=true` 更新未读数。抽屉中点击单条调用 `dev.inbox.mark_read{ids:[id]}` 并跳转到该条的 `link`；「全部已读」调用 `dev.inbox.mark_read{all:true}`，之后未读数为 0。

#### Scenario: 全部已读
- **WHEN** 有 3 条未读时用户点击「全部已读」
- **THEN** 调用 `POST /api/v1/dev/inbox:mark-read`，请求体 `{all:true}`，铃铛未读数变为 0

#### Scenario: 点击单条
- **WHEN** 用户点击一条带 `link` 的未读消息
- **THEN** 调用 `dev.inbox.mark_read{ids:[该条 id]}` 并跳转到 `link`，未读数减 1

### Requirement: 组织入驻进度与结果
开发者后台 MUST 在 `orgs` 与 `home` 显示本人组织的入驻状态。组织被批准或驳回时 SHALL 经站内信通知并可跳转到 `orgs_detail`。被驳回的组织 MUST 显示驳回原因与「重新创建组织」入口。创建组织时 `tenant_ref` 取当前账号所属租户，页面不提供租户选择。

#### Scenario: 入驻被驳回
- **WHEN** 租户以原因「资质不全」驳回开发者的组织
- **THEN** 开发者站内信出现该通知，点击后进入 `orgs_detail`，页面显示驳回原因与「重新创建组织」入口

#### Scenario: 待审批期间的工作台
- **WHEN** 开发者唯一的组织处于 `pending`
- **THEN** 工作台显示「等待租户审批」进度说明，登记小程序入口不可用
