# Tasks

> 任务格式：`- [ ] N.M 描述；依赖：…；验证：…`。计划编号（W2.x / D2.x / T2.x / O2.x）沿用 `docs/product/frontend-dev-plan.md` §3.2，缺口编号沿用 §5.2。后端方法所在的 MVP2 后端 change 待建，写作「MVP2 后端 `xxx`（后端 change 待建）」。后端未就绪时页面对 `web/e2e/mock-server` 开发，验收只在真实测试实例上进行。

## 1. 契约裁决与 SDK 再生成（第 1–2 周，FE + 契约负责人）

- [ ] 1.1 裁决 W-01、W-02、W-03、W-19（含 O-C21）：申请限流口径与 `1005` 的 `details.reason`、验证码配置方法与 `none` 时是否必填、`create` 响应体、「24h → expired」的指向（建议见 design G 表）；更新 catalog.json、`services/mp-saas.md` §7、`product/user-stories.md` §1、`nfr/slo-capacity-limits.md`；依赖：无；验证：评审记录附四项结论，catalog 中 `public.tenant_applications.create` 带响应 schema
- [ ] 1.2 裁决 W-04、W-05：是否新增 `public.plans.list` 及其对外字段、价格展示方式；更新 catalog.json、consoles §6.4、架构 D 节；依赖：无；验证：consoles §6.4 的 `pricing` 行写明数据来源
- [ ] 1.3 裁决 W-06、W-12、W-14、W-15、W-16：案例页去留、公告维护入口与正文格式、语言代码 `en-US`、`VITE_APP_TITLE=Owl`、「三端截图」含义；更新 consoles §2 / §6.4、mp-server §14.7、架构 L / P27；依赖：无；验证：consoles §2 的 website `VITE_APP_TITLE` 为 Owl，全文检索不再出现 `zh-CN / en / ja-JP` 写法
- [ ] 1.4 裁决 D-11、D-19：`dev.usage.get` 返回结构与配额层级；多语言读取来源与 `dev.apps.i18n.delete`；更新 catalog.json、mp-developer、mp-miniapp；依赖：无；验证：catalog 中 `dev.usage.get` 有 response schema，`dev.apps.i18n.*` 方法集合定稿
- [ ] 1.5 裁决 T-19、T-24、T-25、T-26、T-27、T-28、T-29：组织详情各页签读方法、搜索结果跳转规则、审计导出权限、审计过滤参数、导出任务的跟踪方式、统计参数与 metric 枚举、看板与用量响应形状；更新 catalog.json、consoles §6.2 / §6.5 / §7.5、架构 E、authn-authz §8、mp-saas §4；依赖：无；验证：catalog 中 `tenant.dashboard.get`、`tenant.usage.get`、`tenant.analytics.query` 有完整 schema
- [ ] 1.6 裁决 T-30、T-31、T-34、T-35、T-37、T-39、T-53：settings 提交体去掉 `auth_policy`、租户面 step-up 清单、Logo 上传方法、`tenant.domains.list`、可覆盖 key 清单的来源、`notify_channels` 结构、Auditor 读 i18n 覆盖；更新 catalog.json、authn-authz §4 / §7、mp-saas §5 / §6 / §8；依赖：无；验证：catalog 的 `tenant.settings.update` 载荷不含 `auth_policy`，authn-authz §7 清单与 catalog 一致
- [ ] 1.7 裁决 T-38：注销入口位置、返回 `3902` 还是 200、租户如何跟踪审批（建议 `tenant.tombstone.get`）；把 `tenant.tombstone.request` 写进 consoles §6.2 的按钮码；更新 catalog.json、state-machines §5；依赖：1.9（审批模型）；验证：`check-route-methods` 不再报 `tenant.tombstone.request`
- [ ] 1.8 裁决 T-40、T-41、T-43：推荐位的 `host_ref` 与主键、slot 目录与 `revisioned`、租户面套餐变更职责；更新 catalog.json、consoles §6.2、架构 E；依赖：无；验证：catalog 的 `tenant.featured.set` 的 `revisioned` 与 mp-saas §8a 一致
- [ ] 1.9 裁决 O-C04、O-C05、O-C06、O-C07（含 O-C08 的后续、C-24）：第二审批动作集合、`unsuspend` 是否需要审批、审批人角色、发起人如何查看本人发起的审批、`approvals` 路由的 `meta.roles`；更新 state-machines §8、permissions.json `secondApprover`、mp-server §14.6、authn-authz §7、consoles §6.3 / §8；依赖：无；验证：三份文档的高危清单逐项一致，`approvals` 的 `meta.roles` 是具体角色列表，菜单种子可写入
- [ ] 1.10 裁决 O-G01、O-G02、O-C17：`admin.reviews.get` 响应形状、平台 checklist 模板来源（`admin.review_templates.*`）、运营面 3202 是否保留；更新 catalog.json、mp-review §6、consoles §7.2；依赖：MVP1 的 T-02 裁决结果；验证：catalog 含 `admin.reviews.get`，consoles §7.2 写明 `stage=platform` 的模板来源
- [ ] 1.11 裁决 O-C01、O-C02、O-C03：`tenants`、`apps`、`analytics` 的路由角色与读方法权限对齐；更新 permissions.json、catalog.json 或 consoles §6.3；依赖：无；验证：脚本对比 consoles §6.3 的 `meta.roles` 与各页主读方法的角色，差集为空
- [ ] 1.12 裁决 O-C10、O-C11、O-C12：站内信轮询间隔、租户切换器显示的角色、套餐表单配额项；更新 mp-notify §7、架构 K、consoles §1 / §6.3；依赖：无；验证：consoles 与 mp-notify 的轮询间隔一致
- [ ] 1.13 裁决 O-C20、O-G28、O-G29、O-G09：搜索 / 分析后端运维的 API 范围、切回旧后端是否需要审批、`admin.analytics.query` 参数、`admin.analytics.export`；更新架构 K、mp-search §9、mp-analytics、catalog.json；依赖：1.9；验证：catalog 中 `admin.analytics.query` 的 query 参数定稿
- [ ] 1.14 裁决 O-G03、O-G05、O-G07、O-G11、O-G15、O-G17、O-G20、O-G23、O-G25、O-G26、O-G27：租户详情页签方法、`plan.set` 载荷、首页聚合、审批过滤与 `get`、域名驳回 / 下线、审计过滤、抽审比例入口、删除在用套餐、组织详情、系统设置读取、`kill.*` 是否需要审批；更新 catalog.json、consoles §6.3、mp-saas §6、mp-server §14.7、state-machines §8；依赖：1.9；验证：评审记录逐项列出结论与修改的文档
- [ ] 1.15 裁决 O-G10、O-G31、O-G32：通知模板主键与路径、`admin.i18n.messages.list` 响应形状、MJML 编辑与参数清单来源；更新 catalog.json、mp-notify §5、mp-server §14.7；依赖：无；验证：catalog 中两组方法有 response schema
- [ ] 1.16 以裁决后的 catalog.json 与 permissions.json 重新运行 f1 `gen-sdk.mjs`，再生成 `@mp/console-sdk` 的 TS 类型、`perm-codes.ts`、`rules.<methodId>`，并补齐 mock 服务中 MVP2 方法的 fixture；依赖：1.1–1.15；验证：`gen-sdk.mjs --check` 与 CS-14 覆盖断言通过，mock 服务对每个新方法返回 `code=0` 样本
- [ ] 1.17 按裁决结果复核本 change 的 specs：把「以 X 的裁决为准」的位置改写为确定行为，与裁决冲突的需求用 openspec 更新；依赖：1.1–1.15；验证：`openspec validate mvp2-web-pages` 通过，specs 中不再出现「以 … 的裁决为准」

