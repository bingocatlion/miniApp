# Tasks

## 1. 工作区与四个应用骨架（第 1–3 周，FE）

- [x] 1.1 以 soybean `origin/main`（v2.3.0，提交 `d2dfefd`）建 `web/` 工作区：`package.json`、`pnpm-workspace.yaml`（`apps/*`、`packages/*`）、搬迁 `packages/{axios,hooks,materials,color,utils,uno-preset,scripts}`；验证：`pnpm install` 与 `pnpm -r typecheck` 通过
  - 2026-12-03 使用固定提交的源码和 MIT 授权，补齐包级依赖。使用 pnpm 12.10.1 从锁文件全新安装，七包类型检查通过。根工作区以 pnpm 10.22.0 复验 SDK 与契约生成物。 [工作区设计](../../../docs/detailed-design/frontend/workspace.md)
- [x] 1.2 复制 soybean `src/` 为 `apps/developer`，替换 `.env*`（§2 全部键，`VITE_SERVICE_SUCCESS_CODE=0`、登出三组码、`VITE_MP_*`）并补 `vite-env.d.ts`；验证：`pnpm -F developer dev` 打开登录页无报错
  - 2026-12-03 开发者控制台锁文件安装、八包类型检查和生产构建通过。开发服务器与生产预览均通过桌面登录页、移动端从首页跳转登录及 404 的本地 Chrome 验收。匿名页面未发起 API 或外部资源请求，空表单只触发本地校验。 [启动回归](../../../docs/bugfix/BugFix-20261203-developer-shell-bootstrap.md)
