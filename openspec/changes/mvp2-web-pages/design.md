# Design

## Context

动机见 proposal.md。页面级计划是 `docs/product/frontend-dev-plan.md` §3.2 与 §5.2；交互参考是四份原型 `docs/product/prototypes/{website,developer,tenant,operations}/`（README 的页面表、角色矩阵与缺口清单）；页面规格以 `docs/detailed-design/frontend/consoles.md` §5–§12 为准。

现状与约束：
- f8 已提供 console-sdk（R3 3901 → `conflict`，R4 3902 → `PendingApproval`）、`useList` / `useMutation`（`awaiting_approval` 时每 15 s 轮询 `admin.approvals.list`）、`hasAuth` / `gateReason` / `GatedButton`、§11 状态组件、租户品牌注入、ops 租户切换器、mock 服务与 Playwright 框架。本 change 不重复这些工作。
- `mvp1-web-pages` 交付：租户审核队列与工作台（共享组件，`stage=tenant`）、租户设置页骨架（general、只读的 review-mode）、租户 Owner 接受邀请与首次 TOTP 登记路由（T-44、T-45 的 MVP1 裁决）、运营 `apps` 的强制下架（返回 3902，但 MVP1 没有审批页）。
- 依赖方向沿用 f8：`apps/* → packages/console-sdk-adapter → @mp/console-sdk`，`apps/* → packages/shared → packages/locales`。`packages/shared` 不 import SDK 的面包，也不 import 任何 app。
- §5.2 的缺口在计划中只有问题，没有「建议裁决方向」。下文 G 组给出的方向都是本 change 的建议，全部标为**待确认**，由第 1 阶段任务交契约负责人裁决。
- 搜索方法由 [mvp2-search-backend](../mvp2-search-backend/proposal.md) 跟踪，其余待接入的方法按各阶段依赖登记。后端未就绪前页面对 mock 开发，验收只在真实测试实例上进行（同 f8 D8）。

## Goals / Non-Goals

**Goals:**
- 「官网申请 → 运营审批 → Owner 邀请与激活 → 租户登录」和「高危动作 → 3902 → 第二审批 → 执行」两条主链路可以端到端验收。
- 平台复核与租户审核共用一个工作台组件，两个 app 只注入各自的方法与 `stage`。
- MVP1 遗留的待审批（O1.3 强制下架）在本阶段能被处理。

**Non-Goals:**
- 新增 F 期底座能力（step-up 挑战协议、R4 轮询本身已在 f8）。
- 导出任务列表抽屉 `ExportTaskDrawer` 的数据面（T-27 裁决前只做「站内信通知下载」）。
- 运营后台实时窗（MVP5）、`settings?tab=auth-policy`（MVP3）。

## Decisions

### D1. 审核工作台用「端口」注入，`stage` 只决定方法与展示差异
`packages/shared/src/review/` 里的 `ReviewQueue`、`ReviewWorkbench` 接受一个 `ReviewPort`（`list / get / claim / release / decide / templates`）和 `stage: 'tenant' | 'platform'`。租户 app 用 `tenant.reviews.*` 实现端口，运营 app 用 `admin.reviews.*` 实现。`stage=platform` 时显示「抽审」标签与所属租户列，并隐藏「已转平台复核」提示。
- 备选：在 shared 中按 `stage` 直接调用 SDK。否决：shared 会依赖两个面的 SDK 子包，违反 f8 的分包与依赖方向，也会把 admin 代码打进租户包。
- 运营的 `get` 端口在 O-G01 裁决前用 `admin.reviews.list` 的行数据加占位区块实现，左栏的包结构、校验报告与历史区块在方法缺失时隐藏（读门控规则同 §6）。

