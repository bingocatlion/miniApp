# Spec Delta

## Purpose

定义 Owl 官网（`web/apps/website`）与账户 H5 的可观察页面行为：营销页、公开表单、文档站，以及宿主 WebView 内的「我的授权」，使公开访客、开发者和终端用户在不登录控制台的情况下获得信息并管理自己的授权。

## ADDED Requirements

### Requirement: 文档站独立构建与挂载
文档中心 MUST 是 VitePress 独立构建的静态产物，由 Nginx 挂载在官网 `/docs/` 下，不属于官网 Vue 路由；官网顶栏「文档中心」链接 SHALL 指向 `/docs/`。文档站产物 MUST NOT 请求 `.wasm` 或任何需要鉴权的接口。

#### Scenario: 访问文档站首页
- **WHEN** 访客打开 `https://<官网域名>/docs/`
- **THEN** 返回文档站首页，页面无 `.wasm` 请求，也无 `/api/v1/*` 请求

#### Scenario: 文档深链刷新
- **WHEN** 访客在 `/docs/host/quickstart` 页面刷新浏览器
- **THEN** Nginx 返回该文章页面而不是官网 Vue 应用的 404

### Requirement: 文档站信息架构
文档站首页 MUST 提供五个分区入口：宿主接入、小程序开发、CLI、API、审核规范，以及 SDK 与工具下载区。每篇文章 SHALL 有左侧分区导航、正文和本页目录；dimina 开发文档 SHALL 以外链指向其上游仓库。

#### Scenario: 分区导航
- **WHEN** 访客在文档站首页点击「宿主接入」
- **THEN** 进入宿主接入分区的首篇文章，左侧导航高亮该分区，右侧显示本页目录

### Requirement: 下载区只发布已确定的坐标
下载区的每个条目（Android / iOS / HarmonyOS / Web 宿主 SDK、`mp-cli`、`@mp/server-sdk`）MUST 只在契约文档给出下载地址或包坐标后才渲染为可点击链接；未给出坐标的条目 SHALL 显示为禁用状态并附说明文字，MUST NOT 指向占位或虚构地址。

#### Scenario: 坐标未定义的条目
- **WHEN** `mp-cli` 的下载地址尚未写入文档站配置
- **THEN** 该条目的下载按钮禁用并显示「即将提供」说明，页面中没有指向该条目的 `href`

### Requirement: 文档站对外品牌
文档站的站点标题、页眉、页脚和 HTML `<title>` MUST 使用对外品牌 Owl，正文以外的界面文字 MUST NOT 出现 `MP` 字样作为产品名；技术标识（如 `mp-cli`、`@mp/server-sdk`）保持原名。

#### Scenario: 页面标题
- **WHEN** 访客打开任一文档文章
- **THEN** 浏览器标题以 `Owl` 结尾，且页眉不出现 `MP` 产品名

### Requirement: 我的授权 H5 仅在宿主内运行
`/account/authorizations` MUST 使用 blank 布局（无官网顶栏和页脚），并且只在页面脚本执行前已注入 `window.__mp`（含 `token` 与 `sessionExpired()`）时加载数据；没有 `window.__mp` 时 SHALL 显示「请在宿主 App 内打开」，MUST NOT 提供口令登录或 PKCE 流程，也 MUST NOT 发出任何 `/v1/open` 请求。

#### Scenario: 浏览器直接打开
- **WHEN** 用户在普通浏览器打开 `/account/authorizations`
- **THEN** 页面显示「请在宿主 App 内打开」，网络面板中没有 `/v1/open` 请求

#### Scenario: 宿主内打开
- **WHEN** SDK UI Kit 在 WebView 中打开该页面并注入 `window.__mp.token`
- **THEN** 页面以 `Authorization: Bearer <token>` 调用 `open.users.me` 与 `open.authorizations.list`

