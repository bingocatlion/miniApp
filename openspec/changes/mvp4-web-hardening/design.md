# Design

## Context

动机见 proposal.md，可观察行为见 `specs/console/*/spec.md`。权威设计：`frontend/consoles.md` §5.2（危险动作禁用不隐藏）、§11（状态组件）、§12（可访问性）、§13（构建与测试）；`security/authn-authz.md` §7（step-up 清单与第二审批）；`services/mp-identity.md` §4（step-up 机制：`1104` → `auth.mfa.verify{challenge_id, totp}` → 重放）；`services/mp-server.md` §14.6–§14.7（审批执行器、`platform_settings` 与 `kill.*`）；`sdk/console-sdk.md` §9（体积门禁）。

现状与约束：
- f8 已提供 `GatedButton`、`gateReason`、`useMutation`（防重入、`awaiting_approval`、15 s 审批轮询）、§11 全部状态组件、`RateLimit-Remaining` 预警事件与 `pollMs × 2` 降频（f8 D7）。MVP1–MVP3 各页已接入这些组件，但没有逐方法核对。
- 本 change 不新增业务页面。官网合规页是 W-17 的新路由，路由名需要在 consoles §6.4 落定后才能写菜单与 E2E。
- 第二审批集合与审批人规则（O-C04、O-C06）在前端计划 §5.2 中归 MVP2，计划 §3.4 又把对齐动作放在 H4.2。本 change 第 1 阶段先核对 MVP2 的裁决结果，未关闭的在本阶段关闭。
- 后端：MVP4 后端 change 尚未创建。页面先对 `web/e2e/mock-server` 开发；第 6 周起对真实测试实例验收。

## Goals / Non-Goals

**Goals:**
- 用机器可读的清单（而不是人工逐页检查）驱动“危险动作 / step-up / 第二审批”的参数化 E2E，清单与 `permissions.json` 同源。
- 全部写操作在 `1005`、离线、`1104`、`3902`、`3901` 下的表现一致，并由共享组件实现，页面不自造。

**Non-Goals:**
- 修改后端门禁、限流阈值或审批执行器（MVP4 后端）。
- 推送凭据页签（MVP5）、realtime 抽屉（MVP5）。
- 合规页的法律文本撰写（由法务提供；前端只负责承载与三语渲染）。

## Decisions

### D1. 危险动作与 step-up 由 `permissions.json` 标记驱动（待确认）
在 `permissions.json` 的方法条目上增加 `danger: true` 与 `stepUp: true` 两个标记，由 f1 生成器从 catalog 与 authn-authz §7 清单产出，`perm-codes.ts` 同步导出 `DANGER_CODES`、`STEP_UP_CODES`。`GatedButton` 只对 `DANGER_CODES` 采用禁用不隐藏；CI 脚本 `check-danger-gates.mjs` 扫描 `src/views/**/*.vue`，发现危险码用 `v-if` 门控即失败；E2E 用这两组码生成参数化用例。
- 备选：在前端维护手写清单。否决：与 `permissions.json` 漂移，且后端 step-up 清单无法同源校验。
- 首版危险动作清单（按 consoles §5.2 类别，待第 1 阶段确认）：
  - 开发者：`dev.apps.delete`、`dev.orgs.delete`、`dev.files.delete`、`dev.members.remove`、`dev.releases.rollback`、`dev.apps.secret.rotate`、`dev.oauth_client.secret.rotate`。
  - 租户：`tenant.host_apps.keys.revoke`、`tenant.host_apps.keys.rotate`、`tenant.apps.force_offline`、`tenant.apps.suspend`、`tenant.developer_orgs.suspend`、`tenant.users.ban`、`tenant.users.authorizations.revoke`、`tenant.review_templates.delete`、`tenant.domains.delete`、`tenant.i18n_overrides.delete`、`tenant.members.remove`、`tenant.host_apps.suspend`，以及 MVP5 的 `tenant.host_apps.push_credentials.delete`。
  - 运营：`admin.apps.force_offline`、`admin.apps.suspend`、`admin.tenants.suspend`、`admin.tenants.tombstone`、`admin.developer_orgs.suspend`、`admin.signing_keys.rotate`、`admin.host_apps.keys.revoke`、`admin.users.disable`、`admin.roles.delete`、`admin.policies.delete`、`admin.menus.delete`、`admin.plans.delete`、`admin.i18n.messages.delete`、`admin.notifications.templates.delete`。
  - 存疑项：“暂停宿主”“移除成员”是否算危险动作（租户原型对 TenantHostAdmin 隐藏“暂停”）；“发布”按钮隐藏还是禁用（D-04，MVP1 裁决方向为隐藏并修正 AC-REL-10）。