## 2. 共享组件（第 2–3 周，FE）

- [ ] 2.1 把 MVP1 的审核队列与工作台改为端口注入：`packages/shared/src/review/{ReviewQueue,ReviewWorkbench}.vue` 接受 `ReviewPort` 与 `stage`；`stage=platform` 时显示「抽审」标签与租户列，隐藏「已转平台复核」提示（design D1）；依赖：`mvp1-web-pages` 的审核组件；验证：组件测试用两个假端口分别覆盖 `tenant` 与 `platform`，MVP1 审核 E2E 回归全绿
- [ ] 2.2 实现 `packages/shared/src/inbox/GlobalInbox.vue`：端口注入 `list / mark_read`，未读徽标，抽屉列表，单条已读并跳转 `link`，「全部已读」，轮询间隔取 `INBOX_POLL_MS`（design D6）；依赖：1.12；验证：组件测试覆盖单条、全部已读、轮询暂停（页面隐藏时）三种情形
- [ ] 2.3 实现 `packages/shared` 的 `StepUpDialog`（`1104` 携 `challenge_id` → TOTP → 用同一 `request_id` 重提）、`ConfirmReasonDialog` 的名称二次确认模式、`ApprovalPendingResult`；依赖：f8 `useMutation`；验证：组件测试覆盖取消 step-up 后不重提、名称不一致时确认按钮禁用
- [ ] 2.4 在 `@mp/web-locales` 增加本阶段共享组件与状态枚举的三语词条（`labels.approval_state.*`、`labels.tenant_state.*`、`labels.application_state.*`、`labels.review_stage.*`）；加 ESLint 规则禁止 `views/**` 模板出现中文字面量；依赖：f8 任务 8.1；验证：三语 key 集合比对通过，故意写入中文字面量的分支 lint 失败

