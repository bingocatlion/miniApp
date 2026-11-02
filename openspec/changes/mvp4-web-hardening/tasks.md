# Tasks

## 1. 契约裁决与 SDK 再生成（MVP4 第 1–2 周，FE 主导，契约负责人确认）

- [ ] 1.1 关闭危险动作与发布按钮口径（D-04、O-C08，design D1）：按 consoles §5.2 类别确定三个控制台的危险动作清单与存疑项（暂停宿主、移除成员、发布按钮），修正 consoles §5.2 与 user-stories AC-REL-10；依赖：MVP1 对 D-04 的裁决；验证：consoles §5.2 列出完整方法清单，评审记录附确认人
- [ ] 1.2 关闭第二审批集合（O-C04、O-C05，design D3）：对齐 `permissions.json` `secondApprover`、authn-authz §7、state-machines §8、mp-server §14.6 执行器列表，并在 consoles §8 写 approval `action` → 方法 ID 映射表；依赖：MVP2 对 O-C04 的裁决结果；验证：四份文档动作集合一致，契约测试比对 `secondApprover` 与执行器列表通过
- [ ] 1.3 关闭审批人规则与发起人跟踪（O-C06、O-C07，design D4）：修正 `admin.approvals.approve` / `list` 的角色与 mp-server §14.6、authn-authz §7 措辞；验证：每个 `secondApprover` 角色都在 `admin.approvals.approve` 角色内，每个可发起审批的角色都能调 `admin.approvals.list`
- [ ] 1.4 关闭 `kill.*` 是否双人审批（O-G27，design D5），并确认 O-G26（`platform_settings` 读取方法）已在 MVP2 补入 catalog；验证：authn-authz §7 与 SM §8 写明 `kill.*` 的结论，catalog 存在读取方法
- [ ] 1.5 关闭合规页（W-17，design D6）：consoles §6.4 增加 `legal_privacy`、`legal_terms` 路由，确定正文来源与 `consent_version` 是否进入 `public.tenant_applications.create` 载荷；验证：consoles §6.4 与 catalog（如需）已更新，官网 README §4 第 17 条标注已关闭
- [ ] 1.6 核对 step-up 相关前置裁决：T-31（租户 step-up 清单，MVP2）、O-G12 / T-46（TOTP 错码，MVP1）已关闭；在 `permissions.json` 增加 `danger`、`stepUp` 标记（design D1、D2，待确认）；验证：`permissions.json` schema 校验通过，`stepUp` 集合与 authn-authz §7 逐项相等
- [ ] 1.7 页面性能预算写入 consoles §13（design D9，待确认数值）；验证：consoles §13 含首屏 JS、LCP 与路由 chunk 预算
- [ ] 1.8 依赖 f1 生成器重新生成 `perm-codes.ts`（导出 `DANGER_CODES`、`STEP_UP_CODES`）、`generated/*` 与 console-sdk；验证：`gen-sdk.mjs --check` 通过，`pnpm -r typecheck` 通过
- [ ] 1.9 记录 MVP4 后端依赖：MVP4 后端 step-up 全清单执行、租户级限流与 `RateLimit-*` 响应头、第二审批执行器对齐（后端 change 待建）；MVP2 后端 `admin.approvals.*`、`admin.system.settings` 读写、`tenant.domains.*`、`admin.domains.activate`、`public.tenant_branding.get`（后端 change 待建）；验证：依赖逐项列入 proposal Impact，第 1 阶段评审记录确认后端 change 编号或“待建”状态

## 2. 共享加固组件与 CI 检查（MVP4 第 2–3 周，FE）

- [ ] 2.1 `GatedButton` 改为读取 `DANGER_CODES` 决定禁用或隐藏，禁用时输出 `title` 与 `aria-describedby` 原因；文件：`web/packages/shared/src/components/gated-button.vue`；验证：vitest 覆盖危险码禁用、非危险码隐藏、读屏原因文本
- [ ] 2.2 `StepUpDialog` 与 `useMutation` 的 `1104` 处理：`auth.mfa.verify{challenge_id, totp}` 后以原 `request_id` 重放，取消不重放；验证：vitest 断言重放请求的 `request_id` 与首次相同，取消时请求数不变
- [ ] 2.3 `RateLimitAlert` 倒计时（`Retry-After` 优先，缺省 `RateLimit-Reset`）与触发按钮禁用联动，`useMutation` 暴露 `rateLimitedUntil`；验证：vitest 假时钟断言到期前按钮禁用、到期后恢复
- [ ] 2.4 `OfflineBanner` 与全局 `useOnline()`：离线时所有 `GatedButton` 与表单提交按钮禁用；验证：组件测试模拟 `offline` / `online` 事件
- [ ] 2.5 CI 脚本 `web/scripts/check-danger-gates.mjs`（危险码不得用 `v-if` 门控）与 `check-stepup-coverage.mjs`（`STEP_UP_CODES` 每个码都有页面入口且经 `useMutation` 调用），先报告模式后阻断；验证：故意用 `v-if` 门控 `dev.apps.delete` 的分支 CI 失败
- [ ] 2.6 i18n：`perm.*` 门控原因、`page.common.step_up.*`、`page.common.rate_limited.*`、`page.common.offline.*` 三语词条；验证：契约测试三语 key 集合相等

