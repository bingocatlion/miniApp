# Spec Delta

## Purpose

定义宿主与控制台共用的 Rust SDK 内核 `mp-sdk-core` 的运行时契约：每实例 runtime 与纯异步规则、feature 矩阵、两阶段初始化与就绪向量、按 appId 的命名空间隔离、凭据提供者、错误映射、离线队列，以及 IM / P2P 客户端模块的运行态行为。

## ADDED Requirements

### Requirement: 每个 SDK 实例独占自己的异步运行时
每个 `MpSdk` 实例 SHALL 持有自己的多线程 tokio runtime（工作线程数 `min(4, CPU 核数)`，线程名前缀 `mp-sdk-{instance}`），进程内 MUST NOT 存在全局共享 runtime；宿主经 `MpSdkBuilder::runtime` 注入 `Handle` 时 SDK 只持有该句柄，`shutdown` MUST NOT 关闭宿主的执行器。wasm 构建无 runtime，使用 `spawn_local`。

#### Scenario: 两个实例互不影响
- **WHEN** 同一进程以不同 `host_key` 创建实例 A 与 B，随后对 A 调用 `shutdown`
- **THEN** B 的请求继续成功，A 的线程全部退出，线程名分别带 A、B 的实例标识

#### Scenario: 注入宿主运行时
- **WHEN** 宿主注入自己的 `Handle` 构建实例后调用 `shutdown`
- **THEN** 宿主运行时仍可调度新任务

#### Scenario: shutdown 有界等待
- **WHEN** 存在未完成上传时调用 `shutdown`
- **THEN** 最长 5 秒内返回，未完成的上传任务写回持久队列

### Requirement: SDK 与绑定层禁止同步阻塞等待
`sdk/core/src` 与 `sdk/bindings-*/src` MUST NOT 出现 `block_on`；绑定导出的耗时操作 SHALL 为异步（UniFFI async、Dart 端口回调、wasm Promise）；本地文件与 sqlite 访问 SHALL 经 `spawn_blocking`；上游同步 `ureq` HTTP 路径 MUST 删除。debug 构建中在禁止线程同步等待 MUST 断言失败，release 构建记录并返回 9030 `BindingThreadViolation`。

#### Scenario: 源码扫描零命中
- **WHEN** CI 执行 `grep -R "block_on" sdk/core/src sdk/bindings-*/src`
- **THEN** 零命中，否则该 PR 检查失败

#### Scenario: 依赖树不含同步 HTTP 客户端
- **WHEN** 对 `mp-sdk-core` 默认与 `im,p2p` 组合分别执行 `cargo tree -i ureq`
- **THEN** 均报告未找到该包

#### Scenario: 主线程不被 SDK 阻塞
- **WHEN** Android 示例在主线程连续调用 20 次 `bind_app` 与 Store 读写
- **THEN** 主线程无超过 16 ms 的 SDK 阻塞帧

### Requirement: feature 矩阵与面隔离
`mp-sdk-core` 默认 feature SHALL 为 `file`、`media`、`store`、`updates`、`request`；`management-dev`、`management-tenant`、`management-ops` 互不依赖且只允许在 wasm 构建启用；可选 `im`、`im-group`、`p2p`、`p2p-iroh`、`animation`、`ffmpeg-linked`；`e2ee` 仅预留，启用即编译失败。非 `im` 构建 MUST NOT 链接 `mp-im-protocol`。

#### Scenario: 非 IM 构建不链接协议库
- **WHEN** 以 `aarch64-linux-android`、`--no-default-features --features file,media,store,updates,request` 执行 `cargo tree -i mp-im-protocol`
- **THEN** 报告未找到该包

#### Scenario: native 构建拒绝 management
- **WHEN** CI 检查 native 产物 `cargo tree -e features`
- **THEN** 不含任何 `management*` feature，否则检查失败

#### Scenario: 启用 e2ee 编译失败
- **WHEN** 执行 `cargo check -p mp-sdk-core --features e2ee`
- **THEN** 编译以预留说明的 `compile_error!` 失败

#### Scenario: 配置了未编译的模块
- **WHEN** 未编译 `im` 的构建在 `MpConfig.modules` 中启用 `im`
- **THEN** `build()` 返回 `code=9012`（`SurfaceDisabled`）