## 3. 官网（第 3–4 周，FE）

- [ ] 3.1 W2.1 `apply`：`web/apps/website/src/views/apply/index.vue` 与 `modules/{apply-form,apply-result,captcha-widget}.vue`；字段与校验按 `rules.public.tenant_applications.create`，`?plan=` 预选，`1001` 字段回填、`1003` 重试并显示 `request_id`、`1005` 按 `details.reason` 显示文案与倒计时、离线横幅、结果视图；验证码按提供方加载；依赖：1.1、MVP2 后端 `public.tenant_applications.create`（后端 change 待建）；验证：vitest 覆盖表单规则与防重复提交，Playwright 覆盖 success / 1001 / 1005 / offline 四种状态
- [ ] 3.2 W2.2 `pricing`：`views/pricing/index.vue` 按 1.2 的裁决读取套餐数据，CTA 跳 `/apply?plan=<plan_id>`，显示「当前版本不提供在线支付与自助升级」；依赖：1.2、MVP2 后端 `public.plans.list`（若裁决新增，后端 change 待建）；验证：Playwright 断言 CTA 链接与预选，页面无支付或升级按钮
- [ ] 3.3 W2.3 `home`、`announcements`：首页正文内容与三端截图；公告列表 `views/announcements/index.vue` 调 `public.announcements.list`，按语言取 `title_i18n` / `body_i18n`，纯文本正文（按 1.3 裁决），覆盖 loading / empty / error 保留旧数据 / 1005 / offline；依赖：1.3、MVP2 后端 `public.announcements.list`（后端 change 待建）；验证：Playwright 覆盖五种状态与切换语言
- [ ] 3.4 官网语言切换器读 `public.locales.get`，优先级 `?lang=` → 本地偏好 → 浏览器 → `zh-CN`；`VITE_APP_TITLE=Owl`，页头页脚与 `document.title` 统一为 Owl；依赖：1.3、MVP2 后端 `public.locales.get`（后端 change 待建）；验证：vitest 优先级用例通过，Playwright 断言 `document.title` 含 Owl
- [ ] 3.5 官网正文三语词条：`page.website.{home,pricing,apply,announcements}.*`（表单标签、校验提示、限流两种原因、结果页、空状态），zh-CN / en-US / ja-JP 全部译齐；依赖：3.1–3.4；验证：三语 key 集合相等，Playwright 在 en-US、ja-JP 下截图无中文残留

## 4. 开发者后台（第 3–5 周，FE）

- [ ] 4.1 D2.1 `orgs_detail?tab=usage`：`web/apps/developer/src/views/orgs/detail/modules/usage-tab.vue` 调 `dev.usage.get`，按 1.4 的结构显示配额项与层级；页签与工作台配额卡按 `hasAuth('dev.usage.get')` 门控；依赖：1.4、MVP2 后端 `dev.usage.get`（后端 change 待建）；验证：Playwright 对 Owner / Admin / Editor / Viewer 断言页签显隐与直接访问 403
- [ ] 4.2 D2.2 `search`：`views/search/index.vue` 调 `dev.search{q, type}`，高亮、分类型结果、跳转 `apps_detail` / `versions_detail`；`3500` 未开启、`3501` 可重试保留旧结果、no-results；依赖：MVP2 后端 `dev.search`（[mvp2-search-backend](../mvp2-search-backend/proposal.md)）；验证：Playwright 覆盖 3500 / 3501 / no-results，vitest 断言 `tenant_id:other` 原样提交
- [ ] 4.3 D2.3 `apps_detail?tab=analytics`：`views/apps/detail/modules/analytics-tab.vue` 调 `dev.analytics.query{metric, from, to, group_by}`，DAU / MAU、启动、更新漏斗、版本分布；`3600` / `3601` 状态；宿主名称来源按 MVP1 的 D-08 裁决；依赖：MVP2 后端 `dev.analytics.query`（后端 change 待建）；验证：Playwright 覆盖 3600 与 3601 保留旧数据，组件测试覆盖时间范围切换
- [ ] 4.4 D2.4 `apps_detail?tab=i18n`：`modules/i18n-tab.vue` 按 1.4 的读取来源显示各语言名称与简介，编辑 / 保存按 `hasAuth('dev.apps.i18n.put')` 显示，删除按裁决接入；`1304 max_locales` 配额提示；依赖：1.4、MVP2 后端 `dev.apps.i18n.*`（后端 change 待建）；验证：Playwright 断言 Viewer 无编辑按钮，1304 显示配额且保留输入
- [ ] 4.6 D2.5 站内信：在 `apps/developer/src/layouts/modules/global-header` 挂载 `GlobalInbox`，端口实现 `dev.inbox.list/mark_read`；依赖：2.2、MVP2 后端 `dev.inbox.*`（后端 change 待建）；验证：Playwright 覆盖未读数、单条跳转、全部已读后未读为 0
- [ ] 4.7 D2.6 自助入驻（design D10）：`orgs` / `home` 显示组织入驻进度；`org.approved` / `org.rejected` 站内信跳转 `orgs_detail`；被驳回组织显示原因与「重新创建组织」引导；`tenant_ref` 取当前账号所属租户；依赖：mvp1 任务 1.8（T-20）与 1.16（D-07）、4.6、MVP2 后端 `dev.orgs.*` 与入驻通知（后端 change 待建）；验证：Playwright 跨面用例：开发者创建组织 → 租户驳回（带原因）→ 开发者收到站内信并看到原因；租户开启自动审批后新建组织直接 `active`
- [ ] 4.5 开发者后台本阶段正文三语词条：`page.developer.{usage,search,analytics,i18n}.*` 与配额项名称 `labels.quota.*`；依赖：4.1–4.4；验证：三语 key 集合相等，en-US / ja-JP 截图无中文残留

