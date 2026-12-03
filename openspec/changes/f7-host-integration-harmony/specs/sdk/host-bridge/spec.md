# Spec Delta

## Purpose

定义小程序经 dimina ext 桥（`wx.extBridge` / `wx.extOnBridge`）调用宿主 mp-sdk 的线上协议：事件命名、版本握手、统一信封、调用方 appId 识别、能力拦截、订阅模型与错误回传，使 Android、iOS、Harmony、Web 四端行为一致且无需修改 dimina。

## ADDED Requirements

### Requirement: 限定事件名
桥上每个事件 MUST 使用限定名 `<Module>.<event>`（如 `MPAuth.__hello`、`MPFile.upload`），模块名取自 `MPAuth`、`MPFile`、`MPMedia`、`MPStore`、`MPRequest`、`MPUpdate`、`MPIM`、`MPP2P`。四端宿主 SHALL 以同一份由 `sdk/tests/bridge-fixtures` 生成的限定事件名清单注册与路由。

#### Scenario: 限定名命中路由
- **WHEN** 小程序调用 `wx.extBridge({module:'MPAuth', event:'MPAuth.__hello', data:{__mp:{…}}})`
- **THEN** 宿主将调用路由到 `MPAuth` 模块的 `__hello` 处理，成功结果的 `errMsg` 为 `"MPAuth.__hello:ok"`

#### Scenario: 短名不被识别
- **WHEN** 小程序以短名 `event:'__hello'` 调用 `MPAuth` 模块
- **THEN** 调用失败，`errCode=9013`，`error_key="sdk.bridge_event_unknown"`

### Requirement: 握手与桥版本协商
每个已注册模块 MUST 响应 `<Module>.__hello`，成功体包含 `bridge_version`（当前 1）、`min_bridge_version`、`sdk_version`、`contract_release_id`、`modules[]`、`capabilities[]`、`platform`。JS 壳 `__mp.v` 低于宿主 `min_bridge_version` 时所有调用 SHALL 失败 `9014`；高于宿主 `bridge_version` 时调用宿主不存在的事件 SHALL 失败 `9013`。

#### Scenario: 握手返回宿主信息
- **WHEN** Android 宿主（已编译 file、store、request）收到 `MPAuth.__hello`，`__mp.v=1`
- **THEN** 成功体 `bridge_version=1`、`platform="android"`，`modules` 含 `MPAuth`、`MPFile`、`MPStore`、`MPRequest`、`MPUpdate`，不含未编译模块

#### Scenario: JS 壳过旧
- **WHEN** 宿主 `min_bridge_version=2`，JS 壳以 `__mp.v=1` 调用任意事件
- **THEN** 调用失败，`errCode=9014`，`error_key="sdk.bridge_too_old"`

### Requirement: 统一请求信封
每次桥调用的 `data` MUST 含 `__mp:{v, appId, ticket, rid}`，其中 `ticket` 为启动票据 `mplt_…`、`rid` 为 UUIDv7；事件参数与成功结果的键 MUST 为 snake_case。缺少 `__mp` 或 `__mp.ticket` 的调用（含 `<Module>.__hello`）SHALL 失败 `1302`，`details.reason="ticket_mismatch"`。

#### Scenario: 缺票据被拒
- **WHEN** 小程序调用 `MPUpdate.getLaunchInfo`，`data.__mp` 不含 `ticket`
- **THEN** 调用失败，`errCode=1302`，`details.reason="ticket_mismatch"`

#### Scenario: 握手同样校验票据
- **WHEN** 小程序以不存在的票据调用 `MPAuth.__hello`
- **THEN** 调用失败 `1302`

### Requirement: 失败体格式
桥调用失败 MUST 经 `callback.onFail` 返回 `{errCode, errMsg, code, error_key, request_id, retryable, details?}`：`errCode` 与 `code` 同值且取自错误码词典或 SDK 9000–9099 段；`errMsg` 格式为 `"<Module>.<event>:fail <英文短语>"`，不得包含用户输入、token 或文件路径；无服务端交互时 `request_id` 等于 `__mp.rid`；用户取消时 `errCode=9003`、`errMsg` 以 `:fail cancel` 结尾。

