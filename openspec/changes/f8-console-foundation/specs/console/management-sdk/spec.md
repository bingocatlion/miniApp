# Spec Delta

## Purpose

定义 `@mp/console-sdk` 管理面 SDK 的可观察行为：按控制台面分包、wasm 与 TS 回退双引擎、多实例隔离、请求管线（幂等、并发修订、凭据与租户头）、重试类别 R0–R4、单飞刷新、错误类型与 Vue composables，使控制台业务请求逻辑只在 SDK 中实现一份。

## ADDED Requirements

### Requirement: 按面分包
`@mp/console-sdk` MUST 以 `./dev`、`./tenant`、`./ops` 三个入口分别提供开发者、租户、运营管理面，每个 wasm 产物只启用 `management-dev`、`management-tenant`、`management-ops` 之一；`mp_console_dev` 与 `mp_console_tenant` 的产物字符串表 SHALL NOT 含 `/api/v1/admin`，dev 产物不含 `/api/v1/tenant`，tenant 产物不含 `/api/v1/dev`。`admin.*` 方法在 SDK 中归入 `ops` namespace。

#### Scenario: dev 产物不含其他面路径
- **WHEN** CI 对 `mp_console_dev_bg.wasm` 执行字符串扫描
- **THEN** 不出现 `/api/v1/admin` 与 `/api/v1/tenant`

#### Scenario: ops namespace 映射
- **WHEN** 调用 `sdk.management.approvals.list()`（ops 包）
- **THEN** 请求路径以 `/api/v1/admin/` 开头，权限码为 `admin.approvals.list`

### Requirement: 生成方法全覆盖且不可越界
对每个 catalog 方法 ID，SDK MUST 恰好提供一个 TS 方法与一个权限码常量，TS 方法与 wasm 导出同签名；catalog 之外的方法 SHALL NOT 可调用，SDK 不提供任意 URL 调用入口。生成物与 catalog 不一致时 CI 失败。

#### Scenario: 收件箱方法齐全
- **WHEN** 检查生成的 dev、tenant、ops 三面方法表
- **THEN** 每面都含 `inbox.list` 与 `inbox.mark_read`，且方法总数与 catalog 中该面方法 ID 数一致（CS-14）

#### Scenario: 生成物漂移
- **WHEN** 手工修改生成的 `fallback/management.ts`
- **THEN** CI 的 `gen-sdk.mjs --check` 失败（CS-10）

### Requirement: 引擎选择与回退
`engine:'auto'` 时 SDK MUST 优先加载 wasm，加载失败或运行于非浏览器环境时改用 TS 回退实现，`readiness().engine` 为 `'ts'` 并上报一次 `console.sdk.fallback` 事件；`engine:'ts'` 时 SHALL NOT 请求任何 `.wasm` 资源。登录页使用 TS 回退执行 `auth.login`，wasm 在登录后懒加载。

#### Scenario: wasm 加载失败
- **WHEN** wasm 资源返回 404，以 `engine:'auto'` 初始化
- **THEN** 初始化成功，`readiness().engine==='ts'`，`console.sdk.fallback` 事件上报一次

#### Scenario: 登录页不加载 wasm
- **WHEN** 打开控制台登录页并完成登录前的全部交互
- **THEN** 登录成功前无 `.wasm` 请求

### Requirement: 双引擎结果一致
同一请求 fixture 分别在 wasm 引擎（headless Chrome）与 TS 回退（Node）上执行时，响应数据、错误对象、重试次数与请求头 MUST 逐项相等。

#### Scenario: 同 fixture 双跑
- **WHEN** 对 dev、tenant 与 ops 包执行控制台 SDK 面矩阵用例（CS-01、CS-04–CS-09、CS-13）
- **THEN** wasm 与 TS 两引擎的断言结果全部一致（CS-09）

### Requirement: 多实例隔离
SDK 实例 MUST 以 `(surface, baseUrl, tenantId?)` 为键创建，不使用全局单例；同一页面两个实例的 token、baseUrl、刷新中状态 SHALL 互不影响。同一 surface 的 wasm 模块只实例化一次。

