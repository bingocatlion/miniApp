# @mp/console-sdk：控制台 SDK（management 面 + 可选 realtime 面）

> 对应架构文档 W 节、决策 D17（Rust 为主、catalog 生成、TS 回退）、D18（Bearer JWT 首版）、D1（soybean v2.3.0）。fork 来源：`acp/frontend/packages/sdk`（`@vben/sdk`）与 `acp/frontend/packages/api-client`（`@agent-base/api-client`）。双面规则照搬 `acp/docs/agent-base/12-sdk-dual-surface.md`。

## 1. 包布局（fork 后）

```
sdk/console-sdk/                          npm: @mp/console-sdk
├── package.json                          exports: "." | "./dev" | "./tenant" | "./ops" | "./vue" | "./fallback"
├── wasm/                                 由 bindings-wasm 产出：mp_console_{dev,tenant,ops}_bg.wasm + glue
├── src/
│   ├── index.ts                          initConsoleSdk、类型导出
│   ├── loader.ts                         [参: sdk/src/wasm-adapter.ts `initWasm`/`WasmSdk`] 懒加载、多实例注册表
│   ├── instance.ts                       [参: services.impl.ts getSdkInstance/getSdkInstances/setActiveSdkInstance] 按 (surface, baseUrl, tenant) 建实例，去掉全局单例
│   ├── credential.ts                     [参: services.impl.ts setExternalTokenGetter/setExternalAuthRefresher] CredentialProvider
│   ├── errors.ts                         [搬: api-client/src/errors.ts ApiClientError] → ConsoleSdkError（code 改为 number）
│   ├── generated/                        gen-sdk.mjs 产出：types.ts、{dev,tenant,ops}.ts、permissions.ts、error-codes.ts
│   ├── fallback/
│   │   ├── http-client.ts                [搬: services.impl.ts HttpClientService 3348–3570] fetch 实现，401 single-flight
│   │   └── management.ts                 生成：与 wasm 同签名的 TS 实现
│   ├── realtime/                         仅 ops 包：[参: messaging.ts、services.impl.ts PeerMessagingService]
│   ├── vue/composables.ts                [参: sdk/src/composables.ts] useSdk/useAuth/useMenus/useAccessCodes + 新增 useList/useMutation
│   └── auth/flows.ts                     [参: api-client/src/auth-flows.ts] 登录 / MFA / 刷新流程（Bearer 模式）
└── scripts/gen-sdk.mjs                   [参: api-client scripts/gen-api.mjs] 读 docs/contracts/catalog.json
```

删除：`AdminBillingService`（D7）、`AssistantService`、`FederationService`、`PeerMessagingService` 中 Federation/Raw 查询方法、`LegacySecretChat*` 类型、`stub-transport.ts`（保留为测试工具）。

## 2. 初始化与多实例

```ts
export type Surface = 'dev' | 'tenant' | 'ops'
export interface ConsoleSdkOptions {
  surface: Surface
  baseUrl: string                       // https://api.example.com（路径前缀由 surface 决定）
  credential: CredentialProvider
  locale?: string                        // Accept-Language；默认 navigator.language
  tenantId?: string                      // 仅 ops：X-Tenant-Id 默认值
  engine?: 'wasm' | 'ts' | 'auto'        // auto：wasm 加载失败或 SSR 时用 TS 回退
  wasmUrl?: string                       // 指定所选管理面对应版本的 WASM 二进制 URL
  wasmAssetBase?: string                 // 自定义浏览器产物目录，默认使用 SDK 包内 wasm/
  canLoadWasm?: () => boolean             // 宿主可等待 MFA 和授权菜单初始化完成
  realtime?: RealtimeOptions             // 仅 ops 包可传；其他包类型里不存在该字段
  onUnauthorized?: () => void            // 刷新失败（ReauthRequired）
}
export interface CredentialProvider {
  getAccessToken(): string | null
  refresh(): Promise<string | null>     // 调 auth.refresh；由 SDK 单飞
  clear(): void
}
export async function initConsoleSdk<S extends Surface>(o: ConsoleSdkOptions & { surface: S }): Promise<ConsoleSdk<S>>
export interface ConsoleSdk<S extends Surface> {
  readonly surface: S
  readonly engine: 'wasm' | 'ts'
  readonly management: S extends 'dev' ? DevNamespace : S extends 'tenant' ? TenantNamespace : OpsNamespace
  readonly public: PublicNamespace       // public.* 匿名接口
  readonly realtime?: S extends 'ops' ? RealtimeSurface : never
  readiness(): ReadinessSnapshot         // { foundation, management: 'authenticated'|'reauth_required'|'anonymous', realtime? }
  setTenant(tenantId: string | null): void   // 仅 ops
  dispose(): Promise<void>
}
```