### D2. 运营高危动作统一走 `useHighRiskAction`
`apps/operations/src/hooks/use-high-risk-action.ts` 把一次高危写操作串成一条流程：`ConfirmReasonDialog`（原因必填，可选输入对象名二次确认）→ `useMutation` → `1104` 时弹出 `StepUpDialog`，通过后用同一 `request_id` 重提 → `3902` 时显示 `ApprovalPendingResult`，并 `useApprovalStore.register(approval_id)`。租户、开发者组织、小程序、分析后端等页面都调用这个 hook，不各自处理 3902。
- 备选：在每个页面里各写一遍。否决：3902、step-up 和名称确认的行为会在不同页面之间漂移，角色矩阵 E2E 也难以复用。
- 是否触发 3902 由服务端决定，前端不维护「哪些动作要第二审批」的清单。这样 O-C04 / O-C05 无论怎样裁决，前端代码都不用改，只调整 E2E 期望。

### D3. `approvals` 页与顶栏徽标分开取数
页面用 `useList(admin.approvals.list)` 分页展示，并在客户端过滤（G-11 裁决前没有过滤参数）。顶栏 `ApprovalBadge` 读 `useApprovalStore`：f8 的 15 s 轮询只在 `hasAuth('admin.approvals.list')` 时启用；没有该权限的发起人只在本会话内看到「已登记」计数，状态更新取决于 O-C07 的裁决。本人发起的行用 `requested_by === userInfo.user_ref` 判定。

### D4. 申请到激活的主链路 E2E 用测试邮箱取邀请
主链路 E2E（任务 7.2）跨三个 app：官网提交申请（测试环境 `TENANT_APPLICATION_CAPTCHA_PROVIDER=none`）→ 运营 PlatformAdmin 批准 → 从测试 SMTP 收件箱（MailHog 或等价工具，由后端测试实例提供）读取 Owner 邀请链接 → 租户 app 接受邀请并登记 TOTP（MVP1 路由）→ 以 Owner 登录并看到看板。Playwright 用多个 `BrowserContext` 分别承载三个 app。
- 备选：在 mock 服务中伪造邀请 token。否决：只能证明前端串得起来，证明不了 `pending → active` 与 1303 豁免在真实后端成立。mock 版只作为开发期冒烟。

### D5. 导出只做「已开始 + 站内信通知」
`tenant.analytics.export`、`tenant.audit.export`、`admin.audit.export` 成功后只提示导出已开始；文件下载入口来自站内信的 `link`。`ExportTaskDrawer` 留到 T-27 裁决后再做。

### D6. `GlobalInbox` 放在 shared，三端共用
组件放在 `packages/shared/src/inbox/`，通过端口注入 `<surface>.inbox.list / mark_read`；轮询间隔取常量 `INBOX_POLL_MS`（O-C10 裁决前为 60 s）。本 change 把它接到三个控制台：租户（T2.7）、开发者（D2.5）、运营（O2.11）；consoles §6 要求三端都有站内信。

### D7. 图表模块在租户看板与统计页之间复用
`apps/tenant/src/views/home/modules/` 的趋势图、宿主启动图、版本分布、更新漏斗由 `analytics` 页复用；查询参数统一经 `buildAnalyticsQuery(metric, range, groupBy, filters)` 组装，T-28 裁决后只改这一处。开发者统计页签与运营 `analytics` 用同样的组装方式，但各自实现（app 之间不共享代码）。

### D8. 官网继续用 `@sa/axios`，不加载 wasm
`apply`、`pricing`、`announcements`、语言切换都走 f8 D4 保留的 `createFlatRequest`，调用 `/api/v1/public`。验证码组件按提供方动态加载脚本，提供方为 `none` 时不加载。

### D9. 正文词条按页面模块分命名空间
每个页面的正文用 `page.<app>.<module>.*`，状态枚举用 `labels.<enum>.<value>`（如 `labels.approval_state.executed`、`labels.tenant_state.pending`）。三语文件放在 `@mp/web-locales`，CI 的 key 集合比对（f8 任务 8.1）覆盖新增 key；ESLint 规则禁止 `views/**` 模板中出现中文字面量。

### G. §5.2 缺口的裁决建议（全部待确认，第 1 阶段关闭）