#### Scenario: 本地失败带 rid
- **WHEN** 调用 `MPFile.upload`（`__mp.rid="0193f…"`）在本地被能力拦截
- **THEN** 失败体 `errCode=3004`、`code=3004`、`error_key="error.miniapp.capability"`、`request_id="0193f…"`、`retryable=false`、`errMsg="MPFile.upload:fail capability not declared: file"`

#### Scenario: 四端字段集一致
- **WHEN** Android、iOS、Harmony、Web 与 desktop 对 `sdk/tests/bridge-fixtures` 中同一失败样本执行调用
- **THEN** 五端失败体字段集与值逐项相等（BR-01）

### Requirement: 启动票据决定调用方 appId
原生桥 MUST 以 `__mp.ticket` 在本地票据表反查 appId；票据不存在、已过期、或其绑定的 appId 不等于 `__mp.appId` 时 SHALL 拒绝调用，返回 `1302 TenantAccessDenied`、`details.reason="ticket_mismatch"`，并写一条安全日志（不含票据明文）。

#### Scenario: 伪造他人 appId
- **WHEN** 小程序 A 持自己的票据，在 `__mp.appId` 中填写小程序 B 的 appId 调用 `MPUpdate.getLaunchInfo`
- **THEN** 调用失败 `1302`，`details.reason="ticket_mismatch"`，宿主安全日志新增一条记录

#### Scenario: 过期票据
- **WHEN** 小程序使用 `ticket_expires_at` 已过的票据调用任意非握手事件
- **THEN** 调用失败 `1302`

### Requirement: 平台 appId 交叉校验
在能取得 dimina 侧 appId 的平台上，原生桥 MUST 将其与票据绑定的 appId 比对，不一致时按票据不符处理（1302）：Android 经 `MiniApp.registerApi(BaseApiHandler)` 注册的限定事件取 `handleAction` 的 `appId`；Harmony 取注册闭包中的 `app.appConfig.appId`；Web 取 `container.registerApi` 处理器的 `this.appId`。iOS 只依据票据。

#### Scenario: Android 交叉校验不一致
- **WHEN** Android 上 `handleAction` 收到的 `appId` 为 B，而 `__mp.ticket` 绑定 A 且 `__mp.appId` 为 A
- **THEN** 调用失败 `1302`（BR-02、BD-03）

#### Scenario: iOS 仅票据
- **WHEN** iOS 宿主收到票据与 `__mp.appId` 一致的调用
- **THEN** 调用被受理，不要求额外 appId 来源

### Requirement: 能力拦截
能力型事件（`MPFile` 需 `file`、`MPMedia` 需 `media`、`MPStore` 需 `store`、`MPRequest` 需 `request`、`MPIM` 需 `im`、`MPP2P` 需 `p2p`）MUST 在原生桥按本次启动 `dist.launch.check` 返回并按票据缓存的 `capabilities[]` 校验，未获批 SHALL 返回 `3004`、`details.capability`；宿主未编译对应 feature 时 SHALL 返回 `9012 SurfaceDisabled` 而非 3004。

#### Scenario: 未获批能力
- **WHEN** 本次启动 `capabilities=["store"]`，小程序调用 `MPFile.upload`
- **THEN** 调用失败 `3004`，`details.capability="file"`（BR-04）

#### Scenario: 宿主未编译 im
- **WHEN** 宿主未启用 feature `im`，小程序调用 `MPIM.open`
- **THEN** 调用失败 `9012`，`error_key="sdk.surface_disabled"`（BR-04）

### Requirement: 模块按编译 feature 注册
宿主 MUST 只为已编译的模块调用 dimina 的 ext 注册：`MPAuth`、`MPUpdate` 恒注册；`MPFile`、`MPMedia`、`MPStore`、`MPRequest` 随核心 feature；`MPIM` 仅在 `im` 开启时；`MPP2P` 仅在 `p2p` 开启的原生宿主注册，Web 宿主 SHALL NOT 注册 `MPP2P`。