- [x] 1.3 同法建立 `apps/tenant`、`apps/operations`（`VITE_STORAGE_PREFIX` 各异）；验证：两个应用 `dev` 均打开登录页
  - 2026-12-03 租户与运营应用使用独立 API 面、存储前缀与回环端口。两应用生产构建、工作区十包类型检查及本地代理路径测试通过。开发服务器和生产预览均通过桌面登录、移动端跳转与 404 验收，切换语言后按本应用前缀持久化，匿名启动不使用其他控制台的会话。 [工作区设计](../../../docs/detailed-design/frontend/workspace.md#租户与运营控制台骨架)
- [x] 1.4 建立 `apps/website`（static 模式、blank 布局、`home/pricing/apply/announcements/account_authorizations/404` 空页面）；验证：`pnpm -F website build` 产物中无 `.wasm`
  - 2026-12-03 官网六个静态入口、未知路径回退和移动端导航在本地开发版与生产预览通过。冻结锁文件安装、工作区类型检查、官网构建均通过，产物和浏览器请求均无 WASM。 [工作区设计](../../../docs/detailed-design/frontend/workspace.md#官网骨架)
- [x] 1.5 建立空包 `packages/{console-sdk-adapter,shared,locales}` 与 `sdk/console-sdk`（`link:` 引用）；接入 `dependency-cruiser` 规则禁止 apps 互相 import；验证：故意跨应用 import 的分支 CI 失败
  - 2026-12-03 三个包入口与 SDK 相对链接已建立，实际 Vite 构建能从适配包解析 SDK 导出。CI 的依赖检查在本地隔离检出中复验，正常源码通过，在租户应用中加入开发者组件引用后以状态码 1 退出。Vue 动态导入、TypeScript 类型与别名、包名导入和共享包反向引用均有回归用例。 [工作区设计](../../../docs/detailed-design/frontend/workspace.md#共享包与依赖方向)
- [ ] 1.6 接入 f1 的前端 CI（build / typecheck / lint / vitest，覆盖率阈值 composables 与 store ≥ 70%）；依赖：f1 任务 2.8（`frontend.yml`）；验证：PR 上前端作业全绿
  - 2026-12-03 完成工作流接线并通过本地构建、类型检查、Lint 和 46 项 Vitest。三个控制台的 store 行覆盖率均为 82.46%，组合函数均为 73.89%。缺覆盖的样例、类型错误和 Lint 错误均被拒绝。GitHub 将 `frontend.yml` 标为 `disabled_manually`，PR 验收待工作流运行记录。 [前端质量门禁快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-frontend-quality.md)
- [x] 1.7 按 `frontend/consoles.md` §6 输出三个控制台的路由 key 清单 `web/apps/<app>/menu-keys.json`（含层级、`i18n_key`、`icon`、`order`、`roles`）交给后端菜单种子；验证：清单 key 与各应用 `src/views` 目录生成的 elegant 路由 key 一致，并在 f3 任务 3.6 的 PR 中被引用
  - 2026-12-04 开发者 19 条、租户 25 条和运营 31 条清单与生成路由、后端种子和 API 目录一致。三面菜单 key 测试 9 项通过。F3 3.6 草稿 PR #3 引用了三份源清单和本机真实浏览器联调记录。 [三端菜单快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-menu-keys.md) · [评审记录](https://github.com/bingocatlion/miniApp/pull/3)
- [x] 1.8 **G1 检查（第 3 周）**：四个应用 `pnpm -r --filter './apps/*' build` 成功且各自可启动；验证：G1 评审记录附构建日志与四个页面截图
  - 2026-12-04 四应用发布构建成功，Chrome 从各自的 `dist` 加载页面，启动检查 4/4 通过。 [G1 评审记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-frontend-g1.md)

## 2. console-sdk TS 回退管线（第 2–5 周，FE）

- [x] 2.1 在 `sdk/console-sdk` 搬迁 `api-client/src/errors.ts` 为 `ConsoleSdkError`（整数 `code`、`retryClass`）与 `toUserMessage`；验证：vitest 断言 `toUserMessage` 只读 `errorKey`（2026-11-02 完成：`src/errors.ts`；`tests/unit/errors.test.ts` 40 例，含 `toUserMessage` 读取 `message` 即抛错的用例）
- [x] 2.2 搬迁 `HttpClientService`（`services.impl.ts` 3348–3570）为 `fallback/http-client.ts`，以方法描述符驱动：URL 组装、`Accept-Language`、`X-SDK-Version`、`traceparent`、Bearer、ops `X-Tenant-Id`、超时 30 s / 上传 10 min；验证：vitest 请求头与 URL 断言通过（2026-11-02 完成：`src/fallback/{http-client,descriptor}.ts`；`tests/unit/http-client.test.ts` 35 例。生成的 `path` 已带 `/api/v1/<surface>`，原样使用；catalog 相对路径补面前缀；其他面路径本地 9012）
- [x] 2.3 实现 mutation `request_id`（UUIDv7，头与 body 双写，重试复用）与 revisioned 缺 `expected_revision` 本地 1001；验证：vitest CS-07 与“网络请求数为 0”用例通过（2026-11-02 完成：`src/fallback/mutation.ts`、`src/ids.ts`；`tests/unit/request-id.test.ts` + `retry.test.ts` CS-07。所有非 GET 都生成 request_id（api-conventions §4），不只是 catalog `idempotent`；生成的 `MethodRef` 尚无 `revisioned`，见进度说明）
- [x] 2.4 实现实例级 `RefreshGate` 单飞刷新与刷新失败 → `onUnauthorized`；验证：vitest CS-06（20 并发 1101 → 1 次 refresh）与刷新失败用例通过（2026-11-02 完成：`src/fallback/refresh-gate.ts`；`tests/unit/refresh.test.ts` 14 例，CS-06 为 20 并发 → 1 次 refresh、41 个请求）
- [x] 2.5 实现 R2 退避（GET 或带 request_id、500 ms ×2、3 次、`Retry-After` / `RateLimit-Reset` 优先）、R3 3901、R4 3902 → `PendingApproval`、超时不自动重发；验证：vitest CS-07、CS-08、CS-12 用假时钟通过（2026-11-02 完成管线部分：`src/fallback/retry.ts`；`tests/unit/retry.test.ts` 31 例，用假时钟。CS-08 的 `useMutation` 状态与轮询属于 7.2，CS-12 的列表降频属于 7.1）
- [x] 2.6 实现 `instance.ts` 多实例注册表（键 `(surface, baseUrl, tenantId?)`）与 `initConsoleSdk`、`readiness()`、`setTenant`、`dispose`；验证：vitest CS-05 通过（2026-11-02 完成：`src/instance.ts`；`tests/unit/instance.test.ts` 21 例含 CS-05。`engine:'auto'` 目前固定回退 ts 并上报一次 `console.sdk.fallback`，`engine:'wasm'` 在 wasm 构建就绪前返回 9012）
- [x] 2.7 实现 `RateLimit-Remaining` 记录与 < 10% warn 事件；验证：vitest 断言事件发出一次（2026-11-02 完成：`src/fallback/rate-limit.ts`；`tests/unit/rate-limit.test.ts` 10 例；事件 `console.sdk.rate_limit_low`，比例回到 ≥ 10% 后再次低于时重新发出）
- [x] 2.8 建立管线 fixture 目录 `sdk/console-sdk/tests/fixtures/`（每个行为一份请求 / 响应序列），供后续 wasm 对比；验证：fixture 运行器在 Node 下全绿（2026-11-02 完成：`tests/fixtures/runner.ts`（格式说明见文件头）+ `cases/*.json` 22 份 + `fixtures.test.ts`，Node 下 23/23 通过；改动三份 fixture 后运行器均报失败，已恢复）

> 第 2 组进度（2026-11-02）：`pnpm -C sdk/console-sdk typecheck` 通过；`pnpm -C sdk/console-sdk test` 9 个文件 205 例全部通过。等待 f1 生成器的事项：(a) 生成的 `MethodRef` 没有 `revisioned` / `upload`，所以经 `sdk.management.*` 调用时本地 1001 预检不会触发（直接用描述符调用会触发）；(b) 尚未生成 `public` namespace，`ConsoleSdk.public` 未提供；(c) 生成的 `fallback/management.ts`（`MpApiError`、只对 `idempotent` 方法加 `X-Request-Id`）没有被 `@mp/console-sdk` 使用，由 `fallback/http-client.ts` 取代，需由生成器决定保留还是删除。

## 3. 接入生成器产物（第 4–6 周，FE）

- [x] 3.1 接入 f1 `gen-sdk.mjs` 产出的 `generated/{types,dev,tenant,ops,permissions,error-codes}.ts` 与 `fallback/management.ts`，导出 `./dev`、`./tenant`、`./ops`、`./fallback`、`./vue` 入口；依赖：f1 任务 4.4（TS 生成物）；验证：`pnpm -F @mp/console-sdk build` 成功，`sdk.management.tenant.reviews.decide` 类型可用
  - 2026-12-04 Node 22 复验可移植发布包的六个入口及独立 Vue 宿主，外部 NodeNext 项目通过租户审核方法的类型检查。各分面 bundle 仅包含该面的生成方法，六入口均通过 gzip 门禁。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-package-entries.md)
- [x] 3.2 生成 `packages/shared/src/perm-codes.ts`、`rules.<methodId>`、`error.*` key 清单；依赖：f1 任务 4.4、4.7（`perm-codes.ts` 与 `permissions.json`）；验证：契约测试 `perm-codes` 与 catalog 方法 ID 集合相等
  - 2026-12-04 表单规则接入单源生成与漂移门禁。契约测试核对 262 个方法的权限码、文案 ID 与表单规则 key，校验错误文案词典及典型输入约束。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-form-rules.md)
- [x] 3.3 依赖 f1 任务 4.9、4.10，CI 加 `gen-sdk.mjs --check`、`v-auth` 码集合外检查与 CS-14 覆盖断言（每面 `inbox.list` / `inbox.mark_read` 及 R16 新增方法均有 fn）；验证：手改生成物的分支 CI 失败（CS-10）
  - 2026-12-04 在本地隔离副本执行 CI 同款命令，手改生成文件、越界权限码、缺失 TS 收件箱方法及缺失 WASM 分派分别被拒绝。三面生成表与 catalog 一致。 [门禁验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-catalog-ci.md)
- [x] 3.4 TS 入口体积门禁（每入口 gzip ≤ 60 KB）；验证：CI 体积报告生成且超限失败
  - 2026-12-04 前端 CI 按 ESM `exports` 检查所有发布入口及其传递依赖，超限返回状态码 1 并归档报告。本地 Node 22 Docker 复验通过。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-ts-budget.md)