| 缺口组 | 建议方向（待确认） | 需更新的文档 |
|---|---|---|
| W-01、W-02、W-03、W-19（含 O-C21） | 两条限流并存（每 IP 每天 5 次、同一邮箱 24 小时 1 次），`1005` 的 `details.reason` 取 `ip` 或 `email`，前端按原因显示文案；新增 `public.tenant_applications.config` 返回 `{captcha_provider, site_key}`，提供方为 `none` 时 `captcha` 不再必填，验证码错误返回 `1001`，`fields=['captcha']`；`create` 返回 `{application_ref, state:'submitted'}`，MVP2 不提供进度查询，结果靠邮件通知；「24h → expired」指第二审批 `approval`，申请本身不过期 | catalog.json、mp-saas §7、user-stories §1、slo-capacity-limits |
| W-04、W-05 | 新增 `public.plans.list`（只返回对外字段，套餐带 `public` 标记），`pricing` 读取它；v1 不展示价格金额，统一显示「联系商务」 | catalog.json、consoles §6.4、架构 D |
| W-06、W-12、W-14、W-15、W-16 | MVP2 不做案例页（从 L 节删除）；公告在运营 `system` 页的公告编辑器维护（写 `platform_settings.announcements`），正文为纯文本、保留换行，不渲染 Markdown 或 HTML；语言代码统一为 `en-US`，切换器读 `public.locales.get`；`VITE_APP_TITLE=Owl`；「三端截图」指开发者、租户、运营三个控制台 | consoles §2 / §6.4、架构 L / P27、mp-server §14.7 |
| D-11、D-19 | `dev.usage.get` 返回 `{items:[{name, limit, used, level:'tenant'\|'org'}]}`，组织用量页同时标出配额属于租户还是组织；`dev.apps.get` 内嵌 `i18n{locale:{name, description}}`，并新增 `dev.apps.i18n.delete` | catalog.json、mp-developer、mp-miniapp |
| T-19 | 成员页签新增 `tenant.developer_orgs.members.list`；小程序页签用 `tenant.apps.list?org=`；用量页签在 MVP2 隐藏 | catalog.json、consoles §6.2 / §6.5 |
| T-24 | 搜索结果的目标路由不在当前角色菜单中时，结果只显示、不可点击；版本结果跳 `apps_detail?tab=versions` | consoles §6.2 |
| T-25、T-26 | 审计导出以 catalog / permissions.json 为准（全部租户角色可导出），修正架构 E 矩阵；`tenant.audit.list` / `admin.audit.list` 的过滤参数定为 `{actor?, method?, object_ref?, from?, to?, tenant?(仅 admin)}`，类别由方法 ID 前缀推导 | catalog.json、架构 E、authn-authz §8 |
| T-27 | 导出完成以站内信通知并带下载 `link`；任务列表方法留到 MVP3 再议（见 D5） | consoles §6.2、mp-notify |
| T-28、T-29 | `tenant.analytics.query` 的参数与 `dev.analytics.query` 对齐：`{metric, from, to, group_by?, host_ref?, app_id?}`，metric 枚举写进 catalog；定义 `tenant.dashboard.get` 与 `tenant.usage.get` 的响应形状，更新成功率 = ready ÷ download | catalog.json、consoles §7.5、mp-saas §4 |
| T-30、T-31 | `tenant.settings.update` 载荷删除 `auth_policy`（以 consoles §6.2 为准）；step-up 清单加入 `tenant.auth_policy.update`、`tenant.tombstone.request` | catalog.json、authn-authz §7 |
| T-34、T-35、T-37 | 新增 `tenant.branding.logo.upload`（PNG / SVG，≤ 512 KB）；新增 `tenant.domains.list`（含验证与证书状态）；`tenant.i18n_overrides.list` 的响应附带可覆盖 key 清单与平台默认文案 | catalog.json、mp-saas §5 / §6 / §8 |
| T-39、T-53 | 在 catalog 中定义 `notify_channels` 结构，并把 `auto_approve_orgs` 移出该结构（与 T-20 一致）；TenantAuditor 可读 i18n 覆盖，以 permissions.json 为准，修正 authn-authz §4 | catalog.json、mp-saas §5、authn-authz §4 |
| T-38 | 注销入口放在 `settings?tab=general`，只对 TenantOwner 可用，并把 `tenant.tombstone.request` 写进 consoles §6.2 的按钮码；返回 `3902`（`approval_id`）；新增 `tenant.tombstone.get` 供租户查看审批状态 | catalog.json、consoles §6.2、state-machines §5 |
| T-40、T-41、T-43 | MVP2 去掉推荐位的 `host_ref`（主键保持 `(tenant_id, slot)`）；slot 由 `set` 隐式创建（命名规则与数量上限按 mp-saas §8a），`tenant.featured.set` 改为 `revisioned=true`；租户面不提供套餐变更方法，`usage` 页显示「如需调整套餐请联系平台」，修正架构 E | catalog.json、consoles §6.2、架构 E |
| O-G01、O-G02、O-C17 | 新增 `admin.reviews.get`（与 `tenant.reviews.get` 同形，另带租户信息）；平台模板即 `review_template.tenant_id IS NULL`，MVP2 新增只读的 `admin.review_templates.list/get`，平台默认模板由迁移种子提供；运营面不做 3202 自审拦截的界面状态，等 MVP1 的 T-02 裁决结果 | catalog.json、mp-review §6、consoles §7.2 |
| O-C01、O-C02、O-C03 | 按路由角色补读权限：`admin.tenants.list/get` 授予 Finance、Auditor、Security；`admin.apps.list/get` 授予 Auditor；`admin.analytics.query` 授予 Finance | permissions.json、catalog.json |
| O-C04、O-C05、O-C06、O-C07 | 第二审批动作以 state-machines §8 为准，再加 `admin.tenants.unsuspend`（保留 catalog 的要求，补进 §8）和 MVP5 的 `admin.realtime.credentials.issue`，permissions.json 的 `secondApprover` 按此补齐；审批人统一为 PlatformAdmin 或 PlatformSecurity，修正 mp-server §14.6 与 authn-authz §7；`admin.approvals.list` 增加 `mine=true` 并授予全部平台角色（非审批角色只能看本人发起的），`approvals` 路由的 `meta.roles` 写成全部平台角色 | state-machines §8、permissions.json、mp-server §14.6、authn-authz §7、consoles §6.3 / §8 |
| O-C10、O-C11、O-C12 | 站内信轮询 60 s（以 consoles 为准，修正 mp-notify §7）；租户切换器对全部平台角色显示（修正架构 K）；套餐表单列出 `tenant_plan` 的全部配额列并分组，修正 consoles 的「13 项」 | mp-notify §7、架构 K、consoles §6.3 |
| O-C20、O-G28、O-G29、O-G09 | 搜索引擎类型只读展示，切换靠配置与重建；在 `dual_write_until` 之前切回原后端也算 `analytics.backend_switch`，同样需第二审批；`admin.analytics.query` 增加 `from / to / group_by / app_id` 参数；新增 `admin.analytics.export`（异步，审计） | 架构 K、mp-search §9、mp-analytics、catalog.json |
| O-G03、O-G05、O-G07、O-G11 | `tenants_detail` 的域名、审计页签用 `admin.domains.list?tenant=`、`admin.audit.list?tenant=`；新增 `admin.tenants.usage.get`；成员页签与「任命所有者」不在 MVP2 范围；`admin.tenants.plan.set{plan_id}` 不做租户级配额覆盖；首页继续用各列表的 `total`；`admin.approvals.list` 增加 `state / action` 过滤，并新增 `admin.approvals.get` | catalog.json、consoles §6.3 |
| O-G15、O-G17、O-G20、O-G23 | `admin.domains.activate{cert_ref}`，并新增 `admin.domains.disable{reason}`，用于驳回或下线；审计过滤同 T-26；抽审比例只在套餐表单的 `platform_sample_ratio` 中维护；删除仍有租户在用的套餐返回 `3103` | catalog.json、mp-saas §6、state-machines |
| O-G25、O-G26、O-G27 | MVP2 不新增 `admin.developer_orgs.get`，详情用列表行数据在抽屉中展示；新增 `admin.system.settings.get`，返回 `{key, value, revision}[]`；`kill.*` 开关不纳入第二审批，但要求 step-up 与原因 | catalog.json、mp-server §14.7、state-machines §8 |
| O-G10、O-G31、O-G32 | 通知模板路径改为 `/notify/templates/{template}/{locale}`，租户覆盖用 `X-Tenant-Id`；`admin.i18n.messages.list` 返回 `{key, locale, default, override?, missing_locales[]}`；模板保存 MJML 源码，由服务端编译，参数清单来自 mp-notify 的模板注册表 | catalog.json、mp-notify §5、mp-server §14.7 |