### Requirement: animation 只迁移不提供运行态承诺
`animation` feature SHALL 编译通过且上游动画测试全绿，只提供 Lottie(JSON) / APNG 接口；`rlottie` 后端 MUST NOT 编译进任何对外 feature。

#### Scenario: 动画测试
- **WHEN** 执行 `cargo test -p mp-sdk-core --features animation`
- **THEN** 迁移的动画测试全部通过，产物不含 rlottie 符号

### Requirement: Foundation 阶段幂等且不触发身份操作
`MpSdkBuilder::build` SHALL 只装配配置、HTTP、存储工厂与能力表，MUST NOT 发起登录、同步或扫描宿主数据；相同 `(host_key, base_url, storage_root)` 重复构建返回同一实例，不同配置返回 `AlreadyInitialized`。`host_secret` 在派生 `sign_key` 后 MUST 从内存清零。

#### Scenario: 重复构建返回同一实例
- **WHEN** 以相同配置并发调用 `build` 两次
- **THEN** 两次返回同一实例，`readiness().foundation = Ready`，`account = Unbound`

#### Scenario: Foundation 不发起网络身份请求
- **WHEN** `build` 完成而未调用 `bind_app`
- **THEN** 测试服务端未收到任何 `/oauth2/*` 或 `/v1/dist/*` 请求

### Requirement: bind_app 按 appId 建立会话
`bind_app(app_id)` SHALL 完成设备登记（如需）、`oauth.device.challenge` / `oauth.device.session` 并按身份模式绑定用户，返回带该 appId 命名空间的 `AppSession`；同一 appId 并发调用 MUST 单飞；服务端返回 1206 时 `account=Unbound` 并上抛 1206。

#### Scenario: 并发绑定单飞
- **WHEN** 对同一 appId 并发调用 `bind_app` 5 次
- **THEN** 服务端只收到一次 `oauth.device.session`，5 次调用得到同一 `epoch` 的会话

#### Scenario: 设备数超限
- **WHEN** 服务端对 `oauth.device.session` 返回 1206
- **THEN** `bind_app` 以 `code=1206` 失败，`readiness().account = Unbound`

### Requirement: 就绪向量各轴独立报告
`ReadinessVector` SHALL 独立报告 `foundation`、`account`、`connection`、`im`、`p2p`、`store` 与能力集；`foundation=Ready` MUST NOT 被视为已登录；`im=Disabled` 时 IM 调用返回 9012；`account=ReauthRequired` 时只允许 auth 模块调用；任一轴变化 SHALL 推送 `Readiness` 事件。

#### Scenario: IM 未启用
- **WHEN** `im=Disabled` 时调用 `AppSession.im().send`
- **THEN** 返回 `code=9012`

#### Scenario: 需要重新认证
- **WHEN** `account=ReauthRequired` 时调用 Store 写入
- **THEN** 调用被拒绝，`readiness` 订阅者收到 `account` 轴变化事件

### Requirement: 按 appId 的命名空间隔离
每个 appId 的 Store 键（前缀 `appkv::v1::{app_id}::`）、文件目录（`{storage_root}/{app_id}`）、IM 会话域（`im::{app_id}`）与 token 族（`tok::{app_id}`）MUST 互不可见；`unbind_app(app_id, keep_data=false)` SHALL 只清除该命名空间；不同 `MpSdk` 实例 MUST NOT 共享凭据提供者、Store 路径或 token。

#### Scenario: 两个 appId 互不可见
- **WHEN** appId A 写入键 `k`，appId B 读取 `k`
- **THEN** B 读到空值

#### Scenario: 解绑只清本命名空间
- **WHEN** 对 A 调用 `unbind_app(A, false)`
- **THEN** A 的 Store、文件与 token 被清除，B 的数据不变

### Requirement: 凭据提供者按面隔离并单飞刷新
SDK SHALL 为设备会话、清单令牌、宿主映射用户、原生用户、小程序用户 token（`<app_id>.sdk`）与管理面分别提供凭据提供者。设备会话 MUST 在过期前 1 小时或收到 3414 时重做挑战；同一 token 族的并发刷新 MUST 合并为一次。

#### Scenario: 并发 1101 只刷新一次
- **WHEN** 10 个并发请求同时收到 1101
- **THEN** 只发出一次 `oauth.token` refresh，10 个请求以新 token 各重放一次