### Requirement: 我的授权列表
页面 MUST 用 `open.users.me` 显示当前用户的昵称与头像，用 `open.authorizations.list` 渲染授权列表；每项 MUST 显示小程序图标、名称、已授 scope 的本地化标题和授权时间。scope 标识 MUST NOT 以原始字符串直接展示给用户。

#### Scenario: 渲染授权项
- **WHEN** `open.authorizations.list` 返回一项授权，scope 为 `openid`、`profile`
- **THEN** 该项显示小程序名称、图标、当前语言下两个 scope 的标题和授权时间

#### Scenario: 无授权
- **WHEN** `open.authorizations.list` 返回空列表
- **THEN** 页面显示空状态说明，不显示撤销按钮

### Requirement: 撤销单个授权
每个授权项 MUST 提供「撤销」按钮；点击后 SHALL 弹出只需确认、不填原因的确认框（窄屏为底部弹层），确认后调用 `open.authorizations.revoke`。成功后该项 MUST 从列表移除并提示「立即生效」；最后一项被撤销后页面 SHALL 进入空状态。撤销请求进行中按钮 MUST 显示加载并防重复提交。

#### Scenario: 撤销成功
- **WHEN** 用户确认撤销「城市公交」的授权，`open.authorizations.revoke` 返回成功
- **THEN** 该项从列表移除，Toast 提示立即生效，且只发出一次撤销请求

#### Scenario: 取消撤销
- **WHEN** 用户在确认框中点击取消
- **THEN** 不发出撤销请求，列表不变

### Requirement: 我的授权会话失效处理
任一 `/v1/open` 请求返回 `3414 OAuthTokenRevoked` 或 `1102 TokenInvalid` 时，页面 MUST 显示「会话失效，请重新登录」并调用一次 `window.__mp.sessionExpired()`；之后 MUST NOT 自动重试该请求。

#### Scenario: token 已被吊销
- **WHEN** `open.authorizations.list` 返回 `3414`
- **THEN** 页面显示会话失效提示，`window.__mp.sessionExpired` 被调用一次

### Requirement: 我的授权加载、错误与离线状态
页面 MUST 覆盖以下状态：首次加载显示骨架并设置 `aria-busy`；`1003` 显示可重试错误与 `request_id`；`1005` 显示倒计时并在到期前禁用重试与撤销；离线（`navigator.onLine=false`）时显示横幅，列表只读展示最近一次成功加载的数据，撤销按钮全部禁用。

#### Scenario: 离线
- **WHEN** 列表已加载后设备断网
- **THEN** 顶部出现离线横幅，列表仍显示，所有撤销按钮禁用

#### Scenario: 服务暂不可用
- **WHEN** `open.authorizations.list` 返回 `1003`
- **THEN** 页面显示可重试错误与 `request_id`，点击重试后重新请求

### Requirement: 我的授权语言、主题与触达
H5 的语言 MUST 由 `?lang=` 决定（zh-CN / en-US / ja-JP，缺省 zh-CN），页面内不提供语言切换器；颜色 SHALL 跟随 `prefers-color-scheme`；布局单列、`max-width: 640px`，在 360 px 宽度下无横向滚动，所有可点击元素触达区域 MUST ≥ 44 px。

#### Scenario: 日语
- **WHEN** WebView 打开 `/account/authorizations?lang=ja-JP`
- **THEN** 页面所有正文与按钮文案为日语，`<html lang="ja-JP">`

#### Scenario: 窄屏
- **WHEN** 视口宽度为 360 px
- **THEN** 页面没有横向滚动条，撤销按钮高度不小于 44 px

### Requirement: 授权同意页不属于官网
授权同意页与原生登录页由 SDK UI Kit 以原生页面实现，官网 MUST NOT 提供同意、授权或登录的路由。官网未知路径（包括 `/consent`）SHALL 渲染 404。

#### Scenario: 访问 consent 路径
- **WHEN** 访客打开 `https://<官网域名>/consent`
- **THEN** 渲染官网 404 页面，不出现任何 scope 勾选界面
