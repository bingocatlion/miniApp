# Design

## Context

动机见 proposal.md。前端底座的权威设计是 `docs/detailed-design/frontend/consoles.md`（soybean-admin main v2.3.0，D1）与 `docs/detailed-design/sdk/console-sdk.md`（D17 Rust 为主 + TS 回退、D18 Bearer JWT）；登出码规则见 R23，子 feature 见 R20，权限码规则见 `api/catalog.md` 头部与 `product/user-stories.md` 附录 A（`permissions.json`）。

现状与约束：
- soybean `origin/main`（v2.3.0，Vue 3.5.43、NaiveUI 2.45.3、`@elegant-router/vue` 0.3.8、pnpm 12.10.1、node ≥ 20.19）已核对，`src/service/request/{index,shared}.ts`、`src/store/modules/{auth,route}`、`src/hooks/business/auth.ts` 等搬迁源均存在。
- fork 源 `agent-code-platform/frontend/packages/sdk`（`services.impl.ts` 中模块级 `inflightAuthRefreshPromise`、`HttpClientService`、`wasm-adapter.ts`、`composables.ts`）与 `frontend/packages/api-client`（`errors.ts`、`auth-flows.ts`、`scripts/gen-api.mjs`）。
- 上游依赖的到位时间：f1 生成器第 3 周（G1）；f6 wasm 四目标编译第 6 周（G2）、绑定生成第 10 周（G3）；f3 三套控制台认证与 `auth.menu` 在第 4–10 周交付。前 6 周不能依赖 wasm，前 10 周不能依赖真实认证后端。

## Goals / Non-Goals

**Goals:**
- 四个应用骨架、请求层适配、登录 / 退出 / MFA、动态菜单、按钮码、i18n、品牌注入在 F 结束时可用，MVP 期间只新增页面与 `service/api/*` 薄函数。
- `@mp/console-sdk` 的 TS 回退先行可用，wasm 后接入且两引擎同 fixture 结果相等。

**Non-Goals:**
- 任何业务页面（§6 路由树中除登录、首页占位、账号 MFA、403/404/500、iframe 之外的页面）。
- realtime 面（MVP5）；Cookie + CSRF transport（D18 下不导出）。
- 菜单种子与 `auth.menu` 的后端实现（f3）；生成器本身（f1）。

## Decisions

### D1. TS 回退先行，wasm 第 9 周后接入
第 1–3 周手写管线骨架（`fallback/http-client.ts`，由 `HttpClientService` 3348–3570 行搬迁），用“方法描述符”（`{id, method, path, revisioned, idempotent}`）驱动，不手写任何业务方法；第 4 周起接入 f1 生成的 `generated/*` 与 `fallback/management.ts`。第 9–12 周在 `sdk/bindings-wasm` 增加 `console-dev/tenant/ops` 构建，`engine:'auto'` 才真正走 wasm。
- 备选：等 wasm 就绪再做 SDK。否决：前端会被阻塞到第 10 周，G1 与登录联调都无法进行。
- 管线行为（R0–R4、单飞、request_id、expected_revision）以 TS 实现为第一份参考实现，Rust `management/pipeline.rs`（f6 / C1 协助）以同一 fixture 对齐（CS-09）。

### D2. SDK 包放在 `sdk/console-sdk`，web 工作区以 `link:` 引用
遵循 `console-sdk.md` §1 的布局；`web/pnpm-workspace.yaml` 只含 `apps/*`、`packages/*`，`packages/console-sdk-adapter` 以 `"@mp/console-sdk": "link:../../../sdk/console-sdk"` 依赖。
- 备选：把 SDK 挪进 `web/packages`。否决：与 DD 布局和发布坐标不一致，且 wasm 产物由 `sdk/bindings-wasm` 构建，放 sdk 树内更自然。
- 注意：f1 任务 4.4 当前把 TS 生成物输出到 `web/packages/console-sdk/src/generated/`，与 `console-sdk.md` §1 不一致；f8 按 DD 路径实现，需 f1 把输出目录改为 `sdk/console-sdk/src/generated/`（`perm-codes.ts` 仍在 `web/packages/shared`），并同时产出 `fallback/management.ts`。

### D3. 实例注册表替代全局单例
`instance.ts` 以 `(surface, baseUrl, tenantId?)` 为键；`RefreshGate` 是实例字段（替代模块级 `inflightAuthRefreshPromise`）；wasm `WebAssembly.Module` 按 surface 缓存。满足 `P-ENV-ISO`（CS-05）。

