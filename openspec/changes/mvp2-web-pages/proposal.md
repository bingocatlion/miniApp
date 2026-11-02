# Proposal

## Why

MVP1 跑通了「开发者提审 → 租户单级审核 → 发布」，但平台还不能自己开租户，也不能运营。官网申请、运营审批开通、套餐配额、两级审核、双人审批、审计、统计、搜索都还没有页面。MVP2 SaaS 运营要把这些页面补齐，让 Owl 能对外收租户、按套餐管控，并让高危动作都经过第二审批。MVP1 的平台强制下架（O1.3）已经会返回 3902，但审批页要到本阶段才有，所以这批审批要在 MVP2 闭环。

## What Changes

- **官网**（W2.1–W2.3）：租户申请页 `apply`（表单、验证码、1001 字段回填、1005 倒计时、离线、结果页）；套餐页 `pricing` 的数据改由运营维护（来源以 W-04 裁决为准），CTA 带 `?plan=` 预选；首页内容；公告列表与正文；语言切换器读 `public.locales.get`；对外名称统一为 Owl。
- **开发者后台**（D2.1–D2.4）：组织详情的用量页签（`dev.usage.get`）、全局搜索 `search`（`dev.search`）、小程序统计页签（`dev.analytics.query`）、小程序多语言页签（`dev.apps.i18n.*`）。
- **租户管理后台**（T2.1–T2.8）：完整版看板（consoles §7.5）、开发者组织详情、配额用量、租户内检索、统计（下钻与 CSV 导出）、审计（列表与导出）；设置的审核模式（开放 `tenant_then_platform`，仅 TenantOwner 可改）、语言、品牌、自定义域名（仅 Owner）、文案覆盖、通知页签；推荐位排序；站内信抽屉；租户注销申请。审核工作台恢复显示「已转平台复核（抽审命中）」。
- **平台管理后台**（O2.0–O2.10）：
  - 平台复核工作台 `reviews` / `reviews_detail`（第二级审核），复用 `packages/shared` 的审核工作台组件，参数为 `stage=platform`，显示抽审标签；
  - 租户列表与详情（开通、编辑、改套餐、封禁、解封、tombstone）；
  - 入驻申请审批 `tenant-applications`，与官网申请、租户 Owner 激活连成「申请 → 审批 → 邀请 → 激活」主链路；
  - 套餐；跨租户开发者组织；
  - **双人审批 `approvals`**：发起高危动作时收到 3902 并显示待审批结果；顶栏显示本人发起的待审批徽标；审批人批准或驳回，本人发起的行禁用；
  - 审计；统计、分析运维、搜索运维；自定义域名证书激活；平台词条与通知模板；系统设置（含公告维护）。
- 每页正文的三语词条（zh-CN / en-US / ja-JP）。原型只翻译了菜单，正文的 `page.*` 与 `labels.*` 是本阶段新增的工作。
- 第 1 阶段先关闭 `frontend-dev-plan.md` §5.2 的全部缺口（W-、D-、T-、O-C、O-G），更新 catalog 与 permissions.json，并重新生成 console-sdk。

泳道与工期：FE 主导，MVP2 第 1–9 周。闸口 **MVP2-W**（第 9 周）：§4 的 E2E、角色矩阵、路由与方法一致性、三语、品牌五项全部通过。

不在范围：后端方法实现（MVP2 后端 change，F 完成后创建）；开放能力页面（MVP3，包括 `settings?tab=auth-policy`、终端用户、能力申请裁决）；合规页与高危清单对齐（MVP4）；IM 与实时窗（MVP5）。

## Capabilities

### New Capabilities

本 change 与 `mvp1-web-pages` 使用同一组 capability。MVP1 首次引入它们，MVP2 及之后的 change 在同一 capability 下追加 ADDED 需求，不另起新名。本阶段涉及全部四个：

- `console/website`：官网（`apps/website`）对外页面的行为。本阶段新增租户申请、套餐数据、首页与公告内容、语言切换、Owl 品牌。
- `console/developer-console`：开发者后台（`apps/developer`）的页面行为。本阶段新增用量、搜索、统计、多语言。
- `console/tenant-console`：租户管理后台（`apps/tenant`）的页面行为。本阶段新增看板、组织详情、用量、检索、统计、审计、设置各页签、推荐位、站内信、注销申请。
- `console/ops-console`：平台管理后台（`apps/operations`）的页面行为。本阶段新增平台复核、租户与入驻申请、套餐、开发者组织、双人审批、审计、统计与运维、域名、词条与通知模板、系统设置。

### Modified Capabilities

（无。`openspec/specs/` 下还没有主规格，`console/foundation-shell` 与 `console/management-sdk` 由 f8 引入，本阶段不改动它们的需求。）

## Impact

- 代码：`web/apps/{website,developer,tenant,operations}/src/views/**`、各 app 的 `src/service/api/*`、`packages/shared`（审核工作台组件加 `stage` 参数、`GlobalInbox`、`ExportTaskDrawer`、`ApprovalBadge`）、`packages/locales` 正文词条、`web/e2e/**`。
- 契约：`docs/contracts/catalog.json`、`docs/product/permissions.json`、`docs/detailed-design/frontend/consoles.md`，以及 §5.2 缺口涉及的服务文档。裁决后重新生成 `@mp/console-sdk`。
- 依赖：
  - f8-console-foundation 已完成（G4）；
  - `mvp1-web-pages` 已交付，包括共享审核工作台组件、T1.1 的 Owner 激活与 TOTP 登记路由（T-44、T-45）、T1.10 设置页骨架；
  - MVP2 后端方法：`public.tenant_applications.*`、`public.announcements.list`、`public.locales.get`、`dev.usage.get`、`dev.search`、`dev.analytics.query`、`dev.apps.i18n.*`、`tenant.dashboard.get`、`tenant.developer_orgs.get`、`tenant.usage.get`、`tenant.search`、`tenant.analytics.*`、`tenant.audit.*`、`tenant.settings.*`、`tenant.domains.*`、`tenant.i18n_overrides.*`、`tenant.featured.*`、`tenant.inbox.*`、`tenant.tombstone.request`、`admin.reviews.*`、`admin.tenants.*`、`admin.tenant_applications.*`、`admin.plans.*`、`admin.developer_orgs.*`、`admin.approvals.*`、`admin.audit.*`、`admin.analytics.*`、`admin.search.*`、`admin.domains.*`、`admin.i18n.*`、`admin.notifications.templates.*`、`admin.system.*`。这些方法所在的后端 change 待建，未完成前页面只能对 mock 开发，不能验收。
