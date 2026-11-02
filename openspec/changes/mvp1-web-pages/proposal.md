# Proposal

## Why

F 阶段（f8-console-foundation）只交付了四个前端应用的底座：登录、MFA、动态菜单、按钮码、i18n、品牌注入与错误码映射，没有任何业务页面。MVP1 的目标是上架主链路闭环（开发者上传 → 提审 → 租户审核 → 租户批准宿主绑定 → 发布），前端必须在开发者后台、租户管理后台、平台管理后台补齐这条链路上的页面，后端 MVP1 方法到位后才能联调验收。2026-11-02 用户已决定 MVP1 的单级审核由租户承担（`docs/product/frontend-dev-plan.md` §1.1），租户审核工作台因此成为 MVP1 的关键页面。

## What Changes

- **开发者后台（`web/apps/developer`）**，计划 §3.1 D1.1–D1.11：登录子模块业务字段（注册、找回密码、邮箱验证、TOTP）、接受邀请、工作台、组织与成员、小程序登记与概览、版本上传（预检、单请求 / 分片、续传）、版本列表与详情（提审、撤回、下载）、审核记录、发布面板（发布、灰度、回滚、上下架）、宿主绑定申请、账号与 MFA、错误页。
- **租户管理后台（`web/apps/tenant`）**，计划 §3.1 T1.1–T1.10：品牌化登录、基础版首页待办、宿主 App 与 Host Key（签发、轮换、吊销，secret 一次展示）、上架绑定审批、开发者组织入驻审批、**审核队列与审核工作台**（领取、释放、checklist、裁决）、审核模板、本租户小程序管控、成员、基础设置（审核模式只读）。
- **平台管理后台（`web/apps/operations`）**，计划 §3.1 O1.1–O1.4：TOTP 登录、按角色门控的首页待办、跨租户小程序管控（强制下架走双人审批 3902）、运营账号、角色、菜单与 Casbin 策略。
- **审核工作台公共组件**：队列与工作台放在 `packages/shared`，租户版做 `stage=tenant` 单级审核；运营版在 MVP2 以 `stage=platform` 复用。
- **MVP1 审核模式**：按 T-01 裁决，MVP1 只运行 `tenant_only`（抽审比例 0）。设置页只读展示审核模式，审核工作台不出现「已转平台复核」分支。
- **页面正文三语**：所有 MVP1 页面正文的 `page.*` / `labels.*` 词条按 zh-CN / en-US / ja-JP 补齐（原型只翻译了菜单与顶栏）。
- **契约裁决**：开工第 1 阶段先关闭计划 §5.1 的缺口（T-01 优先，以及 T-02、T-55 等），更新 catalog、permissions.json 与相关设计文档，并重新生成 console-sdk。
- 闸口 **MVP1-W**（上架主链路前端闭环）：开发者上传 → 提审 → 租户审核 → 租户批准绑定 → 发布，E2E、角色矩阵、i18n 与品牌检查全部通过。

泳道：FE-D（开发者）、FE-T（租户）、FE-O（运营）三条，按 MVP1 开工周计第 1–10 周。不在范围：官网页面（MVP1 无官网页面）；平台复核工作台、双人审批页与 MVP2+ 页面；任何后端方法实现（由 MVP1 后端 change 交付，本 change 只声明依赖）。

## Capabilities

### New Capabilities
- `console/developer-console`：开发者后台业务页面的可观察行为：账号与组织、小程序登记、版本上传与提审、审核记录、发布与上下架、宿主绑定申请，以及各角色的可见性与错误处理。
- `console/tenant-console`：租户管理后台业务页面的可观察行为：宿主与 Host Key、上架绑定审批、开发者组织审批、审核队列与工作台、审核模板、小程序管控、成员与设置，以及租户品牌与角色门控。
- `console/ops-console`：平台管理后台业务页面的可观察行为：运营登录、首页待办、跨租户小程序管控（含双人审批结果）、运营账号与访问控制。

MVP2–MVP5 的前端 change（`mvp2-web-pages` 等）在这三个能力上继续追加需求；官网能力 `console/website` 由 MVP2 change 首次引入，本 change 不创建。

### Modified Capabilities

（无。f8 的 `console/foundation-shell`、`console/management-sdk` 行为不变，本 change 只在其上新增页面。）

## Impact

- 代码：`web/apps/{developer,tenant,operations}/src/views/**`、各应用 `src/service/api/*` 薄函数、`web/packages/shared`（审核队列 / 工作台、校验报告、ConfirmReasonDialog 等页面级公共组件）、`web/packages/locales`（`page.*` / `labels.*` 三语）、`web/e2e`（MVP1 旅程与角色矩阵）、各应用 `menu-keys.json` 与菜单种子 key 清单。
- 契约与文档：`docs/contracts/catalog.json`、`docs/product/permissions.json`、`docs/detailed-design/frontend/consoles.md`、`services/mp-review.md`、`db/state-machines.md`、`security/authn-authz.md`、`product/user-stories.md` 中与 §5.1 缺口相关的条目。
- 依赖：f8-console-foundation 全部完成（G4）；MVP1 后端 change（待建）提供 `auth.*`、`dev.{orgs,members,invites,apps,versions,reviews,releases}.*`、`tenant.{reviews,review_templates,host_apps,host_bindings,developer_orgs,apps,members,settings}.*`、`admin.{apps,users,roles,menus,policies}.*` 方法与种子数据（含 `review_mode=tenant_only` 的种子套餐）。
- 对应 `docs/product/frontend-dev-plan.md` §3.1、§4、§5.1。