- `loader.ts` 在首次符合条件的管理请求上加载所选管理面的 WASM 二进制和 ESM 绑定。相同管理面和产物 URL 共享一个 `WebAssembly.Module` 和一次初始化，每个 SDK 实例单独创建 Rust `ManagementClient`。默认用 SDK 包内产物，控制台产物按管理面部署到 `console-wasm/`。
- 多实例键 `(surface, baseUrl, tenantId?)`；同页两个环境（预发 / 生产）各自 token 与 baseUrl，不串（`P-ENV-ISO`）。来源 `services.impl.ts` 的模块级 `inflightAuthRefreshPromise` 改为实例字段。
- 登录、资料确认和授权菜单初始化使用 TS 管线。控制台在登录及 MFA 完成后的首次管理请求加载 WASM。`engine: 'auto'` 在加载失败时通过 TS 继续请求，并为该实例上报一次 `console.sdk.fallback`。`engine: 'ts'` 不加载 WASM。浏览器内 `engine: 'wasm'` 在首次符合加载条件的请求上用 9012 报告初始化失败。

宿主已有管理面会话时，可以直接发起管理请求。

```ts
const sdk = await initConsoleSdk({
  surface: 'dev',
  baseUrl: window.location.origin,
  wasmAssetBase: '/console-wasm/',
  engine: 'auto',
  credential: consoleSessionProvider,
});
const profile = await sdk.management.auth.userInfo();
const { engine } = sdk.readiness();
```

## 3. 生成器（catalog → Rust → TS）

输入 `docs/contracts/catalog.json`（由 `api/catalog.md` 生成），每条：`{id, http:{method, path}, surface, roles[], idempotent, request_schema, response_schema, paginated, revisioned}`。

**命名规则**

| 层 | 规则 | 例：`tenant.reviews.decide` / `POST /reviews/{id}:decide` |
|---|---|---|
| 方法 ID | catalog 原样；`admin.*` 前缀映射到 `ops` namespace（aud `mp-ops`） | `tenant.reviews.decide` |
| Rust 模块 / fn | `management::<ns>::<resource…>` 下 `pub async fn <verb>`；多段资源用子模块；斜线合并写法（`list/get/update`）展开为多个 fn | `management::tenant::reviews::decide(&self, id: &str, req: TenantReviewsDecideRequest) -> SdkResult<ReviewDto>` |
| Rust DTO | `<Ns><Resource><Verb>Request` / `…Response`，serde snake_case | `TenantReviewsDecideRequest { decision, reason, checklist, expected_revision }` |
| wasm 导出 | `#[wasm_bindgen(js_name = "tenant_reviews_decide")]`，参数 `JsValue`（`serde-wasm-bindgen`），返回 Promise | — |
| TS | `sdk.management.<ns>.<resource>.<verb>(pathArgs…, body?, opts?)`，驼峰化 verb（`force_offline` → `forceOffline`），DTO 字段保持 snake_case（与服务端一致，避免双命名） | `sdk.management.tenant.reviews.decide(id, { decision: 'approve', expected_revision: 7 })` |
| 权限码 | = 方法 ID（catalog 规则） | `PERM.tenant.reviews.decide = 'tenant.reviews.decide'` |
| 共用 `auth.*` | 每个 namespace 下各生成一份，路径带 surface 前缀 | `sdk.management.tenant.auth.login(...)` → `POST /api/v1/tenant/auth/login` |