## 4. 适配层与请求替换（第 4–6 周，FE）

- [x] 4.1 实现 `packages/console-sdk-adapter/src/request.ts` `createMpApi()` 与 `flat()`（`{data, error, pendingApproval?}`）；验证：vitest 覆盖成功、失败、PendingApproval 三种形状
  - 2026-12-03 使用实际 SDK 和受控传输验证三面路径、Bearer 凭据、同键实例复用、成功响应及运营待审批响应。新检出可从源码构建 SDK，Node 可直接导入两个现有包入口。 [适配层快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-request-adapter.md)
- [x] 4.2 实现 `mapSdkError`：1102 静默登出、1200 / 1301 / 1303 弹窗后登出（`errMsgStack` 去重）、1100 不登出、其他码映射到 §11 状态分类；验证：vitest `mapSdkError` 覆盖错误码词典全部码（CS-13）
  - 2026-12-03 对 75 个非成功契约码验证错误 key 与状态。覆盖并发过期、已注销的内层刷新、弹窗合并、关闭后登出、迟到响应与新会话隔离，保留单次响应的限流等待和请求 ID。实际 UI 接线由 4.3 跟踪。 [适配层快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-request-adapter.md)
- [x] 4.3 三个控制台的 `src/service/request/index.ts` 改为 adapter，`src/service/api/auth.ts`、`route.ts` 改为 `flat(() => api.auth.*)`；`createFlatRequest` 只留给 website；验证：AST 检查 `service/api` 只引用生成方法，三应用 typecheck 通过
  - 2026-12-03 前端 CI 接入 `check:console-api`。现有三面调用通过检查，手写网络请求、其他面的生成方法和未包入 `flat` 的方法被拒绝。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-login.md)