#### Scenario: Web 不注册 P2P
- **WHEN** Web 宿主完成 ext 模块注册
- **THEN** 已注册模块集合不含 `MPP2P`，`MPAuth.__hello` 的 `modules` 也不含 `MPP2P`

### Requirement: 基座阶段未实现事件
基座版宿主对已列入桥事件目录但业务尚未交付的事件（如 `MPFile.upload`、`MPAuth.authorize`），在通过票据与能力校验后 MUST 返回 `9012`，`details.reason="not_implemented"`；`<Module>.__hello`、`<Module>.watch`、`<Module>.unwatch` 与 `MPUpdate.getLaunchInfo` MUST 完整可用。

#### Scenario: 未交付事件
- **WHEN** 基座版宿主收到票据有效、能力已获批的 `MPStore.get`
- **THEN** 调用失败 `9012`，`details.reason="not_implemented"`

#### Scenario: 启动信息可用
- **WHEN** 小程序以有效票据调用 `MPUpdate.getLaunchInfo`
- **THEN** 成功体含 `version_code`、`version_name`、`scene`、`from_cache`

### Requirement: 两步订阅
订阅 MUST 先经一次性调用 `<Module>.watch`（带票据，错误经 `onFail` 回 JS，成功返回 `{sub}`），再由 `extOnBridge` 的 `onEvent` 只接收事件；取消 MUST 用 `<Module>.unwatch {sub}`。JS 壳 SHALL NOT 调用 `wx.extOffBridge`，每个模块在 JS 侧只保留一条原生订阅并多路分发。DiminaKit v1.8.0 的 iOS 宿主 MUST 使用本次启动时签发的私有 `__mpStream` 作为 `onEvent_<标识>` 的后缀，并在原生校验路由所属的 SDK 实例、启动票据及 appId。`watch`、`unwatch` 和推送包格式适用相同的桥协议。

#### Scenario: watch 失败回 JS
- **WHEN** 小程序以过期票据调用 `MPUpdate.watch`
- **THEN** JS 的 fail 回调收到 `errCode=1302`（BR-10）

#### Scenario: 全部取消不调 extOffBridge
- **WHEN** 同一模块的两个订阅者先后取消
- **THEN** JS 壳只发出 `<Module>.unwatch`，全程 `wx.extOffBridge` 调用次数为 0（BR-03、JS-04）

#### Scenario: iOS 的启动路由过期
- **WHEN** iOS 容器关闭后再次启动，同一模块用旧的 `__mpStream` 注册监听
- **THEN** 该监听收不到事件，新启动对应的私有路由只接收新启动票据名下的事件

### Requirement: 订阅推送格式与背压
原生推送 MUST 为 `{type:'event', sub, seq, payload}`、`{type:'error', sub, code, error_key, errMsg}` 或 `{type:'end', sub}`，`seq` 按 sub 单调递增；推送只投给当前容器票据名下的 sub。每个 sub 队列上限 256 条，进度类事件合并只留最新，溢出时 SHALL 推送 `{type:'error', code:9015, error_key:'sdk.event_overflow'}`。

#### Scenario: 流内错误以事件到达
- **WHEN** 已 watch 的订阅在流内发生错误 3801
- **THEN** JS 收到 `{type:'error', code:3801, …}` 事件，而非 fail 回调（BR-10）

#### Scenario: 队列溢出
- **WHEN** 某 sub 积压超过 256 条不可合并事件
- **THEN** 该 sub 收到 `code=9015` 的 error 事件

### Requirement: 订阅随容器销毁释放
`onEvent` 注册返回的取消回调（Android `Runnable`、iOS / Harmony / Web 闭包）MUST 幂等且可在任意线程调用；被调用后 SDK SHALL 停止该模块对该容器的全部推送并释放其全部 sub。