路径参数按出现顺序成为位置参数，类型 `string`（对外 ref）；query 参数并入 `opts.query` 或分页参数对象；分页方法返回 `Page<T> = { items: T[]; pagination: { page, page_size, total, total_pages, estimated? } }`。

**生成产物与校验**：`gen-sdk.mjs --check` 在 CI 比对生成结果，漂移即失败；每个方法 ID 必须恰好生成一个 Rust fn、一个 TS fn、一个权限码；catalog 中不存在的方法禁止手写（README 权威顺序第 3 条）。

## 4. 请求管线（Rust `management/pipeline.rs`，TS 回退等价实现）

```
call(method, args)
 ├─ 1 组装：URL = baseUrl + /api/v1/{dev|tenant|admin} + path；Accept-Language；X-SDK-Version；traceparent
 ├─ 2 幂等：每个 mutation（非 GET，含 auth.* 与 catalog idempotent=false 的方法）生成 request_id（UUID v7）→ 头 X-Request-Id + body.request_id（multipart 用表单字段）；服务端只为 idempotent=true 的方法保存响应
 ├─ 3 并发：revisioned 的 mutation 要求调用方传 expected_revision（缺省 → 本地 1001，不发请求）；revisioned 的 GET 只返回 revision，不校验
 ├─ 4 凭据：Authorization: Bearer <provider.getAccessToken()>；ops 且 tenantId 存在 → X-Tenant-Id
 ├─ 5 发送：fetch（wasm 内 web-sys fetch；回退 TS fetch），超时 30 s（上传 10 min）
 ├─ 6 解析信封：code==0 → data/pagination；否则 ConsoleSdkError{code,error_key,message,details,request_id}；无信封的网关错误：502/503/504 → 1003，429 → 1005，其余 → 1000
 ├─ 7 重试分类（error-codes.md）
 │    R1 1101：单飞刷新 → 用新 token 重放一次；刷新端点自身 401 不递归 → ReauthRequired → onUnauthorized
 │    R2 1003/1005/3501/3601：仅 GET 或带 request_id 的 mutation；退避 base 500 ms ×2，最多 3 次重试（连同首发共 4 次请求，间隔 0.5 / 1 / 2 s）；Retry-After / RateLimit-Reset 优先；提示的等待超过 60 s 时不等待，直接抛出（页面按 §11 显示 1005 倒计时）
 │    R3 3901：不重试，抛出并带 details.current_revision；useMutation 提示"已被他人修改，请刷新"
 │    R4 3902（HTTP 202，仅 ops 面）：resolve 为 PendingApproval{kind:'pending_approval', approval_id}（不抛错），useMutation 进入 awaiting_approval，每 15 s 轮询 admin.approvals.list 并在客户端按 approval_id 匹配
 │    R0 其余：直接抛
 └─ 8 观测：记录 RateLimit-Remaining；< 10% 时降低列表自动刷新频率并发 warn 事件
```

单飞刷新：

```rust
struct RefreshGate { inflight: Mutex<Option<Shared<BoxFuture<'static, Result<String, SdkError>>>>> }
// 第一个 1101 创建 future，其余 await 同一个；完成后清空。wasm 用 RefCell + futures::Shared。
```

直接调用 Rust WASM 生成方法时，`ManagementPipeline` 按实例保存票据。登录后用 `set_credentials` 安装当前管理面的访问令牌和刷新令牌。HTTP 401 携带 1101 时，同一会话只发送一次对应管理面的 `auth.refresh`，随后各请求用新 Bearer 重放一次。写请求沿用原正文和 `X-Request-Id`。自动刷新请求省略 Cookie 和旧 Bearer，拒绝重定向。刷新失败时清空该会话，已等待的请求收到各自原有的错误。清空令牌或换账号后，旧回执不能更新新会话。

通过 `@mp/console-sdk` 调用时，宿主的 `CredentialProvider` 持有令牌并负责轮换。SDK 的两种传输共用同一套请求策略。TS 负责会话刷新、重试、解析信封和速率事件。WASM 模式把一次请求分派给 Rust `ManagementPipeline`，按编译进产物的 catalog 方法和参数构造地址，通过 `web-sys` 发送并返回浏览器 `Response`。这条路径保留查询参数、请求 ID、取消信号和 multipart 正文。登录后的引擎切换沿用同一刷新门闩和账号会话。

