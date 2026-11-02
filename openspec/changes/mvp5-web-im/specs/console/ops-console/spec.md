# Spec Delta

## Purpose

定义 Owl 平台管理后台（`apps/operations`）各页面对平台运营人员可观察的行为：每个角色看到的页面与按钮、调用的方法、错误码处理与页面状态；本 delta 追加实时取证凭据签发与复核工作台实时窗。

## ADDED Requirements

### Requirement: 实时窗入口受构建开关控制
`VITE_MP_REALTIME=N` 的构建 MUST NOT 渲染任何实时窗入口，产物中 SHALL NOT 含 realtime 面代码或 WSS 连接逻辑，也不调用 `admin.realtime.credentials.issue`。`VITE_MP_REALTIME=Y` 的构建在 `reviews` 与 `reviews_detail` 右上角显示“实时窗”入口；入口只对 `buttons[]` 含 `admin.realtime.credentials.issue` 的用户显示。

#### Scenario: 默认构建
- **WHEN** 以 `VITE_MP_REALTIME=N` 构建并由 PlatformAdmin 打开 `reviews`
- **THEN** 页面没有“实时窗”入口，网络记录中没有 WSS 连接与 `/realtime/credentials` 请求

#### Scenario: 无签发权限
- **WHEN** 以 `VITE_MP_REALTIME=Y` 构建，`buttons[]` 不含 `admin.realtime.credentials.issue` 的用户打开 `reviews`
- **THEN** 不渲染“实时窗”入口

### Requirement: 实时取证凭据签发
点击“实时窗”MUST 先说明将签发限时取证会话，经确认与 step-up 后调用 `admin.realtime.credentials.issue`。返回 HTTP 202 与 `3902` 时 SHALL 显示“已登记，待第二审批”与 `approval_id`，抽屉不连接；返回成功 `{token, expires_at, url}` 时以该 `url` 与 `token` 建立 realtime 连接，`token` SHALL NOT 显示在界面上或写入本地存储。

#### Scenario: 需要第二审批
- **WHEN** PlatformReviewer 申请实时窗，服务端返回 `3902` 与 `approval_id`
- **THEN** 显示待第二审批结果与该 `approval_id`，顶栏待审批徽标加一，不建立 WSS 连接

#### Scenario: 签发成功
- **WHEN** `admin.realtime.credentials.issue` 返回 `{token, expires_at, url}`
- **THEN** 抽屉打开并连接 `url`，`localStorage` 与 `sessionStorage` 中均不出现该 `token`

### Requirement: 实时窗抽屉只读与连接状态
实时窗抽屉 MUST 为只读视图，不提供任何写操作；抽屉 SHALL 显示连接状态（offline、connecting、online、degraded）与取证会话到期倒计时，到期后断开连接并提示需重新签发。关闭抽屉 SHALL 断开 realtime 订阅，不影响复核页面的 HTTP 操作。

#### Scenario: 会话到期
- **WHEN** 当前时间到达 `expires_at`
- **THEN** 抽屉显示已断开与“重新签发”入口，不再接收事件

#### Scenario: 关闭抽屉
- **WHEN** 用户关闭实时窗抽屉后在 `reviews_detail` 领取复核
- **THEN** realtime 连接已断开，`admin.reviews.claim` 正常完成

### Requirement: realtime 与 HTTP 互不影响
realtime 连接与控制台 HTTP 请求 MUST 互相独立：HTTP 请求返回 `401` 或刷新失败时 SHALL NOT 断开已建立的 realtime 连接；realtime 断线时 SHALL NOT 影响复核页面的 HTTP 操作，也 SHALL NOT 改用 HTTP 轮询获取实时事件。

#### Scenario: HTTP 刷新失败
- **WHEN** 实时窗在线时控制台 access token 过期且刷新失败
- **THEN** 实时窗连接状态仍为 online，控制台按登出码规则处理 HTTP 会话

#### Scenario: WSS 断线
- **WHEN** realtime 连接断开
- **THEN** 抽屉显示 offline 或 degraded，复核队列仍可正常刷新与领取，且没有新增的事件轮询请求