- [x] 4.4 建立 `web/e2e/mock-server`（`auth.*`、`public.tenant_branding.get`、`GET /api/v1/version`，样本按 `api/catalog.md` §2 与 f3 `identity/console-auth` 规格编写，含 1100、1101、1102、1104、MFA 受限会话 1103）；验证：`curl` 各端点返回信封 `code=0`
  - 2026-12-04 本地独立实例以 curl 覆盖全部 12 个认证方法以及品牌、版本，7 项 HTTP 契约和三面 Chrome 登录通过。版本接口按真实契约返回无信封的版本对象。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-mock.md)

## 5. 认证 store、登录、MFA 与退出（第 5–8 周，FE）

- [x] 5.1 改造 `store/modules/auth`：`login({username,password,captcha?,totp?})`、token 映射与 `tokenExpiresAt`、`userInfo` 映射（`user_ref`、`homePath`、`locale`、`orgs`）、登录后切语言；验证：vitest store 用例通过
  - 2026-12-03 三端 store 验证了正式凭据字段、到期时间、用户资料和语言同步。1104 保留挑战 ID，MFA 页面的提交与登记由 5.2、5.3 跟踪。
- [x] 5.2 登录页：去掉 `code-login`、`bind-wechat`，新增 `totp`（1104 携 `challenge_id`）与 developer 的 `register`、`verify-email` 子模块；验证：组件测试覆盖 1104 切换
  - 2026-12-04 三面组件验证 1104 切换及提交原挑战 ID。真实 Chrome 连接本地认证模拟服务，验证开发者注册、字段错误、旧链接兑换及验证后登录。真实邮件链路和找回口令继续由 MVP1 3.1 跟踪。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-developer-registration.md) · [MVP1 任务](../mvp1-web-pages/tasks.md)