每次交换记录实际发送的 Bearer 和当时最近一次已完成的刷新。迟到的 `1101` 使用其发出后已完成的同会话刷新结果，刷新成功时只用仍有效的轮换后令牌重放一次，刷新失败时保留原错误。切换到另一个会话后，旧响应不会触发新会话的刷新。

```rust
use mp_contract::{Empty, Surface};
use mp_sdk_core::management::{generated::dev, ManagementPipeline, PipelineConfig};

let pipeline = ManagementPipeline::new(PipelineConfig {
    base_url: "https://console.example.com".into(),
    accept_language: Some("zh-CN".into()),
});
pipeline.set_credentials(Surface::Dev, login.access_token, login.refresh_token)?;
let profile = dev::auth::user_info(&pipeline, Empty {}).await?;
pipeline.set_access_token(None);
```

超时 / 网络中断（9002 / 9001，没有服务端应答）：
- GET 无副作用，自动重试 **1 次**（间隔 500 ms，不占 R2 次数），仍失败则抛出（用户决定 2026-11-02）。
- mutation 结果 unknown，**不**自动重发；错误带 request_id，由用户显式"重试"，服务端返回缓存响应（`X-Idempotent-Replay: true`）。

## 5. 错误类型

```ts
export class ConsoleSdkError extends Error {
  readonly code: number; readonly errorKey: string; readonly requestId?: string
  readonly retryable: boolean; readonly retryClass: 'R0'|'R1'|'R2'|'R3'|'R4'
  readonly details?: Record<string, unknown>; readonly httpStatus?: number
}
export function toUserMessage(e: unknown, t: (key: string, params?: object) => string): string  // 用 error_key 查 i18n，不读 message
export interface PendingApproval { kind: 'pending_approval'; approval_id: string }
export function isPendingApproval(r: unknown): r is PendingApproval   // 生成的 mutation 返回类型为 R | PendingApproval（仅 ops 面含第二审批的方法）
```

## 6. Vue composables

```ts
export function useSdk<S extends Surface>(): {
  sdk: ShallowRef<ConsoleSdk<S> | null>; ready: ComputedRef<boolean>; error: Ref<Error | null>
  init(o: ConsoleSdkOptions & { surface: S }): Promise<ConsoleSdk<S>>
}
export function useAuth(): {
  user: ShallowRef<AuthUserDto | null>; isAuthenticated: ComputedRef<boolean>; mfaChallenge: Ref<string | null>
  login(p: { username: string; password: string; captcha?: string; totp?: string }): Promise<'ok' | 'mfa_required'>
  verifyMfa(code: string): Promise<void>
  logout(): Promise<void>
  refreshUser(): Promise<void>               // auth.user_info
}
export function useMenus(): { menus: ShallowRef<MenuTree[]>; load(): Promise<void> }            // auth.menu → elegant-router 动态路由
export function useAccessCodes(): { codes: ComputedRef<Set<string>>; has(code: string): boolean } // auth.user_info.buttons；v-auth 指令读这里
export function useList<T, Q extends PageQuery>(
  fetcher: (q: Q) => Promise<Page<T>>, initial: Q, o?: { immediate?: boolean; pollMs?: number }
): { items: Ref<T[]>; pagination: Ref<Pagination>; loading: Ref<boolean>; error: Ref<ConsoleSdkError | null>
     query: Q; refresh(): Promise<void>; setPage(p: number, size?: number): Promise<void>; setSort(s: string): Promise<void> }
export function useMutation<A extends unknown[], R>(
  cmd: (...a: A) => Promise<R>, o?: { onSuccess?(r: R): void; invalidates?: Array<{ refresh(): Promise<void> }>; permission?: string }
): { run(...a: A): Promise<R | undefined>; loading: Ref<boolean>; error: Ref<ConsoleSdkError | null>
     state: Ref<'idle' | 'running' | 'success' | 'error' | 'conflict' | 'awaiting_approval'>; approvalId: Ref<string | null> }
```