### D2. step-up 弹窗在适配层统一处理
`useMutation` 收到 `1104` 且带 `challenge_id` 时，由 `packages/shared` 的 `StepUpDialog` 弹出 TOTP，调用 `auth.mfa.verify` 后以原 `request_id` 重放；页面不处理 `1104`。TOTP 错误码（O-G12、T-46，MVP1 裁决）决定弹窗内的错误文案。
- 备选：页面在点击前主动弹 TOTP。否决：前端无法知道服务端 `mp:stepup:{sid}` 是否仍有效，会多问一次；Redis 不可用时服务端失败关闭，前端仍需处理 `1104`。
- 租户面清单以 authn-authz §7 为准；`tenant.auth_policy.update`、`tenant.members.add/remove`、`tenant.tombstone.request` 是否加入取决于 T-31（MVP2）。弹窗由服务端 `1104` 触发，因此清单变化不改前端代码，只改 E2E 参数。

### D3. 第二审批对齐以 `permissions.json` 为前端唯一来源（O-C04、O-C05、O-C08，待确认）
前端不再自行判断哪些动作走 `3902`，一律由服务端返回决定；`approvals` 页的“允许审批角色”列与禁用判定取该动作方法的 `secondApprover`。建议裁决方向：以 SM §8 + authn-authz §7 为准补齐 `secondApprover`（加 `admin.developer_orgs.suspend`、`admin.signing_keys.rotate`（仅 `emergency`）、`admin.analytics.backend.switch`），`admin.tenants.unsuspend` 与 `admin.realtime.credentials.issue` 是否保留由契约负责人决定；同步 `mp-server.md` §14.6 的执行器列表。任何发起人一律双人审批（O-C08，同 MVP1 D-04 组方向）。
- 审批动作与方法的映射需要一张表：approval 的 `action`（`app.force_offline` 等）→ 方法 ID。若 `admin.approvals.list` 返回中没有方法 ID，前端按此表映射，表写进 consoles §8。

### D4. 审批人规则（O-C06、O-C07，待确认）
建议：`secondApprover` 即“允许审批角色”，`admin.approvals.approve` 的角色集合取所有 `secondApprover` 的并集（因此 PlatformOps 发起的动作若规定“同级审批”，需把 PlatformOps 加入 `admin.approvals.approve`），并修正 mp-server §14.6 与 authn-authz §7 的措辞。发起人跟踪自己的审批：给 `admin.approvals.list` 授予所有可能发起审批的角色，但只返回本人发起或本人可审批的行（后端），否则 `useApprovalStore` 无法轮询。

### D5. `kill.*` 紧急开关（O-G27、依赖 O-G26，待确认）
界面放在 `system` 页单独的“紧急开关”卡片，四个键固定（mp-server §14.7 白名单），每个键单独提交（单键 `expected_revision`），不和其他 `platform_settings` 一起保存。是否需要第二审批（O-G27）：建议不需要（紧急场景要求单人可立即止血），但写操作审计与 step-up 照常；若裁决为需要，服务端返回 `3902`，页面已按通用第二审批规格处理，无需改动。初值读取依赖 O-G26（MVP2 补 `platform_settings` 读取方法）。