#### Scenario: 同页两个环境
- **WHEN** 同一页面以预发与生产两个 baseUrl 各建一个 tenant 实例，预发实例触发刷新
- **THEN** 生产实例的请求仍携带原 token 且不等待预发刷新（CS-05）

### Requirement: 请求组装
每个请求 URL MUST 为 `baseUrl + /api/v1/{dev|tenant|admin} + path`，并携带 `Accept-Language`、`X-SDK-Version`、`traceparent` 与 `Authorization: Bearer <token>`；仅 ops 实例在设置了租户时携带 `X-Tenant-Id`。超时默认 30 秒，上传 10 分钟。

#### Scenario: dev 实例不带租户头
- **WHEN** dev 实例调用任一方法
- **THEN** 请求不含 `X-Tenant-Id` 头

### Requirement: mutation 幂等键
SDK MUST 为每次 mutation（非 GET 的调用，包括 `auth.*` 与 catalog 标为 `idempotent: false` 的方法）生成 UUIDv7 `request_id`，同时写入 `X-Request-Id` 头与 body 的 `request_id`（multipart 为表单字段），该次调用的所有重试复用同一值；超时或网络中断的 mutation 结果视为未知，SHALL NOT 自动重发，由调用方以同一 `request_id` 显式重试。

#### Scenario: 重试复用 request_id
- **WHEN** mutation 首次返回 `1003` 后重试成功
- **THEN** 两次请求的 `X-Request-Id` 相同（CS-07）

#### Scenario: 超时不自动重发
- **WHEN** mutation 请求 30 秒超时
- **THEN** SDK 只发出 1 次请求并抛出超时错误

### Requirement: 并发修订前置校验
对 catalog 标记为 revisioned 的 mutation，调用方 MUST 传入 `expected_revision`（revisioned 的 GET 不校验）；缺省时 SDK SHALL 在本地抛出 `1001`，不发出请求。

#### Scenario: 缺 expected_revision
- **WHEN** 调用 revisioned 方法 `tenant.reviews.decide` 且 body 不含 `expected_revision`
- **THEN** 立即抛出 `code=1001` 的错误，网络请求数为 0

### Requirement: 单飞刷新（R1）
收到 `1101` 时 SDK MUST 发起至多一次 `auth.refresh`，所有并发请求等待同一刷新结果后各重放一次；刷新请求本身失败或返回 401 时 SHALL NOT 递归刷新，而是进入 `reauth_required` 并调用 `onUnauthorized`。

#### Scenario: 20 个并发 1101
- **WHEN** 20 个并发请求同时得到 `1101`
- **THEN** 只发出 1 次 `auth.refresh`，20 个请求各重放 1 次并成功（CS-06）

#### Scenario: 刷新失败
- **WHEN** `auth.refresh` 返回 `1101`
- **THEN** `onUnauthorized` 被调用一次，`readiness().management==='reauth_required'`

### Requirement: 可重试错误退避（R2）
`1003`、`1005`、`3501`、`3601` MUST 只对 GET 或带 `request_id` 的 mutation 重试，退避基数 500 ms、倍数 2、最多 3 次重试（连同首次共 4 次请求）；响应含 `Retry-After` 或 `RateLimit-Reset` 时以其为准，提示等待超过 60 秒时 SHALL 不等待并直接抛出；耗尽后抛出最后一次错误。

#### Scenario: 遵守 Retry-After
- **WHEN** GET 请求返回 `429`、`code=1005`、`Retry-After: 2`
- **THEN** SDK 在约 2 秒后重试，而非 500 ms（CS-12）

### Requirement: 读请求传输失败重试一次
GET 请求因超时（`9002`）或网络中断（`9001`）失败、没有服务端应答时，SDK MUST 在 500 ms 后自动重试 1 次，该次重试不计入 R2 次数；仍失败则抛出最后一次错误。调用方关闭重试（`retry: false`）时 SHALL NOT 重试。mutation 不适用本条（见「mutation 幂等键」）。