## 3. 官网（MVP4 第 3–4 周，FE）

- [ ] 3.1 H4.3 隐私政策页：`web/apps/website/src/views/legal/privacy/index.vue`，正文 `src/content/legal/<locale>/privacy.md`，页脚链接；依赖：任务 1.5；验证：Playwright 从首页页脚进入、三语切换、无鉴权接口请求
- [ ] 3.2 H4.3 服务条款页：`views/legal/terms/index.vue`，同上；验证：Playwright 同上
- [ ] 3.3 H4.3 申请表单同意勾选：`views/apply/index.vue` 增加勾选项与两处新标签页链接，未勾选阻止提交并聚焦；按任务 1.5 结论提交 `consent_version`；验证：Playwright 断言未勾选时无 `public.tenant_applications.create` 请求、勾选后请求体符合裁决
- [ ] 3.4 H4.1 官网写操作与列表加固：`apply` 的 `1005` 倒计时与离线横幅、`announcements` 的 `1005` 可重试与离线保留数据；验证：Playwright 对 mock 注入 `1005`（`Retry-After: 42`）与离线
- [ ] 3.5 i18n：合规页正文三语（法务文本到位前用占位并标记）、同意勾选与错误提示词条；验证：三语 key 集合相等，页面无中文硬编码（lint 规则）
- [ ] 3.6 官网响应式与 a11y：375 px 无横向滚动、H5 360 px、全部路由 axe 零 serious / critical；验证：Playwright 报告归档

## 4. 开发者后台（MVP4 第 3–5 周，FE）

- [ ] 4.1 H4.1 危险动作核对：按 `DANGER_CODES` 逐个检查 `apps_detail`、`orgs_detail`、`apps_detail?tab=files/releases/credentials` 中的按钮改用 `GatedButton`；验证：`check-danger-gates` 阻断模式通过，参数化 Playwright（DeveloperViewer / Editor / Admin / Owner）断言禁用与原因
- [ ] 4.2 H4.1 step-up：`dev.apps.secret.rotate`、`dev.oauth_client.secret.rotate`、`dev.orgs.transfer_ownership` 三个入口走 `StepUpDialog`；验证：Playwright 对 mock 返回 `1104` 后重放成功、取消不重放
- [ ] 4.3 H4.1 限流与离线：全部 `dev.*` 写入口（按 `perm-codes.ts` 列表生成用例）注入 `1005` 与离线；验证：参数化 Playwright 全绿
- [ ] 4.4 a11y 与响应式：consoles §6.1 全部路由 axe，键盘完成发布与上传，767 px 布局；验证：axe 报告零 serious / critical
- [ ] 4.5 体积预算：开发者后台路由 chunk 与首屏 JS 对照 1.7 预算，登录页无 `.wasm`；验证：CI 体积报告通过

## 5. 租户管理后台（MVP4 第 4–6 周，FE）

- [ ] 5.1 H4.1 危险动作核对：`host-apps_detail`、`apps`、`developer-orgs`、`users`、`users_detail`、`review-templates`、`settings`（domains、i18n 页签）、`members` 改用 `GatedButton`；验证：`check-danger-gates` 通过，参数化 Playwright（`buttons[]` fixture）断言禁用与原因
- [ ] 5.2 H4.1 step-up：`tenant.host_apps.keys.*`、`tenant.settings.update`、`tenant.domains.*`、`tenant.members.change_role`，以及 T-31 裁决新增的方法；验证：Playwright 对每个 `STEP_UP_CODES` 中的 `tenant.*` 码断言 `1104` 弹窗与重放
- [ ] 5.3 H4.1 限流与离线：全部 `tenant.*` 写入口，含审核工作台裁决保留 checklist；验证：参数化 Playwright 全绿
- [ ] 5.4 H4.4 自定义域名品牌与登录 E2E：`web/e2e/tenant-domain/` 两个测试域名，品牌先于登录表单渲染、他租户账号 `1100`、未绑定域名 `1300` 页、品牌接口 3 次失败回退；依赖：任务 1.9 的 MVP2 后端方法与 design D7 环境；验证：每日 E2E 全绿
- [ ] 5.5 H4.4 会话隔离 E2E：两个域名分别登录、`document.cookie` 无凭据、跨源未登录、共享域名按 T-51 裁决先选租户；验证：每日 E2E 全绿
- [ ] 5.6 a11y 与响应式：consoles §6.2 全部路由 axe，低对比度品牌自动换字色；验证：axe 报告零 serious / critical
- [ ] 5.7 体积预算：路由 chunk 与首屏 JS 对照 1.7 预算，登录页无 `.wasm`；验证：CI 体积报告通过