- `useMutation` 在 `permission` 不在 `useAccessCodes` 中时直接拒绝（不发请求）；`run` 期间同一实例防重入（重复点击复用 promise 与 request_id）。
- soybean 适配（与 `frontend/consoles.md` §3 同一方案）：控制台 app 不再用 `createFlatRequest`；`@mp/console-sdk-adapter` 的 `createMpApi()` 暴露 `api = sdk.management` 与 `flat(call)`（把生成方法包装成 soybean 的 `{data, error}`），`src/service/api/*.ts` 只调用 `flat(() => api.<resource>.<verb>(…))`；登出码处理（1102 静默、1200/1301/1303 弹窗）在 adapter 的 `mapSdkError`，1101 由 SDK R1 处理。不提供任意 URL 的 `http.call`。错误提示统一 `window.$message.error(toUserMessage(e, $t))`。

## 7. TS 回退（HttpClientService）

用于 SSR、Vitest、wasm 加载失败（`engine:'auto'`）。实现与 wasm 同签名（生成器同时生成 `fallback/management.ts`），管线逻辑复刻 §4。**契约测试**：同一 fixture 分别跑 wasm 与 TS，响应、错误、重试次数、请求头逐项相等（`E-FX`）。回退时 `readiness().engine='ts'` 并上报 `console.sdk.fallback` 事件。

## 8. realtime 面（仅 ops）

```ts
interface RealtimeOptions {
  url: string                                     // wss://im.example.com:8081
  credential: CredentialProvider                  // 独立的取证会话 token，不是运营 JWT；签发接口见下文 P7 规则
}
interface RealtimeSurface {
  connect(): Promise<void>; disconnect(): Promise<void>
  state: Ref<'offline' | 'connecting' | 'online' | 'degraded'>
  openReviewWindow(appId: string): Promise<ReviewStream>   // 审核实时窗：只读预览会话
}
```

启用阶段：realtime 面属 P7（feature `im`），P0–P6 的 `mp_console_ops` 构建**不含** `im`，`realtime` 字段为 `undefined`、`VITE_MP_REALTIME=N`。P7 用 catalog §5 的 `admin.realtime.credentials.issue` 签发取证会话（第二审批）。

规则（doc 12 §4–§5）：取证会话经 `admin.approvals` 双人审批后签发、带时限；HTTP 401 不断开 WSS，WSS 断线不影响 HTTP；不跨面降级（WSS 失败不改用 HTTP 轮询消息）；`disconnect()` 只停实时订阅。wasm 构建 `mp_console_ops` 启用 `im` feature；dev / tenant 包不含任何 WSS 代码。

## 9. 构建矩阵

| 产物 | cargo features（mp-sdk-core） | 包含 namespace | 体积门禁（wasm gzip） |
|---|---|---|---|
| `mp_console_dev` | `management-dev,js` | dev + public + auth + inbox | ≤ 380 KB |
| `mp_console_tenant` | `management-tenant,js` | tenant + public + auth + inbox | ≤ 380 KB |
| `mp_console_ops` | `management-ops,js`（P7 起加 `im,client-storage-indexeddb`） | ops + public + auth + inbox（P7 起 + realtime） | ≤ 400 KB（P7 起 ≤ 650 KB） |
| TS 回退 | — | 按入口 `./dev` 等 tree-shake | ≤ 60 KB gzip / 入口 |

不得同时开 `management`（= 三子 feature 之和，只用于 CI 全量编译）。CI 断言：`mp_console_dev.wasm` 与 `mp_console_tenant.wasm` 字符串表不含 `/api/v1/admin`；dev 包不含 `/api/v1/tenant`，反之亦然；宿主 native 产物不含 `management`（mp-sdk-core §13）。