### D4. 适配层保留 soybean 调用形状
`createFlatRequest` 不再用于控制台；`@mp/console-sdk-adapter` 的 `createMpApi()` 返回 `{sdk, api, flat}`，`flat()` 输出 `{data, error, pendingApproval?}`，`mapSdkError` 按 `VITE_SERVICE_*_CODES` 三组码决定登出行为，沿用 soybean `errMsgStack` 去重。`createFlatRequest` 只保留给 website。`service/api/*` 的 AST 检查保证只引用生成方法。

### D5. 菜单适配器放在 adapter 而非 SDK
`menu-to-elegant.ts` 在 `packages/console-sdk-adapter`，SDK 不依赖 elegant-router。`getConstantRoutes()` 直接返回本地 `createStaticRoutes().constantRoutes`。

### D6. MFA 受限会话走登录页内流程
f3 规定未启用 TOTP 的强制 MFA 账号获得 `mfa=false` 受限会话，只能调用 `auth.mfa.*`、`auth.user_info`、`auth.logout`，`auth.menu` 返回 1103。`frontend/consoles.md` 的 `account` 页是动态路由，受限会话拿不到菜单进不去。决定：登录页增加 `mfa-enroll` 子模块（与 `totp` 并列，常量路由内），登录后若 `auth.menu` 返回 1103 且 `auth.user_info` 成功则切到该子模块，完成 `auth.mfa.enroll` → `auth.mfa.verify` 后重新 `initAuthRoute()`。
- 备选：把 `account` 改为常量路由。否决：改变 §6 路由表与菜单种子 key 集合。
- 该子模块只是登录页 `:module` 的新取值，不改路由 key，`check-menu-seed` 不受影响。

### D7. 限流降频取“间隔加倍”
DD 只说“< 10% 时降低列表自动刷新频率”。实现取 `pollMs × 2`，恢复到 ≥ 10% 后还原；只影响 `useList` 的 `pollMs`，不影响手动刷新。

### D8. 认证后端未就绪前用 mock 服务
第 2–10 周用 `web/e2e/mock-server`（基于 catalog fixture 的最小 HTTP 服务：`auth.login/refresh/logout/user_info/menu/mfa.*`、`public.tenant_branding.get`、`GET /api/v1/version`）开发与跑 Playwright；第 11 周起切到 f3 的 `mp-server` 测试实例 + 种子账号。mock 的响应样本来自 f3 契约测试 fixture，避免两份漂移。

### D9. i18n 与权限码常量由生成器产出
`packages/shared/src/perm-codes.ts`、`rules.<methodId>`、`error.*` 词条 key 列表均由 f1 的 `gen-sdk.mjs` 产出；`@mp/web-locales` 只维护译文。契约测试：三语 key 集合相等、`error.*` 覆盖错误码词典与 9000–9099 段、`perm-codes.ts` 与 catalog 方法 ID 集合相等。

### D10. 品牌注入顺序与容错
`main.ts` 在 `setupStore` 后、`setupRouter` 前 `await bootstrapBranding()`；超时 3 s × 3 次后用默认品牌并显示警告条。主色对比度校验使用 `@sa/color`，不达标自动换文字色。

## Risks / Trade-offs

- [f1 生成器延期，第 4 周没有生成方法] → 方法描述符骨架可继续开发管线与 composables；登录相关 8 个 `auth.*` 方法的描述符临时手写在测试夹具中（不进产物），生成器到位后删除并由 `--check` 兜底。
- [wasm 体积超 380 / 400 KB] → 第 10 周首测后若超限，先启用 `wasm-opt -Oz` 与 `serde` 精简，仍超限则把超限面暂定 `engine:'ts'` 发布并在 G4 记录豁免，不阻塞控制台登录。
- [两引擎行为偏差] → 每个管线行为先写 fixture，两引擎跑同一份（CS-09）；偏差即阻断。
- [f3 的 `auth.menu` 菜单种子与前端路由 key 不一致] → `check-menu-seed.mjs` 第 4 周起进 CI，种子文件由前端维护 key 列表、后端引用，变更走同一 PR。
- [soybean 上游后续更新] → 固定 `origin/main` 提交 `d2dfefd`，搬迁文件头部注明来源提交；升级另立变更。
- [mock 服务与真实后端偏差] → 第 11 周起 E2E 只对真实测试实例运行，mock 仅保留给单元与组件测试。

## Migration Plan

全新前端，无存量数据迁移。上线顺序：第 3 周四个应用骨架（G1）→ 第 10 周 mock 下全部旅程绿 → 第 11–13 周对接 f3 测试实例 → 第 14 周 G4。部署按 `frontend/consoles.md` §13.2 每个应用一个 Nginx server；回滚为切回上一版静态产物目录，SDK wasm 与应用同包发布，无独立回滚。

## Open Questions

- `@mp/console-sdk` npm 发布到私有 registry 的具体地址与权限：只影响发布配置，F 期间以工作区 `link:` 引用。