- [x] 5.3 登录页 `mfa-enroll` 子模块：`auth.menu` 返回 1103 且 `user_info` 成功时进入，`auth.mfa.enroll` 显示二维码与恢复码，`auth.mfa.verify` 后重载路由；验证：Playwright 对 mock 的受限会话旅程通过
  - 2026-12-03 三端本地 Playwright 验证受限会话登记、二维码与恢复码、确认后菜单重载。后端接收 SDK 公用请求 ID 的合约回归通过。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-mfa.md)
- [x] 5.4 退出：先 `auth.logout`（失败不阻塞）再 `resetStore()`；验证：vitest 断言 logout 失败时本地状态仍被清空
  - 2026-12-03 三端主动退出使用生成的 SDK 方法，服务端请求失败后仍清理本地状态。过期令牌刷新、迟到退出隔离和三个开发代理的转发均已验证。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-logout.md)
- [x] 5.5 实现 `useAuth` composable（`login` / `verifyMfa` / `logout` / `refreshUser`）并让 store 调用它；验证：vitest 覆盖 `'ok' | 'mfa_required'` 两种返回
  - 2026-12-03 三端 store 使用同一认证 composable。用例覆盖密码登录结果、MFA 挑战、资料刷新带来的权限和语言更新以及会话替换后的独立退出。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-use-auth.md)

## 6. 动态菜单与按钮码（第 6–8 周，FE）

- [x] 6.1 实现 `menu-to-elegant.ts`（字段映射、`component` 按层级补 `layout.base$`、`home` 缺省取 `home_path`）与 `getConstantRoutes()`；验证：vitest `menu-to-elegant` 后端菜单 fixture ↔ elegant 路由用例通过
  - 2026-12-03 已覆盖 `auth.menu` 数组、设计中的菜单对象、根首页回退以及三端在权限过滤后保留列表的路由解析。常量路由继续通过本地路由工厂初始化。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-menu-adapter.md)
- [x] 6.2 接入 `routeStore.initAuthRoute()` 的 dynamic 模式与 `useMenus`；验证：Playwright 对 mock 登录后侧栏菜单与 fixture 一致
  - 2026-12-03 本地 Playwright 三端通过生成 SDK 登录、读取已授权菜单并点击对应侧栏项。隐藏详情未显示在侧栏。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-login.md)
- [x] 6.3 编写 `scripts/check-menu-seed.mjs` 比对 `src/router/elegant/routes.ts` 与 `<app>_menu_seeds.json` key 集合并接入 CI；依赖：f3 任务 3.6（菜单种子）；验证：缺种子 key 的分支 CI 失败
  - 2026-12-04 本地执行 `frontend.yml` 的同一门禁命令，三面现有种子校验通过。分别在隔离副本移除 `orgs`、`reviews` 和 `approvals`，命令报告相应缺失 key 并以状态码 1 退出。 [门禁验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-menu-seed-ci.md)
  - 2026-12-03 已接入前端 CI。三端由同一命令检查路由 key、路径、父级和菜单种子的 catalog 方法。隔离副本移除 `reviews` 后，以状态码 1 退出并报告 `missing: reviews`。GitHub 仍手动停用 `frontend.yml`，远程作业验收待运行记录。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f3-console-demo-seed.md)
- [x] 6.4 `hasAuth` / `gateReason`（读 `permissions.json` 的 `methods[code].roles`）、`useAccessCodes`、`v-auth` 指令、危险动作“禁用不隐藏”组件 `GatedButton`；验证：vitest CS-11 与 `gateReason` 文案用例通过
  - 2026-12-03 三端 Vitest 验证轮换密钥按钮可见、禁用并提示角色，以及普通控件按权限隐藏、在 Vue 样式更新后保持隐藏。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-permission-gates.md)