#### Scenario: 小程序销毁
- **WHEN** 已有 3 个 sub 的小程序被 dimina 销毁
- **THEN** 取消回调被调用，SDK 侧该容器 sub 数为 0；再次调用取消回调无副作用（BR-03）

### Requirement: 载荷与路径约束
单次桥调用 `data` 序列化后 MUST ≤ 512 KB，超限返回 `1001`、`details.reason="payload_too_large"`；文件类参数 MUST 为 `difile://` 虚拟路径（前缀以宿主配置为准），含 `..`、绝对路径或指向其他 appId 目录的路径 SHALL 被拒绝，跨 appId 返回 `1103`。

#### Scenario: 超大载荷
- **WHEN** 小程序以 600 KB 的 `data` 调用任意事件
- **THEN** 调用失败 `1001`，`details.reason="payload_too_large"`（BR-07）

#### Scenario: 路径穿越
- **WHEN** 文件参数为 `difile://usr/../../mp_app_other/a.jpg`
- **THEN** 调用被拒绝，不访问该路径（BR-07）

### Requirement: 处理器不阻塞
四端 ext 处理器 MUST 在调用线程上只做 JSON 解析与票据校验后立即返回，主线程耗时 < 1 ms；网络与 IO 在 SDK runtime 中异步完成，结果回调切回平台主线程（Android 主 Looper、iOS MainActor、Harmony ArkTS 线程、Web 页面主线程）。任何端 SHALL NOT 在处理器内同步等待或使用 `block_on`。

#### Scenario: 主线程耗时
- **WHEN** 性能用例对 1,000 次 `MPAuth.__hello` 采样处理器主线程耗时
- **THEN** p99 < 1 ms（BR-06）

### Requirement: 小程序 JS 壳最小集
`@mp/miniapp-sdk` 的 `mp.ready()` MUST 读取 `wx.getLaunchOptionsSync().query.__mpt` 与 `wx.getAccountInfoSync().miniProgram.appId` 并在有票据时执行 `MPAuth.__hello`；无 `__mpt` 时不发起握手，无 `__mpt` 或握手失败时都不抛错，置 `mp.env.available=false`，此后所有方法 reject `9012`。有票据时每次桥调用 `data.__mp.ticket` MUST 等于启动票据，键名做 camelCase ⇄ snake_case 转换且不改写值内对象键。

#### Scenario: 普通 dimina 启动
- **WHEN** 小程序在未集成 mp-sdk 的 dimina 中执行 `await mp.ready()`
- **THEN** `mp.env.available=false`，随后 `mp.store.get('k')` reject `9012`（JS-03、JS-07）

#### Scenario: 值内对象键不被改写
- **WHEN** 调用 `mp.store.set('k', {fooBar: 1})`
- **THEN** 线上 `data` 中 value 为 `{"fooBar":1}`（JS-02）

### Requirement: wx 兼容层骨架
`import '@mp/miniapp-sdk/wx-compat'` MUST 在 JS 层替换 `wx.login`、`wx.checkSession`、`wx.getUserInfo`、`wx.getUserProfile`、`wx.authorize`、`wx.getSetting`、`wx.openSetting`，同时支持回调与 Promise 两种风格；`mp.env.available=false` 时 SHALL 回退原 `wx` 实现；非平台 scope（如 `scope.camera`）的 `wx.authorize` SHALL 调原实现。

#### Scenario: 无宿主 SDK 回退
- **WHEN** `mp.env.available=false` 时调用 `wx.authorize({scope:'scope.camera'})`
- **THEN** 原 `wx.authorize` 被调用一次，兼容层未发出任何 `MPAuth.*` 桥调用

#### Scenario: 回调风格无未处理拒绝
- **WHEN** 以 `{success, fail}` 回调风格调用 `wx.login` 且底层失败
- **THEN** `fail` 收到 `errMsg` 以 `login:fail` 开头的对象，进程无 unhandled rejection（JS-01）