裁决结果写回上表所列文档后，specs 中所有「以 X 的裁决为准」的位置在第 1 阶段末统一复核；裁决与 specs 冲突时，用 `openspec` 更新本 change 的 specs，再开始页面实现。

### D10. 开发者自助入驻（用户 2026-11-02 决定补进 MVP2）
MVP1 已有组织创建 → `pending` → 租户手工审批（mvp1 T1.5）。MVP2 补齐自助入驻的其余部分（mp-developer §5、US-ORG-02/03）：
- 租户侧：`settings` 增加「组织入驻自动审批」开关，写 `auto_approve_orgs`（mvp1 任务 1.8 把它移出 `notify_channels`，最终字段位置以该任务为准）；开启后新建组织直接 `active`。
- 开发者侧：组织状态变化（`org.approved` / `org.rejected`）经站内信（D2.5）通知并跳转 `orgs_detail`；被驳回的组织显示驳回原因与「重新创建组织」引导；`pending` 期间工作台显示进度说明。
- 开发者账号归属一个租户（`users.tenant_id`），创建组织时 `tenant_ref` 取自当前账号所属租户，不提供租户选择（mp-developer §5；mvp1 任务 1.16）。

## Risks / Trade-offs

- [§5.2 裁决拖延，页面无法定稿] → 第 1 阶段按缺口组分任务，每组单独关闭；页面实现只阻塞在对应组上，其余页面继续。读方法缺失的区块按 §6 读门控隐藏，不阻塞整页交付。
- [MVP1 遗留的 3902 审批在 MVP2 上线前已过期（24 h）] → 上线说明写明：MVP1 期间的强制下架在 `approvals` 上线前不会生效，需要时重新发起。
- [审核模式开放 `tenant_then_platform` 后平台复核积压] → `reviews` 队列按 `due_at` 显示倒计时；运营可在套餐表单下调 `platform_sample_ratio`（只影响新提审，见 mp-review 运维说明）。
- [主链路 E2E 依赖测试 SMTP 与真实后端] → 后端测试实例未就绪前，主链路只在 mock 上冒烟；闸口 MVP2-W 要求在真实实例上跑通。
- [共享工作台改动影响 MVP1 已验收的租户审核] → 工作台改动必须同时跑租户与运营两组组件测试，以及 MVP1 的审核 E2E 回归。
- [运营角色读权限（O-C01–O-C03）未补齐] → 读门控会隐藏页面主体，角色矩阵 E2E 以裁决后的 permissions.json 为基准生成，未裁决前把这些角色的期望标记为 `pending`，不作为闸口条件。

## Migration Plan

前端只新增页面，没有数据迁移。上线顺序：
1. 第 1–2 周关闭缺口并重新生成 SDK；
2. 第 3–8 周各 app 的页面按泳道并行，先对 mock 开发，后端方法到位后切到测试实例；
3. 第 8–9 周跑 E2E 与角色矩阵，第 9 周 MVP2-W 闸口。

审核模式的开放与后端种子套餐的切换同时发布：后端先把默认套餐改为 `tenant_then_platform`，前端再开放设置页的选项。回滚时切回上一版静态产物，设置页恢复只读，已进入 `platform_review` 的版本仍可通过运营 `reviews` 处理，因为该页面不随回滚撤下。

## Open Questions