- [x] 6.5 ESLint 规则 `mp/no-literal-perm-code` 与 `VITE_MP_UI_GATES`（N 时 `hasAuth` 恒真；生产构建断言 Y）；验证：lint 对字面量报错；生产构建以 N 运行时 CI 失败
  - 2026-12-03 Vite+ 运行 ESLint 兼容规则，Vue 模板也有同名检查。三端生产构建以 `N` 运行均退出非零，运营测试构建使用 `N` 成功。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-permission-gates.md)

## 7. Vue composables 与共享状态组件（第 6–8 周，FE）

- [x] 7.1 实现 `useSdk`、`useList`（`shallowRef`、`AbortController`、卸载中止、`pollMs` 与限流加倍降频）；验证：vitest 卸载中止与降频用例通过。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-data-composables.md)
- [x] 7.2 实现 `useMutation`（permission 拦截、防重入复用 Promise 与 request_id、`conflict` / `awaiting_approval`、15 s 轮询 `admin.approvals.list` 按 `approval_id` 匹配）；验证：vitest CS-08、CS-11、重复点击用例通过。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-data-composables.md)
- [x] 7.3 在 `packages/shared` 实现 `AsyncBoundary`、`EmptyState`、错误 / 冲突 / 待审批 / 限流 / 离线状态组件（§11）；验证：组件测试覆盖每种状态与 `request_id` 显示。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-async-states.md)

## 8. i18n 与租户覆盖词条（第 7–9 周，FE）

- [x] 8.1 建 `@mp/web-locales`（zh-CN / en-US / ja-JP；`route.*`、`page.*`、`labels.*`、`error.*`、`perm.*`、`sdk.*`），NaiveUI 语言包加 `jaJP`；验证：契约测试三语 key 集合相等、`error.*` 覆盖错误码词典与 9000–9099 段。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-locales.md)
- [x] 8.2 语言优先级（`?lang=` → `userInfo.locale` → 浏览器 → 租户默认 → `zh-CN`）与 `updateGlobalMenusByLocale`；验证：vitest 优先级用例通过。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-locale-priority.md)
- [x] 8.3 tenant 应用登录后按 `i18n_override_etag` 比较并拉取 `tenant.i18n_overrides.list`，只合并 `page.*` / `labels.*`；验证：vitest etag 未变不请求、`error.*` 覆盖被忽略。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-tenant-locale-overrides.md)

## 9. 品牌、运营租户上下文、版本提示与官网（第 8–10 周，FE）

- [x] 9.1 tenant `bootstrapBranding()`：`setupStore` 后、`setupRouter` 前调用 `public.tenant_branding.get`，注入主色（`themeOverrides` 派生）、标题、图标、Logo、可选语言；3 次失败用默认品牌 + 警告条；1300 显示“域名未绑定租户”；对比度 < 4.5:1 自动换文字色；验证：Playwright 对 mock 的自定义品牌、失败、1300 三种情形通过。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-tenant-branding.md)
- [x] 9.2 operations 顶栏租户切换器与 `useOpsTenantStore`（`setTenant`、`resetRouteCache`、`localStg.opsTenant`）；本地 Playwright 验证切换后的 `X-Tenant-Id`、页面缓存清除、刷新保持和无权限时隐藏；本地 PostgreSQL、Redis 验证实际目录和租户头状态校验。[验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-ops-tenant.md)
- [x] 9.3 构建写入 `contract_release_id`，运行时比较 `GET /api/v1/version` 并显示过旧横幅；三端 Playwright 通过，并用生产产物复验本地真实服务端版本。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-contract-version.md)
- [x] 9.4 官网通过 `@sa/axios` 接入 `public.announcements.list`、`public.locales.get`，生产构建合并 VitePress 文档站。Playwright 验证首页无 `.wasm` 请求，生产预览连接本地真实 API 验证语言、公告和文档入口。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-website-public.md)

## 10. 控制台 wasm 构建与双引擎（第 9–12 周，FE，C1 协助）