## 5. 租户管理后台（第 3–7 周，FE）

- [ ] 5.1 T2.1 `home`（完整版）：`web/apps/tenant/src/views/home/index.vue` 与 `modules/{stat-cards,trend-chart,host-launch-chart,version-pie,update-funnel,quota-card}.vue`；一次 `tenant.dashboard.get`，趋势走 `tenant.analytics.query`（`buildAnalyticsQuery`，design D7）；待审卡按路由角色可点，配额卡按 `hasAuth('tenant.usage.get')` 显示，>80% 黄、>95% 红并带百分比文字；`3600` / `3601`；依赖：1.5、MVP2 后端 `tenant.dashboard.get`、`tenant.analytics.query`、`tenant.usage.get`（后端 change 待建）；验证：Playwright 对五个租户角色断言卡片显隐与可点击性，覆盖 3600 / 3601
- [ ] 5.2 T2.2 `developer-orgs_detail`：`views/developer-orgs/detail/[org].vue` 调 `tenant.developer_orgs.get`；成员、小程序页签按 1.5 裁决的方法接入，方法缺失的页签隐藏；封禁 / 解封沿用 MVP1 的门控与原因弹窗；`1002` → 404；依赖：1.5、MVP2 后端 `tenant.developer_orgs.get` 及裁决新增的读方法（后端 change 待建）；验证：Playwright 覆盖详情加载、404、Owner / Admin 以外角色 403
- [ ] 5.3 T2.3 `usage`：`views/usage/index.vue` 调 `tenant.usage.get`，阈值着色与看板共用 `quota-card` 组件，显示「如需调整套餐请联系平台」（按 1.8 的 T-43 裁决）；依赖：1.5、1.8、MVP2 后端 `tenant.usage.get`（后端 change 待建）；验证：Playwright 断言 Reviewer 直接访问 403，96% 项显示红色与文字
- [ ] 5.4 T2.4 `search`：`views/search/index.vue` 调 `tenant.search{q, type}`，小程序 / 组织 / 版本三个页签，结果跳转规则按 1.5 的 T-24 裁决；`3500` / `3501` / no-results；依赖：1.5、MVP2 后端 `tenant.search`（[mvp2-search-backend](../mvp2-search-backend/proposal.md)）；验证：Playwright 对五个角色断言结果可点击性符合裁决，覆盖 3500 / 3501
- [ ] 5.5 T2.4 `analytics`：`views/analytics/index.vue` 复用看板图表模块，按宿主 / 小程序下钻，时间范围上限取套餐保留期；导出 `tenant.analytics.export` 后提示「导出已开始，完成后将通过站内信通知」（design D5）；依赖：1.5、MVP2 后端 `tenant.analytics.query/export`（后端 change 待建）；验证：Playwright 覆盖下钻、导出成功提示、导出 1005 倒计时
- [ ] 5.6 T2.4 `audit`：`views/audit/index.vue` 调 `tenant.audit.list`，过滤条件按 1.5 的 T-26 裁决，详情抽屉只读 JSON，导出 `tenant.audit.export` 按 permissions.json 门控；依赖：1.5、MVP2 后端 `tenant.audit.list/export`（后端 change 待建）；验证：Playwright 覆盖过滤、详情抽屉、导出提示与角色矩阵
- [ ] 5.7 T2.5 `settings?tab=review-mode`：选项开放 `tenant_then_platform`，仅 TenantOwner 可改，TenantAdmin 只读并提示；保存走 `tenant.settings.update`（`expected_revision`、step-up `StepUpDialog`）、`1001` 字段错误、`3901` 冲突；同时在审核工作台恢复「已转平台复核（抽审命中）」提示（MVP1 按 T-01 隐藏）；依赖：2.1、2.3、MVP2 后端 `tenant.settings.*` 与默认套餐切换（后端 change 待建）；验证：Playwright 覆盖 Admin 只读、Owner 经 step-up 保存、1001；E2E 断言抽审命中后工作台显示转平台复核
- [ ] 5.8 T2.5 `settings?tab=locales`、`branding`：语言启用与默认语言；品牌名称、主色（对比度 < 4.5:1 警告并自动换深色字）、Logo（按 1.6 的 T-34 裁决接入上传）、实时预览；保存 `tenant.settings.update`，`3901` 冲突；依赖：1.6、MVP2 后端 `tenant.settings.*`（后端 change 待建）；验证：vitest 对比度计算用例，Playwright 覆盖 `#ffd400` 警告与 3901
- [ ] 5.9 T2.5 `settings?tab=domains`：仅 TenantOwner 显示；列表按 1.6 的 `tenant.domains.list` 裁决、添加 `tenant.domains.create` 并显示 TXT 记录、验证 `tenant.domains.verify`（`txt_not_found`、每分钟 1 次限流）、删除二次确认、`1304 custom_domain`、step-up；依赖：1.6、2.3、MVP2 后端 `tenant.domains.*`（后端 change 待建）；验证：Playwright 覆盖 Admin 无页签、1304、txt_not_found、删除确认
- [ ] 5.10 T2.5 `settings?tab=i18n`、`notify`：覆盖词条 `tenant.i18n_overrides.list/put/delete`，key 选择器来自 1.6 裁决的 key 清单，`error.*` 前端拒绝；保存后刷新 `i18n_override_etag` 并合并（f8 任务 8.3）；通知渠道按 1.6 的 `notify_channels` 结构编辑；依赖：1.6、MVP2 后端 `tenant.i18n_overrides.*`、`tenant.settings.*`（后端 change 待建）；验证：Playwright 覆盖覆盖 `page.home.title` 后重新登录看到新文案、`error.*` 不发请求
- [ ] 5.11 T2.6 `featured`：`views/featured/index.vue` 调 `tenant.featured.list`，按 slot 拖拽排序（`vue-draggable-plus`）与键盘上移 / 下移，保存 `tenant.featured.set`（按 1.8 的 `revisioned` 与 `host_ref` 裁决），`1001` 标出非 listed 条目；依赖：1.8、MVP2 后端 `tenant.featured.*`（后端 change 待建）；验证：Playwright 覆盖键盘排序保存与 1001，axe 无 serious
- [ ] 5.12 T2.7 站内信：在 `apps/tenant/src/layouts/modules/global-header` 挂载 `GlobalInbox`，端口实现 `tenant.inbox.list/mark_read`；依赖：2.2、MVP2 后端 `tenant.inbox.*`（后端 change 待建）；验证：Playwright 覆盖未读数、单条跳转、全部已读后未读为 0（AC-SET-07）
- [ ] 5.13 T2.8 注销申请：入口与返回处理按 1.7 的 T-38 裁决（建议放 `settings?tab=general`）；仅 TenantOwner 可用，TenantAdmin 看到禁用按钮与原因；`reason`、`export_before_delete` 必填，输入租户名称确认，step-up；返回 `3902` 时显示待平台审批，有状态读取方法时显示审批进度；依赖：1.7、2.3、MVP2 后端 `tenant.tombstone.*`（后端 change 待建）；验证：Playwright 覆盖 Admin 禁用、名称不一致禁用确认、Owner 提交后显示待审批
- [ ] 5.15 T2.9 组织入驻自动审批开关（design D10）：`settings` 增加开关，保存走 `tenant.settings.update` 带 `expected_revision`，字段位置按 T-20 裁决；`developer-orgs` 页顶部显示当前是否自动审批；依赖：mvp1 任务 1.8（T-20）、MVP2 后端 `tenant.settings.update`（后端 change 待建）；验证：Playwright 开关开启后开发者新建组织不进入待审批队列；`3901` 冲突保留输入
- [ ] 5.14 租户管理后台本阶段正文三语词条：`page.tenant.{home,developer_orgs_detail,usage,search,analytics,audit,settings,featured,inbox,tombstone}.*`，含品牌对比度警告、域名 TXT 说明、注销确认文案；依赖：5.1–5.13；验证：三语 key 集合相等，en-US / ja-JP 截图无中文残留