`mp-sdk-wasm` 的 `console-dev`、`console-tenant` 和 `console-ops` 分别编译。`scripts/gen-sdk.mjs --check` 同时校验三份 WASM 绑定及编译进各自管理面的路由表。包里的 `ManagementClient` 新建独立会话，`setCredentials` 安装当前管理面的令牌，`clearCredentials` 清除令牌，ops 包另提供 `setTenant`。公开方法独立调用匿名管线。

```sh
pnpm -F @mp/console-sdk build:wasm
node --test sdk/platforms/web/browser/console-contract.mjs
```

构建命令需要与 Cargo.lock 同版的 `wasm-bindgen`、WASM Rust 目标及 LLVM。每个管理面使用独立的 Cargo 目标目录，构建并检查三套产物后，将 `mp_console_<surface>_bg.wasm`、ESM 和 TypeScript 声明写入 `sdk/console-sdk/wasm/`。发布构建使用 Binaryen `wasm-opt -Oz` 优化，并与服务端使用同一个 `MP_CONTRACT_RELEASE_ID`，默认由发布脚本按当前提交和契约哈希生成。浏览器复验使用本机 Chrome 和回环 HTTP。 [wasm-bindgen 浏览器模块](https://wasm-bindgen.github.io/wasm-bindgen/reference/deployment.html#without-a-bundler)

直接向 `sdk/scripts/build-console-wasm.sh` 传入诊断输出目录时，脚本保留 `dev/`、`tenant/`、`ops/` 子目录布局。浏览器验收可用 `MP_TEST_CONSOLE_WASM_DIR` 指向该目录。

`sdk-wasm` CI 作业使用 Node 22 和固定版本的 Binaryen 133 构建和检查发布产物。检查脚本读取优化后的同一份 WASM，核对各面的路由前缀，并按 gzip level 6 检查 380,000、380,000、400,000 字节预算。检查失败时生成 JSON 和作业摘要，构建在复制产物前退出。CI 将 JSON 保存为 `console-wasm-report-<提交>`。 [Binaryen 133 发布](https://github.com/WebAssembly/binaryen/releases/tag/version_133)

TypeScript 入口由前端 CI 在 `pnpm -F @mp/console-sdk build` 后检查。从仓库根目录运行 `pnpm -F @mp/console-sdk check:size --report "$PWD/output/console-ts-budget.json"` 可本地复验。命令从 `package.json` 的 ESM `exports` 逐项生成压缩后的浏览器 bundle，计入入口引用的内部模块及运行时依赖，并按 gzip level 6 执行每入口 60,000 字节预算。宿主提供的 peer 依赖由宿主打包。CI 将 JSON 保存为 `console-ts-budget-<提交>`，超限时报告仍可下载。 [验收记录](../../handoff/TASK-SNAPSHOT-2026-12-04-f8-console-ts-budget.md)

复验 SDK 包内的发布产物可运行以下命令。检查诊断目录时加 `--grouped`。

```sh
node sdk/scripts/check-console-wasm.mjs --report /tmp/console-wasm-report.json sdk/console-sdk/wasm
node --test sdk/scripts/check-console-wasm.test.mjs
```

构建控制台前运行 `pnpm -F @mp/console-sdk build:wasm` 和 `pnpm --dir web build:console-sdk`。Vite 将对应管理面的 ESM 和 WASM 放入应用 `dist/console-wasm/`。TS-only 构建允许产物目录为空。本地 Chrome 执行 `node web/e2e/contract-version.mjs --wasm` 可验证资源 404 回退、会话隔离和三面的 WASM 请求。

## 10. 测试计划

| 编号 | 内容 | 来源 |
|---|---|---|
| CS-01 | http-only：dev/tenant 包启动后无 WSS 连接、无 IndexedDB IM 库（`E-NET`） | doc 12 §7 |
| CS-02 | realtime-only：ops 包只开 realtime，management 调用返回 `SurfaceDisabled`（9012） | doc 12 §7 |
| CS-03 | combined：ops 包两面同开，`disconnect()` 后 HTTP 继续；HTTP 401 → 刷新失败 → realtime 仍 online | doc 12 §7 |
| CS-04 | audience 交叉：tenant token 调 dev 包 → 1102，无副作用 | `P-MGMT-AUD` |
| CS-05 | 同页两环境实例不串 token / baseUrl | `P-ENV-ISO` |
| CS-06 | 并发 20 个请求遇 1101 → 只 1 次 `auth.refresh` | `P-AUTH-REFRESH` |
| CS-07 | mutation 1003 → 同 request_id 重试；超时 unknown 不自动重发 | error-codes R2 |
| CS-08 | 3901 → `state='conflict'`；3902 → `awaiting_approval` 并轮询 | R3 / R4 |
| CS-09 | wasm 与 TS 回退同 fixture 结果相等 | §7 |
| CS-10 | 生成器漂移检测；catalog 外方法不可调用 | §3 |
| CS-11 | `v-auth` 按钮码 = 方法 ID，无码按钮隐藏，`useMutation.permission` 拦截 | catalog 权限码规则 |
| CS-12 | RateLimit 429 + Retry-After 遵守；列表轮询降频 | api-conventions §5 |
| CS-13 | 登出码：1102 → `onUnauthorized` 静默；1200/1301/1303 抛给 adapter 弹窗；1100 不触发登出 | R23 |
| CS-14 | 每个 `{dev,tenant,admin}.inbox.*` 与 R16 新增方法（upload_sessions、auth_policy、featured、push_credentials、admin users/roles/policies/menus 动作）均有生成 fn | catalog §3–§5、§8b |

`pnpm -F @mp/console-sdk test` 执行 CS-14，逐个调用三面 TS 生成方法并比较 catalog 的方法 ID、路径、HTTP 方法和幂等标记。同时核对 Rust/WASM 生成绑定的函数和分派表，其中每面含公开 catalog 路由。`dd` 工作流的生成物漂移检查和权限码集合检查分别由 `gen-sdk.mjs --check` 与 `product-check.mjs` 执行。 [覆盖测试](../../../sdk/console-sdk/tests/unit/catalog-coverage.test.ts) · [门禁验收](../../handoff/TASK-SNAPSHOT-2026-12-04-f8-console-catalog-ci.md)

本地运行 `node --test web/e2e/console-engine-parity.mjs`，需要先编译 Console SDK 的 TS 与 WASM 产物。测试在同一套回环 HTTP 夹具上对照 Node TS 与 Chrome WASM。三面均检查 HTTP-only、跨面凭据、两环境隔离、20 路并发刷新、幂等重试、未知结果后的显式重试、修订冲突和登出码。运营面额外跟踪第二审批直至执行。夹具复用已有 JSON 响应样本并比较请求头、查询、正文、错误字段和请求次数。对随机请求 ID 和链路 ID 校验格式，并比较它们在各次请求间的相等关系。 [对照用例](../../../web/e2e/console-engine-parity.mjs)

本地真实环境运行 `node --test web/e2e/console-live-engine-matrix.mjs`，需要同时准备 `mp-server`、`mp-migrate`、Chrome 和本地 PostgreSQL 17／Redis Docker 镜像。每组在两个独立的 F3 环境中登录，经实际 API 验证访问令牌轮换、跨面拒绝、实例隔离和退出。回环网关控制 `1101`、`1003` 及响应延迟的时序。真实修订冲突和审批轮询的覆盖状态见矩阵记录。 [真实服务矩阵](../../handoff/TASK-SNAPSHOT-2026-12-04-f8-console-live-engine-matrix.md)

## 11. 决定

- **namespace 命名**：catalog 方法 ID 与路径用 `admin.*` / `/api/v1/admin`，SDK namespace 名为 `ops`（`ManagementClient.ops` → `admin.*`，catalog §5 注）；权限码仍是 `admin.*` 原样。
- **子 feature**：`management-dev/tenant/ops`（R20，`ids-time-config.md` §4），每个 wasm 产物只开一个。
- **Cookie + CSRF transport**：D18 下首版只用 Bearer；`api-client` 的 `createHttpAuthTransport` 保留在 `src/transport/`，不导出、不进构建产物；切换需新决策（1105 已预留）。
- **CS-02**（realtime-only）在 P7 前不执行，阶段验收见 `testing/strategy.md` P7。