- [x] 10.1 在 `sdk/bindings-wasm` 增加 `console-dev`、`console-tenant`、`console-ops` 构建（各只启用一个 `management-*` 子 feature），产出 `mp_console_{dev,tenant,ops}_bg.wasm` 到 `sdk/console-sdk/wasm/`；依赖：f6 任务 2.1、2.7、2.10（wasm 目标编译与 `management-*` 子 feature）、f1 任务 4.3（Rust management 生成）；三份发布产物通过路由扫描与本地 Chrome 合同。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-wasm-build.md)
- [x] 10.2 `loader.ts` 按 surface 懒加载 wasm、`WebAssembly.Module` 缓存、`engine:'auto'` 失败回退并上报 `console.sdk.fallback`；登录页不加载 wasm；验证：Playwright 断言登录前无 `.wasm` 请求、404 时回退成功，并观察三面登录后实际发出 WASM 请求。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-wasm-loader.md)
- [x] 10.3 同一管线 fixture 跑 wasm（headless Chrome）与 TS（Node），对 dev / tenant / ops 包执行 CS-01、CS-04–CS-09、CS-13。三面响应、错误、重试次数和契约请求头逐项相等（CS-09）。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-engine-parity.md)
- [x] 10.4 产物字符串扫描（dev / tenant 不含 `/api/v1/admin`，dev 不含 `/api/v1/tenant`，反之亦然）与 wasm gzip 门禁（380 / 380 / 400 KB）接入 CI。使用本地 Node 22 Linux 执行检查，正常与失败路径均生成报告，超限返回状态码 1。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-wasm-ci.md)
- [x] 10.5 三个控制台 `VITE_MP_SDK_WASM=Y` 下对 mock 跑登录、菜单、按钮码旅程。各面的有权与受限账号均通过 Playwright，`readiness().engine==='wasm'` 且浏览器观察到授权读写的 WASM 分派。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-permission-journey.md)

## 11. 对接真实后端与 F 退出（第 11–14 周，FE）

- [x] 11.1 E2E 切换到 f3 的 `mp-server` 测试实例与种子账号（三面各一个 Owner、一个最低角色）；依赖：f3 任务 2.2、2.4、2.7、3.4、3.6（登录、refresh、MFA 受限会话、按钮码与菜单、种子账号）；验证：三个控制台以真实账号登录成功
  - 2026-12-04 在本地 Docker PostgreSQL 17、Redis 与实际 `mp-server` 上，通过 Chrome 验证三面高低权限账号及原租户审核员，共七个账号。四个账号完成首次 MFA，三个账号直接登录，均取得动态菜单与已认证 WASM 会话。租户以示例域名通过回环 HTTPS 访问并加载真实品牌。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-live-login.md)
- [x] 11.2 Playwright 旅程：三控制台登录 → 动态菜单 → 按钮显隐（Owner 与最低角色对比）→ 退出；含 MFA `totp` 与受限会话 `mfa-enroll`；验证：`web/e2e` 旅程全绿
  - 2026-12-04 本地真实浏览器三面 3/3 通过。对比七个种子账号的普通按钮和危险按钮，高权限角色可用，受限角色隐藏或禁用并显示提示。四个 MFA 账号完成首次登记与再次 TOTP 登录，11 次主动退出均清空浏览器凭据，服务端以 1102 拒绝已撤销令牌。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-live-permissions.md)
- [x] 11.3 E-SEC-01 / J09 / J10：`VITE_MP_UI_GATES=N` 构建下服务端返回 1103；token 过期单飞刷新与重放；1102 静默登出、1301 弹窗登出；验证：Playwright 用例全绿
  - 2026-12-03 本机真实 API J09 夹具在 `N` 测试模式下提交受限会话的操作，收到 HTTP 403 与 1103 并显示禁止提示。组合验收仍由本任务跟踪。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f8-console-permission-gates.md)
  - 2026-12-04 租户实际测试构建的四条 Playwright 旅程通过。J09 收到真实 API 的 403、1103；J10 在浏览器控制初始 1101，真实 API 只刷新一次并完成 20 条重放。真实会话撤销与租户暂停分别验证 1102 静默登出和 1301 单弹窗确认后登出。六项服务端契约、三面 TS/WASM 管线对照及三面生产构建门禁均通过。 [组合验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-live-security.md)
