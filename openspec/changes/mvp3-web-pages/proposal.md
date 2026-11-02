# Proposal

## Why

MVP3「开放能力」要把授权中心、开发者服务器对接、Webhook 与 MPFile 交给开发者、租户、运营和终端用户使用。后端方法到位后，四个前端需要对应页面，否则开放能力只能通过 API 使用，租户无法设定授权策略，终端用户无法管理授权，运营无法维护 scope 目录与签名密钥。页面级计划见 `docs/product/frontend-dev-plan.md` §3.3，开工前须裁决的缺口见 §5.3。

## What Changes

- 官网（`apps/website`）：
  - W3.1 VitePress 文档站：宿主接入、小程序开发、CLI、API、审核规范五个分区和 SDK 下载区，由 Nginx 挂在 `/docs/`。
  - W3.2「我的授权」H5（`account_authorizations`，consoles §7.6）：在宿主 WebView 内查看和撤销授权，覆盖 3414、1102、离线、无宿主等状态。
  - W3.3 授权同意页不属于官网。本 change 只记录它交给 SDK UI Kit（W-09），不实现任何页面。
- 开发者后台（`apps/developer`）`apps_detail` 页签：
  - D3.1 凭证与服务器（consoles §7.4）：OAuth 客户端双环境、AppSecret 和 client_secret 轮换（step-up 后一次性展示）、scope 申请。
  - D3.2 Webhook：配置、测试、投递记录与重投。
  - D3.3 授权用户：统计和按 openid 查询。
  - D3.4 文件：MPFile 元数据与删除。
  - D3.5 文档中心：跳转官网文档站。
- 租户管理后台（`apps/tenant`）：
  - T3.1 `apps_detail` 能力申请页签：裁决开发者的能力与 scope 申请。
  - T3.2 `settings` 的 auth-policy 页签：禁用 scope、强制 MFA 角色、用户来源默认值。
  - T3.3 `users`、`users_detail`：终端用户封禁与解封，授权记录与撤销。
- 平台管理后台（`apps/operations`）：
  - O3.1 `oauth_scopes`：scope 目录的新增、编辑与弃用。
  - O3.2 `oauth_keys`：签名密钥列表、常规轮换和紧急轮换（第二审批）。
- 第 1 阶段先裁决 §5.3 的 D-02、D-03、W-08–W-11、W-13、T-09、T-22、T-23、T-32、T-36、O-C23、O-G14、O-G18、O-G30，更新 catalog 和 permissions.json，再重新生成 console-sdk；还要裁决本 change 补充的 N3-01（Webhook 事件目录没有读取路由）。
- 新增页面的三语正文词条（`page.*`、`labels.*`），以及新路由的菜单种子 key。

泳道与工期：FE 主导，MVP3 第 1–8 周。闸口 **MVP3-W**：四个应用的 MVP3 页面对接真实后端，§4 的五项验收全部通过。

不在范围：
- 授权同意页和原生登录页（SDK UI Kit）。
- MVP4 的高危动作全覆盖（H4.1）和第二审批清单对齐（H4.2）。
- 授权中心的 issuer 列表和异常授权风控（O-G14，没有 API）。
- 后端方法实现，由 MVP3 后端 change 负责，该 change 待建。

## Capabilities

### New Capabilities

以下四个能力分别由 `mvp1-web-pages`（developer、tenant、ops）和 `mvp2-web-pages`（website）首次引入。MVP2 及之后的 change 都扩展这四个能力，本 change 只以 ADDED 形式追加 MVP3 的需求。

- `console/website`：官网与账户 H5 的页面行为。本 change 追加文档站和「我的授权」H5。
- `console/developer-console`：开发者后台的页面行为。本 change 追加服务器对接（OAuth 客户端、密钥轮换、scope 申请、Webhook）、授权用户、文件和文档中心入口。
- `console/tenant-console`：租户管理后台的页面行为。本 change 追加能力申请裁决、授权策略、终端用户与授权撤销。
- `console/ops-console`：平台管理后台的页面行为。本 change 追加 scope 目录和签名密钥。

### Modified Capabilities

（无）

## Impact

- 代码：
  - `web/apps/website`：`docs/` 下的 VitePress 子工程，`views/account/authorizations`。
  - `web/apps/developer/src/views/apps/detail/modules/*`，以及 `views/docs` 入口配置。
  - `web/apps/tenant/src/views/{apps/detail/modules,settings/modules,users}`。
  - `web/apps/operations/src/views/oauth/{scopes,keys}`。
  - `web/packages/locales` 的三语词条。
  - `deploy/nginx/website.conf` 的 `/docs/` 挂载。
- 依赖：
  - `f8-console-foundation`：底座、SecretRevealModal、ConfirmReasonDialog、GatedButton、§11 状态组件、step-up、E2E 框架。
  - `mvp1-web-pages`：`apps_detail` 页签框架、`settings` 页签框架、Owl 品牌。
  - `mvp2-web-pages`：官网 i18n 与语言代码裁决（W-14），O-C04 第二审批动作集合，T-31 step-up 清单。
  - MVP3 后端 change（待建）提供本 change 用到的全部 `dev.oauth_client.*`、`dev.webhooks.*`、`dev.authorizations.*`、`dev.files.*`、`tenant.apps.capabilities.decide`、`tenant.auth_policy.*`、`tenant.users.*`、`admin.scopes.*`、`admin.signing_keys.*`、`open.users.me`、`open.authorizations.*`。
- 契约：第 1 阶段的裁决会修改 `docs/contracts/catalog.json`、`docs/product/permissions.json`、`docs/detailed-design/frontend/consoles.md` §6/§7，以及原型 README 中的缺口状态。