#### Scenario: 网络中断后重试成功
- **WHEN** GET 请求第一次网络中断、第二次返回成功
- **THEN** SDK 共发出 2 次请求并返回第二次的结果

#### Scenario: 连续超时
- **WHEN** GET 请求两次都 30 秒超时
- **THEN** SDK 共发出 2 次请求后抛出 `code=9002` 的错误

#### Scenario: 调用方关闭重试
- **WHEN** 以 `retry: false` 发起的 GET 网络中断
- **THEN** SDK 只发出 1 次请求并抛出 `code=9001`

### Requirement: 修订冲突与第二审批（R3、R4）
`3901` MUST 不重试并抛出带 `details.current_revision` 的错误；`3902`（HTTP 202，仅 ops 面）SHALL 解析为 `PendingApproval{kind:'pending_approval', approval_id}` 正常返回而非抛错。

#### Scenario: 第二审批
- **WHEN** ops 方法返回 HTTP 202、`code=3902`、`details.approval_id='apr_1'`
- **THEN** 调用 resolve 为 `{kind:'pending_approval', approval_id:'apr_1'}`（CS-08）

### Requirement: 错误对象
失败 MUST 抛出 `ConsoleSdkError{code, errorKey, requestId?, retryable, retryClass, details?, httpStatus?}`，`code` 为整数；`toUserMessage(e, t)` SHALL 以 `errorKey` 查询词条，不读取后端 `message`。

#### Scenario: 用户文案
- **WHEN** 对 `errorKey='error.permission.denied'` 的错误调用 `toUserMessage`
- **THEN** 返回 `t('error.permission.denied')` 的结果

### Requirement: 限流观测
SDK MUST 记录响应头 `RateLimit-Remaining`；剩余比例低于 10% 时 SHALL 发出 warn 事件，并使 `useList` 的自动轮询间隔加倍，直到比例恢复。

#### Scenario: 余量不足降频
- **WHEN** 一个 `pollMs=15000` 的列表收到 `RateLimit-Remaining` 为上限的 5%
- **THEN** 下一次轮询在 30 秒后发出，并产生一条 warn 事件（CS-12）

### Requirement: Vue composables
SDK MUST 提供 `useSdk`、`useAuth`、`useMenus`、`useAccessCodes`、`useList`、`useMutation`：`useMutation` 在 `permission` 不在按钮码中时直接拒绝且不发请求，`run` 执行期间重复调用复用同一 Promise 与 `request_id`，`3901` 时 `state='conflict'`，`3902` 时 `state='awaiting_approval'` 并每 15 秒轮询 `admin.approvals.list` 按 `approval_id` 匹配；`useList` 在组件卸载时中止进行中的请求。

#### Scenario: 无权限 mutation
- **WHEN** `useMutation(cmd, {permission:'tenant.reviews.decide'})` 在按钮码不含该码时 `run()`
- **THEN** 不发出请求，`run` 返回 `undefined`（CS-11）

#### Scenario: 重复点击
- **WHEN** 同一 `useMutation` 实例在首次 `run` 未完成时再次 `run`
- **THEN** 只发出 1 次请求，两次调用得到同一结果

### Requirement: 基座阶段只含 HTTP 面
基座版的 dev、tenant、ops 包 MUST 只含 HTTP 管理面：启动后无 WebSocket 连接、不创建 IndexedDB IM 库，`realtime` 字段为 `undefined`。

#### Scenario: http-only
- **WHEN** ops 包初始化并完成登录与菜单加载
- **THEN** 无 WSS 连接，`sdk.realtime===undefined`（CS-01）

### Requirement: 体积预算
wasm 产物 gzip 后 MUST 满足 `mp_console_dev` ≤ 380 KB、`mp_console_tenant` ≤ 380 KB、`mp_console_ops` ≤ 400 KB；TS 回退每个入口 gzip ≤ 60 KB；超限时 CI 失败。

#### Scenario: 超出预算
- **WHEN** 某次变更使 `mp_console_tenant` gzip 达到 395 KB
- **THEN** CI 体积步骤失败