- [x] 11.4 控制台 SDK 面矩阵（http-only × {wasm, TS}）对真实测试实例跑 CS-01、CS-04–CS-09、CS-13；验证：矩阵报告全绿并归档
  - 2026-12-04 三面 TS/WASM 的本地真实矩阵 6/6，通过开发者修改、租户审核、运营两人审批和 PostgreSQL 提交次数回查。请求管线对照 3/3，安全旅程 8/8。 [完整矩阵](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-live-engine-matrix.md)
  - 2026-12-04 租户 `tenant.reviews.decide` 已完成真实审核员会话与 PostgreSQL 验收，覆盖同修订并发 3901、成功回执的持久化重放和领取关系变更后的拒绝。 [租户面回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-tenant-review-decision-http.md)
  - 2026-12-04 开发者 `dev.apps.update` 已完成真实 HTTP 和 PostgreSQL 验收。覆盖 CS-08 的 3901，以及同键重放、内容冲突、权限撤销后拒绝重放和事务回滚。双引擎和其余业务面由后端计划 5.1、5.2 验收。 [开发者面回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-dev-app-metadata-http.md)
  - 2026-12-04 真实写入的后端缺口已有独立 OpenSpec 实施计划，包含开发者更新、租户裁决、运营审批及二次认证。 [后端实施计划](../mvp1-console-write-backend/tasks.md)
  - 2026-12-04 三面双引擎的真实 F3 子矩阵 6/6 通过。覆盖 HTTP-only、跨面拒绝、环境隔离、并发刷新与重放，以及真实退出写请求的重试和超时。平台管理员完成 MFA 后，真实 `admin.approvals.list` 返回 HTTP 404、1002，CS-08 的真实修订冲突及审批链路待业务路由接入。首次 CS-13 真实验收覆盖 `1102` 和租户 `1301`。 [矩阵记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-live-engine-matrix.md)
  - G4 补验真实 `1301`、`1303`、`1100` 及账号停用后的 `1200` 登录拒绝。已认证请求的 `1200` 弹窗保留浏览器夹具证据。 [G4 安全覆盖](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-g4.md)
- [x] 11.5 `@axe-core/playwright` 对登录页与首页零 serious / critical；验证：a11y 报告归档
  - 2026-12-04 开发者、租户和运营控制台本地编译版接入真实 F3 会话。桌面及平板上共扫描 12 个页面状态，全部达到零 serious、零 critical。 [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-accessibility.md) · [JSON 报告](../../../docs/handoff/F8-11.5-console-accessibility.json)
- [x] 11.6 记录前端性能基线（首屏、wasm 加载耗时、包体积）到性能基线文档；验证：基线文件已提交
  - 2026-12-04 三面发布构建各测三次，归档登录首屏 FCP、表单可见时间、WASM 下载与实例创建以及原始和 gzip 体积。 [性能基线](../../../docs/detailed-design/frontend/performance-baseline.md) · [验收记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-performance.md)
- [x] 11.7 **G4 检查（第 14 周）**：三个控制台以 `@mp/console-sdk` 登录并拿到动态菜单与按钮码，登出码行为正确（CS-04、CS-06、CS-11、CS-13；单元 `menu-to-elegant`、`mapSdkError`）；验证：G4 评审记录附 E2E 与矩阵报告
  - 2026-12-04 本地真实登录 3/3、安全旅程 8/8、SDK 双引擎真实子矩阵 6/6、双引擎对照夹具 3/3 与前端 Vitest 167 项通过。 [G4 评审记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-04-f8-console-g4.md)