## 6. 平台管理后台（MVP4 第 4–7 周，FE）

- [ ] 6.1 H4.1 危险动作核对：`apps`、`tenants`、`tenants_detail`、`developer-orgs`、`oauth_keys`、`users`、`access_*`、`plans`、`i18n`、`notify-templates` 改用 `GatedButton`；验证：`check-danger-gates` 通过，按六个平台角色参数化 Playwright
- [ ] 6.2 H4.1 step-up：全部 `admin.*` 写入口与 `admin.approvals.approve`；验证：按 `STEP_UP_CODES` 参数化 Playwright 断言 `1104` 弹窗与同一 `request_id` 重放
- [ ] 6.3 H4.2 第二审批结果：`secondApprover` 中每个方法的入口返回 `3902` 时显示待审批结果、徽标加一、`useApprovalStore` 按映射表跟踪到 `executed` / `rejected` / `expired`；依赖：任务 1.2；验证：Playwright 对 mock 的三种终态
- [ ] 6.4 H4.2 `approvals` 资格列与禁用规则：允许审批角色列、本人发起禁用、非合格角色禁用、执行失败保持 `pending`；文件：`views/approvals/index.vue`；依赖：任务 1.3；验证：Playwright（Admin / Security / Auditor）断言按钮状态与原因
- [ ] 6.5 H4.2 `kill.*` 紧急开关卡片：`views/system/modules/kill-switches.vue`，四个键、单键 `expected_revision`、确认 + step-up、`3901` 冲突态、按 1.4 结论处理 `3902`；依赖：任务 1.4、MVP2 后端 `admin.system.settings` 读写（后端 change 待建）；验证：Playwright 对 mock 的成功、`3901`、`3902` 用例
- [ ] 6.6 H4.2 限流可视化：顶栏 `RateLimit-Remaining` < 10% 预警（每次跨越只提示一次）、列表与审批轮询间隔加倍、`1005` 倒计时；验证：vitest 假时钟与 Playwright 对 mock 响应头用例
- [ ] 6.7 H4.1 离线：全部 `admin.*` 写入口禁用；验证：参数化 Playwright 全绿
- [ ] 6.8 i18n：审批状态与资格原因、紧急开关名称与影响说明、限流预警三语词条；验证：三语 key 集合相等
- [ ] 6.9 a11y 与体积：consoles §6.3 全部路由 axe、键盘完成审批；不含 `im` 的 ops wasm ≤ 400 KB；验证：axe 报告与 CI 体积报告通过

## 7. 验收与闸口（MVP4 第 7–8 周，FE + QA）

- [ ] 7.1 E2E：每个 H4.x 任务一条主路径，外加各页 §11 状态（loading、empty、error 可重试、403、3901、1005、offline），对真实测试实例运行；依赖：MVP4 后端（后端 change 待建）；验证：`web/e2e` 报告全绿并归档
- [ ] 7.2 角色矩阵参数化 E2E：按 `permissions.json` 为三个控制台每个角色计算 `buttons[]`，验证菜单可见性、危险按钮禁用 / 其余隐藏、直接访问 URL 返回 403；验证：矩阵报告全绿
- [ ] 7.3 J09 复验：`VITE_MP_UI_GATES=N` 构建下每个危险码与 step-up 码由服务端拒绝（`1103` / `1104`）；验证：Playwright 全绿
- [ ] 7.4 `check-route-methods`（O-G04 例外按 MVP1 裁决处理）、`check-menu-seed`（含官网新路由）、`check-danger-gates`、`check-stepup-coverage` 全部阻断模式通过；验证：CI 绿
- [ ] 7.5 三语 key 完整性与页面正文无硬编码中文；验证：契约测试与 lint 通过
- [ ] 7.6 Owl 品牌检查：四个应用构建产物与页面文本中无 `MP` 对外名称（W-15），合规页使用 Owl；验证：字符串扫描脚本通过
- [ ] 7.7 a11y 全路由 axe 与性能预算报告（对照 f8 11.6 基线）；验证：报告归档
- [ ] 7.8 **MVP4-W 闸口**：四个前端写操作加固、第二审批与紧急开关、合规页、自定义域名隔离、a11y 与体积全部通过；验证：MVP4-W 评审记录附 7.1–7.7 报告