### D6. 合规页路由与同意记录（W-17，待确认）
建议路由：`legal_privacy`（`/legal/privacy`）、`legal_terms`（`/legal/terms`），常量路由，写入 consoles §6.4。正文以 Markdown 随官网构建（`apps/website/src/content/legal/<locale>/*.md`），每份带 `version` 与 `effective_date` front-matter 并在页面显示。同意记录：建议 `public.tenant_applications.create` 增加 `consent_version` 字段，服务端随申请保存；若裁决为不记录，前端只做提交前拦截。H5 与同意页是否链接到隐私政策另行确认（同意页归 SDK UI Kit，W-09）。

### D7. 自定义域名 E2E 环境
Playwright 用 `--host-resolver-rules` 把两个测试域名（`console.acme.test`、`console.beta.test`）指向本地 Nginx（consoles §13.2 配置 + 自签证书），后端测试实例预置两个租户与已激活域名。隔离断言：两个源各自的 `localStorage` 键前缀 `MP_TNT_`、`document.cookie` 无凭据、跨源打开处于未登录态。跨租户使用他人 token（手工把 A 的 token 带到 B 的源）的服务端行为未定义，列入 Open Questions，不进规格。

### D8. 可访问性与响应式审计
在 f8 11.5 的登录页 / 首页 axe 基础上，按 consoles §6 全部路由生成 axe 用例（每个 app 一个参数化 spec，路由清单读 `src/router/elegant/routes.ts`），动态段用种子数据填充。响应式只断言 consoles §12 的三条：< 768 px 侧栏为抽屉、详情页签为下拉、无页面级横向滚动；官网另加 375 px，账户 H5 360 px。

### D9. 性能预算
consoles §13 只规定 wasm 懒加载与“首屏不阻塞”，数值预算来自 console-sdk §9（wasm 380 / 380 / 400 KB gzip，TS 入口 60 KB）。页面级预算 consoles 未定义，建议以 f8 11.6 的基线为准：首屏 JS（不含 wasm）与 LCP 不得比基线回退超过 10%，单个路由 chunk gzip ≤ 150 KB（待确认后写入 consoles §13）。CI 用 `rollup-plugin-visualizer` 产出体积报告，Playwright 用 `PerformanceObserver` 采 LCP（mock 后端、固定 CPU 节流 4×）。

## Risks / Trade-offs

- [O-C04 / O-C06 在 MVP2 未关闭] → 第 1 阶段任务 1.2、1.3 直接关闭；未关闭前 `approvals` 资格列只读展示，不做禁用判定，并在闸口记录豁免。
- [`danger` / `stepUp` 标记需要 f1 生成器改动] → 生成器未改前，以 `packages/shared/src/hardening-lists.ts` 临时清单运行 E2E，并加契约测试与 `permissions.json` 对比；生成器到位后删除。
- [MVP1–MVP3 页面存在大量自造的禁用 / 隐藏逻辑] → `check-danger-gates.mjs` 先以报告模式运行一周，列出违规点再逐页修复，最后切换为阻断。
- [自定义域名 E2E 依赖 Nginx 与证书] → 只在每日 E2E 与发布前跑，PR 上跑 mock 版本（单源）。
- [法务文本迟到] → 页面先用占位文本上线到测试环境，生产发布以法务文本到位为闸口条件。

## Migration Plan

无数据迁移。按应用逐个启用 `check-danger-gates` 阻断模式；`permissions.json` 新增标记属于向后兼容字段。回滚：各应用切回上一版静态产物；`permissions.json` 标记不影响后端门禁。

## Open Questions

- 用租户 A 的 access token 访问租户 B 的自定义域名时，服务端是否校验 token 中的租户与域名解析出的租户一致（mp-identity §2 只定义了登录时按域名查账号）。不影响前端规格（凭据不跨源），只影响安全测试用例。
- 合规页正文的法务负责人与三语翻译交付时间。