#### Scenario: 设备会话提前续期
- **WHEN** 可推进时钟前进到设备会话过期前 59 分钟
- **THEN** SDK 静默完成新的 challenge / session，业务调用不失败

### Requirement: 错误统一映射到错误码词典
所有错误 SHALL 以单一 `SdkError{code, error_key, message, request_id, retryable, details, retry_class}` 暴露：服务端信封原样映射；OAuth RFC 6749 错误体按 `code` 或 `error` 反查（如 `invalid_grant`→3411）；客户端本地错误只使用 9000–9099 段并以 `sdk.` 为 i18n 前缀。

#### Scenario: OAuth 错误反查
- **WHEN** token 端点返回 `{"error":"invalid_grant"}` 且无 `code`
- **THEN** 得到 `code=3411`

#### Scenario: 本地网络错误
- **WHEN** DNS 解析失败
- **THEN** 得到 `code=9001`、`error_key=sdk.network_unreachable`、`retryable=true`、`retry_class=R2`

#### Scenario: 服务端码契约
- **WHEN** 运行错误映射契约测试遍历 `error-codes.md` 全部服务端码
- **THEN** 每个码映射出的 `code` 与 `retry_class` 与词典一致

### Requirement: 离线队列有界且受信请求不排队
事件上报队列 SHALL 每 appId 上限 5000 条或 2 MB 并 FIFO 淘汰，前台每 30 秒或满 100 条刷新；文件上传持久队列每 appId 未完成任务超过 50 个 MUST 返回 9017；受信请求（`mp.request`）MUST NOT 排队，网络不可达直接返回 9001。

#### Scenario: 上传队列满
- **WHEN** 某 appId 已有 50 个未完成上传时再提交一个
- **THEN** 返回 `code=9017`

#### Scenario: 事件队列淘汰
- **WHEN** 离线期间追加第 5001 条事件
- **THEN** 最早的一条被淘汰，队列保持 5000 条

### Requirement: IM 客户端以平台凭据维持协议连接
启用 `im` 时，`AppSession.im()` SHALL 经 `oauth.im.credentials` 获取凭据，以 Noise_XK 与 `server_static_key` 建立 wire2 连接，在凭据过期前 120 秒重新获取并在连接内重新认证而不断开；发送 MUST 携带 `client_message_id` 并经持久发件箱重试；重连后 SHALL 按本地 `pts` 补齐差量；宿主交给 SDK 的推送 token SHALL 在认证后登记、登出时注销；`encryption` 为 `e2ee` 时返回 9012。

#### Scenario: 凭据续期不断线
- **WHEN** 连接保持 20 分钟（凭据 TTL 900 秒）
- **THEN** 期间至少一次重新获取凭据，`connection` 轴始终为 `Online`

#### Scenario: 断网后发送不丢不重
- **WHEN** 断网期间发送 3 条消息后恢复网络
- **THEN** 3 条消息各送达一次，`client_message_id` 与首次一致

#### Scenario: 登出注销推送 token
- **WHEN** 已登记推送 token 后调用 `on_host_logout`
- **THEN** 服务端该设备的推送 token 被删除

#### Scenario: 请求 E2EE
- **WHEN** 以 `encryption=e2ee` 打开会话
- **THEN** 返回 `code=9012`

### Requirement: P2P 客户端以设备证书认证直连
启用 `p2p` 的 native 构建中，`AppSession.p2p()` SHALL 获取平台设备证书并以设备私钥签名注册端点；直连时与对端交换证书并校验签名、有效期、同租户同宿主及挑战签名，失败即中止；对端不可达时载荷写入邮箱并返回 `delivery=queued`。Web 构建调用 P2P 返回 9012。

#### Scenario: 直连发送
- **WHEN** 同一宿主 App 的两台在线设备 `connect` 后发送 1 KB 载荷
- **THEN** 发送返回 `delivery=sent`，对端收到相同载荷

#### Scenario: 对端离线走邮箱
- **WHEN** 对端离线时发送载荷，对端上线后调用邮箱同步
- **THEN** 发送返回 `delivery=queued`，对端同步后 `received=1`

#### Scenario: Web 不支持
- **WHEN** wasm 宿主构建调用 `p2p().discover`
- **THEN** 返回 `code=9012`