## 6. 平台管理后台（第 3–8 周，FE）

- [ ] 6.1 实现 `apps/operations/src/hooks/use-high-risk-action.ts`（design D2）：原因弹窗 → `useMutation` → `1104` step-up 重提 → `3902` 结果与 `useApprovalStore.register`；把 MVP1 `apps` 页的强制下架改为调用该 hook；依赖：2.3、f8 `useMutation`；验证：vitest 覆盖 0 / 1104 / 3902 / 1103 / 3901 五条分支，MVP1 `apps` E2E 回归全绿
- [ ] 6.2 O2.5 顶栏 `ApprovalBadge`：读 `useApprovalStore`，有 `admin.approvals.list` 时 15 s 轮询并按 `approval_id` 匹配，`executed` / `rejected` / `expired` 时移除并通知；无该权限的角色按 1.9 的 O-C07 裁决处理；依赖：1.9、6.1、MVP2 后端 `admin.approvals.list`（后端 change 待建）；验证：vitest 假时钟覆盖三种终态，Playwright 断言 3902 后徽标 +1
- [ ] 6.3 O2.5 `approvals`：`views/approvals/index.vue` 调 `admin.approvals.list`（按 1.14 裁决接入过滤或客户端过滤），列出动作、目标、发起人、原因、到期与状态；仅 `pending` 行可操作；本人发起的行高亮且按钮禁用（`requested_by = me`）；批准弹窗显示动作与原因后调用 `admin.approvals.approve`（step-up），执行失败保持 `pending` 并显示错误；驳回 `admin.approvals.reject` 原因必填；Auditor 只读；依赖：1.9、1.14、6.1、MVP2 后端 `admin.approvals.*`（后端 change 待建）；验证：Playwright 双账号用例：A 发起封禁 → A 的行禁用 → B 批准 → 行变 `executed` 且租户 `suspended`（AC-TNT-07、AC-TNT-08）；覆盖执行失败、驳回缺原因、Auditor 无按钮
- [ ] 6.4 O2.0 `reviews`、`reviews_detail`：`views/reviews/index.vue`、`views/reviews/detail/[id].vue` 用 shared 组件，端口实现 `admin.reviews.list?stage=platform / get / claim / release / decide` 与 1.10 裁决的模板方法；抽审标签、租户列、他人领取倒计时、`3204` / `3201` / `3901`；方法缺失的左栏区块隐藏；依赖：1.10、2.1、MVP2 后端 `admin.reviews.*`（后端 change 待建）；验证：组件测试覆盖 `stage=platform` 差异，Playwright 覆盖领取 → 通过 → 版本 `approved`（AC-REV-14）与 3204 / 3201
- [ ] 6.5 O2.2 `tenant-applications`：`views/tenant-applications/index.vue` 调 `admin.tenant_applications.list`，批准弹窗选择套餐（默认意向套餐）与可选 `tenant_ref`，调用 `admin.tenant_applications.decide`；驳回 `note` 必填；成功后提示已建 `pending` 租户并已发 Owner 邀请；依赖：1.1、MVP2 后端 `admin.tenant_applications.*`、`admin.plans.list`（后端 change 待建）；验证：Playwright 覆盖批准、驳回缺说明、非 PlatformAdmin 403
- [ ] 6.6 O2.1 `tenants`、`tenants_detail`：列表与状态、开通 `admin.tenants.create`、编辑 `admin.tenants.update`；详情页签按 1.14 的 O-G03 裁决接入（套餐配额、域名、审计、用量）；封禁 / 解封 / tombstone 经 `useHighRiskAction`（原因、名称确认、按 permissions.json 禁用并显示原因）；依赖：1.11、1.14、6.1、MVP2 后端 `admin.tenants.*`（后端 change 待建）；验证：Playwright 覆盖开通后 `pending`、封禁返回 3902 且租户仍 `active`、Finance 看到禁用的封禁按钮
- [ ] 6.7 O2.1 改套餐：`tenants_detail` 的改套餐弹窗按 `hasAuth('admin.tenants.plan.set')` 显示，载荷按 1.14 的 O-G05 裁决；依赖：1.14、MVP2 后端 `admin.tenants.plan.set`（后端 change 待建）；验证：Playwright 以 Finance 改套餐成功，以 Auditor 断言按钮不存在
- [ ] 6.8 O2.3 `plans`：`views/plans/index.vue` 调 `admin.plans.list/get`，新建 / 编辑表单按 1.12 的 O-C12 裁决分组列出配额项（含 `platform_sample_ratio`、`review_mode`），删除需输入套餐名称，在用套餐删除按 1.14 的 O-G23 裁决显示错误；依赖：1.12、1.14、MVP2 后端 `admin.plans.*`（后端 change 待建）；验证：Playwright 覆盖新建、编辑 3901、删除确认与在用拒绝
- [ ] 6.9 O2.4 `developer-orgs`：`views/developer-orgs/index.vue` 调 `admin.developer_orgs.list`，随顶栏租户过滤；行详情抽屉（按 O-G25 裁决用列表数据）；封禁 / 解封经 `useHighRiskAction`；依赖：1.9、1.14、6.1、MVP2 后端 `admin.developer_orgs.*`（后端 change 待建）；验证：Playwright 断言切换租户后请求带 `X-Tenant-Id`，封禁按裁决返回 0 或 3902 时界面正确
- [ ] 6.10 O2.6 `audit`：`views/audit/index.vue` 调 `admin.audit.list`（过滤按 1.14 的 O-G17 裁决），详情只读 JSON，导出 `admin.audit.export` 提示异步；依赖：1.14、MVP2 后端 `admin.audit.*`（后端 change 待建）；验证：Playwright 覆盖 Auditor / Admin / Security 可见、其他角色 403、导出提示
- [ ] 6.11 O2.7 `analytics`：`views/analytics/index.vue` 调 `admin.analytics.query`（参数按 1.13 裁决），随顶栏租户带 `tenant=`，`3600` / `3601`；按 1.13 裁决接入导出；依赖：1.11、1.13、MVP2 后端 `admin.analytics.query`（后端 change 待建）；验证：Playwright 覆盖按租户查询、3601 保留旧数据、角色矩阵
- [ ] 6.12 O2.7 `analytics-ops`、`search-ops`：分析后端读取、切换（`useHighRiskAction`，3902）与补数；索引列表、健康、重建（二次确认、重建中进度）；引擎类型只读按 1.13 的 O-C20 裁决；依赖：1.13、6.1、MVP2 后端 `admin.analytics.backend.*`、`admin.search.indexes.*`（后端 change 待建）；验证：Playwright 覆盖切换返回 3902 后当前后端不变（AC-ANA-05）、重建确认
- [ ] 6.13 O2.8 `domains`：`views/domains/index.vue` 调 `admin.domains.list`，激活 `admin.domains.activate`（载荷按 1.14 的 O-G15 裁决），裁决新增的驳回 / 下线按钮按危险动作处理；依赖：1.14、MVP2 后端 `admin.domains.*`（后端 change 待建）；验证：Playwright 覆盖激活后状态 `active`，跨 app 用例：租户 Owner 添加并验证域名 → 运营激活（AC-SET-03）
- [ ] 6.14 O2.9 `i18n`、`notify-templates`：后端词条可编辑表格（`admin.i18n.messages.list/put/delete`，保存后提示 60 s 内生效）；通知模板列表、编辑（MJML 源码与预览按 1.15 裁决）、删除；依赖：1.15、MVP2 后端 `admin.i18n.*`、`admin.notifications.templates.*`（后端 change 待建）；验证：Playwright 覆盖词条保存、模板保存与删除确认
- [ ] 6.15 O2.10 `system`：健康、worker 租约、outbox 积压与指标；平台设置编辑器按 1.14 的 O-G26 读取方法取初值，写 `admin.system.settings` 带 `expected_revision`、`3901` 冲突；公告编辑器（三语标题与正文、发布时间、过期时间，≤ 50 条）；`kill.*` 开关按 O-G27 裁决（原因 + step-up 或 3902）；依赖：1.3、1.14、6.1、MVP2 后端 `admin.system.*`（后端 change 待建）；验证：Playwright 跨 app 用例：运营发布公告 → 官网公告页显示（缓存到期后）；覆盖 3901
- [ ] 6.17 O2.11 站内信：在 `apps/operations/src/layouts/modules/global-header` 挂载 `GlobalInbox`，端口实现 `admin.inbox.list/mark_read`；依赖：2.2、MVP2 后端 `admin.inbox.*`（后端 change 待建）；验证：Playwright 覆盖未读数、单条跳转、全部已读后未读为 0
- [ ] 6.16 平台管理后台本阶段正文三语词条：`page.ops.{reviews,tenants,tenant_applications,plans,developer_orgs,approvals,audit,analytics,analytics_ops,search_ops,domains,i18n,notify_templates,system}.*`，含审批动作名称 `labels.approval_action.*` 与「requested_by = me」等门控原因；依赖：6.1–6.15；验证：三语 key 集合相等，en-US / ja-JP 截图无中文残留

## 7. 验收与闸口 MVP2-W（第 8–9 周，FE + QA）

- [ ] 7.1 E2E 切到 MVP2 后端测试实例与种子账号（四个面每个角色各一个，PlatformAdmin 与 PlatformSecurity 各两个用于双人审批）；依赖：MVP2 后端 change 全部方法（后端 change 待建）；验证：`web/e2e` 以真实账号登录四个面成功
- [ ] 7.2 主链路一「申请到开通」（design D4）：官网提交申请 → 运营批准（选择套餐）→ 测试邮箱取邀请 → 租户 Owner 接受邀请并登记 TOTP（MVP1 路由）→ 租户 `active` → Owner 登录看到看板；另覆盖驳回分支；依赖：3.1、6.5、`mvp1-web-pages` 的 T1.1；验证：Playwright 多上下文用例全绿（AC-TNT-01、AC-TNT-03、AC-TNT-04）
- [ ] 7.3 主链路二「高危动作与双人审批」：A 封禁租户 → 3902 → 徽标 +1 → A 不能自批 → B 批准 → 租户 `suspended`、租户控制台返回 1301 → B 解封（按 1.9 裁决是否审批）；再覆盖 MVP1 强制下架与本阶段 tombstone 申请的审批；依赖：6.1–6.3、6.6、5.13；验证：Playwright 用例全绿（AC-TNT-07、AC-TNT-08、AC-LST-04）
- [ ] 7.4 主链路三「两级审核」：租户 Owner 把审核模式切到 `tenant_then_platform` → 开发者提审 → 租户审核员通过（抽审命中的测试版本）→ 运营复核员领取并通过 → 版本 `approved` → 开发者发布；依赖：5.7、6.4；验证：Playwright 用例全绿（AC-REV-09、AC-REV-14）
- [ ] 7.5 每个页面任务（3.1–3.4、4.1–4.4、5.1–5.13、6.3–6.15）至少一条主路径，加该页涉及的 §11 状态：loading、empty、error 可重试、403、3901、1005、offline；依赖：第 3–6 组；验证：覆盖矩阵（页面 × 状态）归档，缺项为 0
- [ ] 7.6 角色矩阵参数化 E2E：由 permissions.json 计算 developer 4 个、tenant 5 个、ops 6 个角色的 `buttons[]`，逐页断言菜单可见性、按钮隐藏或禁用、直接访问 URL 返回 403；O-C01–O-C03 的期望以 1.11 裁决后的文件为准；依赖：1.11、第 4–6 组；验证：参数化报告全绿并归档
- [ ] 7.7 CI `check-route-methods` 与 `check-menu-seed` 通过：本阶段新增的每个 `dev.*` / `tenant.*` / `admin.*` 写方法都有页面入口（`tenant.tombstone.request` 按 1.7 处理，O-G04 为 MVP1 已登记的例外），新路由 key 与三个控制台的菜单种子一致；依赖：1.7、第 4–6 组；验证：CI 作业日志全绿
- [ ] 7.8 三语完整性：四个 app 的 `page.*`、`labels.*`、`error.*` 在 zh-CN / en-US / ja-JP 中 key 集合相等，页面正文无硬编码中文；依赖：3.5、4.5、5.14、6.16；验证：key 比对脚本与 ESLint 全绿，三语截图抽查记录归档
- [ ] 7.9 Owl 品牌检查：四个 app 构建产物与页面可见文本中对外名称均为 Owl，不出现把 `MP` 当作产品名的文案（技术标识 `mp-`、`mp_`、`@mp/` 除外）；依赖：第 3–6 组；验证：构建产物字符串扫描与 Playwright 标题断言通过
- [ ] 7.10 `@axe-core/playwright` 对本阶段新增的每个路由零 serious / critical；依赖：第 3–6 组；验证：a11y 报告归档
- [ ] 7.11 **MVP2-W 闸口检查（第 9 周）**：7.2–7.10 全部通过，§5.2 缺口全部关闭（1.1–1.15 评审记录），本 change 的 specs 已按裁决复核（1.17）；依赖：7.1–7.10；验证：MVP2-W 评审记录附 E2E、角色矩阵、CI、三语与品牌报告

## Workflow follow-up

- 闸口通过后按项目评审要求归档本 change（`openspec archive mvp2-web-pages`），归档前确认 `mvp1-web-pages` 已归档，使同一 capability 的需求按 MVP 顺序合入主规格。
