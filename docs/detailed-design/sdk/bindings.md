# 绑定与平台壳工程

> 对应架构文档 U 节"绑定 / 平台"表、决策 D10（Harmony C ABI → NAPI 自研）、D14（媒体系统编解码）。内核 API 见 `mp-sdk-core.md`，桥事件见 `ext-bridge-protocol.md`。来源：`acp/sdk/bindings-ffi`（UniFFI 0.28，`src/api.udl` 2555 行）、`acp/sdk/bindings-wasm`、`acp/sdk/bindings-dart`、`acp/sdk/platforms/{android,ios,desktop,flutter}`。

## 1. 仓库布局

小程序启动、离线包选择和卸载约定见 [宿主小程序启动接入](host-launch.md)。

```
sdk/
├── bindings-ffi/        [搬: acp/sdk/bindings-ffi] crate mp-sdk-ffi；UniFFI Kotlin / Swift + Dart C ABI
├── bindings-wasm/       [搬: acp/sdk/bindings-wasm] crate mp-sdk-wasm；宿主 Web 版 + 控制台版（console-sdk.md）
├── bindings-harmony/    [新] crate mp-sdk-harmony（C ABI staticlib）+ napi/ + ets/
├── bindings-dart/       [搬: acp/sdk/bindings-dart] Flutter 插件
└── platforms/
    ├── android/         [搬: acp/sdk/platforms/android] → 产物 co.mp:mp-sdk、co.mp:mp-sdk-dimina
    ├── ios/             [搬] → SwiftPM MpSdk、MpSdkDimina
    ├── harmony/         [新] → ohpm @mp/sdk、@mp/sdk-dimina
    ├── web/             [新] → npm @mp/host-web
    └── desktop/         [搬] 测试 / 演示用
```

每端分两个包：`mp-sdk`（纯 SDK，不依赖 dimina）和 `mp-sdk-dimina`（ext 模块注册 + `VirtualPathResolver` + 启动包装，依赖 dimina）。

## 2. UniFFI UDL 变更

`uniffi.toml`：`[bindings.kotlin] package_name="co.mp.sdk"`、`cdylib_name="mp_sdk_ffi"`；`[bindings.swift] module_name="MpSdk"`、`ffi_module_name="MpSdkFFI"`；删除 `[bindings.python]`。

| 来源接口（api.udl） | 处置 |
|---|---|
| `namespace uakweb_sdk_ffi` | 改 `namespace mp_sdk_ffi { void init_logging(LogLevel); string sdk_version(); string sdk_git_sha(); }`；删 `create_client`、`verify_plugin_package_json` 等 |
| `SdkClient`（2325 行起） | 删除，由 `MpSdk` + `AppSession` 取代 |
| `AuthManager`（685） | 删除（用户名口令登录不对小程序开放），新 `AuthClient` |
| `FileClient`（751）/ `FileManager`（868） | 应用传输由 `AppFileClient` 按启动票据提供，本地媒体由 `FileManager.openLocal` 提供 |
| `MessagingClient`（1331，约 1000 行） | 收窄为 `ImClient`（`@feature(im)`），群接口 `@feature(im-group)` |
| `P2pChatService`（354）/ `P2pDiscoveryService`（390） | 合并为 `P2pClient`（`@feature(p2p)`） |
| `AnimationManager`（417） | 保留，`@feature(animation)`，挂到 `MediaClient.animation()` |
| `PlatformMediaProcessor`（641）/ `PlatformMediaCompositionProcessor`（656） | **原样保留**（`[Trait, WithForeign]`） |
| `ProgressListener` / `ConnectionStateListener` / `MessageListener` | 保留。新增 `EventListener`、`ConsentUi`、`PlatformHostUserTokenProvider`、`SecureStorage`、`VirtualPathResolver` |
| `[Error] enum SdkError`（220） | `[Error] interface SdkError`，每个分类携带 `PlatformRequestFailure` |

### 2.1 新增 UDL（节选）

原生 `mp-sdk-ffi` 的 `host` feature 提供平台 `MpSdkBuilder`、`MpSdk` 和 `AppSession`。宿主提供设备 Ed25519 公钥与 `PlatformDeviceSigner`，独立 Noise 密钥通过可选的 `MpWire2Config` 传入。`build` 复用 Rust Foundation 的实例注册表，设备登记从 `prepareLaunch` 开始。原生桥接回调在 SDK 工作线程运行，可取消 `Subscription`，或随票据关闭结束。

`mp-sdk-ffi` 的默认构建提供无 IM 的平台宿主。也可用 `cargo build -p mp-sdk-ffi --no-default-features --features host,rustls-tls` 构建相同宿主入口。启用 `host,im` 时，`MpConfig` 接受 Wire2 配置，宿主经 `AppSession.im()` 访问 IM。生成器读取对应原生库的 `OUT_DIR/api.udl`。

需要显式群聊和频道命令时，构建 `mp-sdk-ffi` 时启用 `im-group`，该特性同时启用 `im`。只启用 `host,im` 仍可使用 `AppSession.im()` 的私聊接口。两种配置分别从各自的 `OUT_DIR/api.udl` 生成绑定。

使用 `SdkClient`、`SdkConfig`、`create_client`、旧 `AuthManager`、旧 `FileClient` 或旧 Dart C ABI 的代码使用显式 `legacy-client` 原生产物。该特性启用 `im-group`，标准 Kotlin 和 Swift 平台产物也显式启用 `host,im-group`。公开的 Android 发布校验同时检查 JAR 类与每份 ABI 的旧客户端符号。

平台宿主通过 `AppSession.im()` 打开 IM。独立集成已持有 Wire2 授权时，可用 `MessagingClient.forWire2` 创建独立存储和监听器，再调用 `configureProtocolRuntimeWithStorageAndAppId` 导入协议授权。Swift 和 Kotlin 的恢复诊断也使用这一入口。接收旧 HTTP `AuthManager` 的两种 IM 构造器位于 `legacy-client` 原生产物。Android 发布门禁要求标准工厂存在，并检查旧构造符号。

当前 Swift 和 Kotlin 绑定的 E2EE 操作由 `e2ee` 预留特性门控。P7 前，内核会拒绝该特性的构建。显式选择 E2EE 会在设备签名和网络请求前返回 `EncryptionUnavailable` 9012。`E2eeMetricsSnapshot` 和旧客户端的只读能力快照保留诊断用途。配置为 E2EE 场景的原生差异验收工具同样在发起连接前返回 9012。

```swift
let builder = try MpSdkBuilder(config: config, signer: deviceSigner)
let sdk = try await builder.build()
let plan = try await sdk.prepareLaunch(appId: appId)
if let ticket = plan.ticket {
    try sdk.verifyLaunchTicket(ticket: ticket, appId: appId)
}
```

### Swift 和 Kotlin 的就绪快照

`MpSdk.readiness()` 提供宿主的基础、账号、连接、IM、P2P 和 Store 六个状态轴。`AppSession.readiness()` 按应用启动票据返回状态和批准的能力。宿主在基础状态为 `Ready` 时仍应从 `account` 判断是否登录。关闭票据后，应用快照返回 `1302`。`readinessJson()` 同时提供 Dimina 注册使用的 `modules`。

```swift
let hostState = sdk.readiness()
let appState = try appSession.readiness()
let readyToReadStore = appState.account == .authenticated && appState.store == .ready
```

```kotlin
val hostState = sdk.readiness()
val appState = appSession.readiness()
val readyToReadStore = appState.account == ReadinessAccount.AUTHENTICATED &&
    appState.store == ReadinessStore.READY
```

### Swift 和 Kotlin 的宿主模块选择

宿主可在 `build()` 前调用 `setModules`，为当前 SDK 实例选择 `File`、`Media`、`Store`、`Request`、`Updates`、`Im` 或 `P2p`。默认启用制品包含的模块。显式传空列表时仅注册 `MPAuth`。`readinessJson().modules` 供 Dimina 注册本实例启用的桥模块。

请求制品中没有的模块，或选择 `P2p` 时缺少 `Im`，`build()` 返回 `9012`。配置可在首次成功构建前修正。模块关闭时，该模块的业务调用返回 `9012`，即使应用票据已授予相应能力。

```swift
let builder = try MpSdkBuilder(config: config, signer: deviceSigner)
try builder.setModules(modules: [.file, .store, .updates])
let sdk = try await builder.build()
```

```kotlin
val builder = MpSdkBuilder(config, deviceSigner)
builder.setModules(listOf(SdkModule.FILE, SdkModule.STORE, SdkModule.UPDATES))
val sdk = builder.build()
```

### Swift 和 Kotlin 的宿主请求语言

在 `build()` 前调用 `builder.setLocale(locale: "ja-JP")`（Swift）或 `builder.setLocale("ja-JP")`（Kotlin）配置一个语言标签。平台分发与 Auth 请求使用该值作为 `Accept-Language`，`prepareLaunch` 生成的清单链接使用相同的 `lang`，在线启动和缓存恢复共用这条规则。默认启动语言为 `en-US`。格式错误在构建前校验，宿主可修正后重试。首次构建成功后语言固定。

### Swift 和 Kotlin 的应用 Store 配额

`setStoreLimitBytes` 在首次成功构建前设置本地 Store 每应用的字节上限，默认 10 MiB。`AppSession.store().info()` 返回 `keys`、`bytes` 和 `limitBytes`。字节数为未过期记录的 UTF-8 键名和原始值之和，包含本地存储、各账号的云同步副本和仍有效的冲突副本。写入或云同步超限返回 `1304`，其 `details.quota` 包含 `name=store_bytes`、`limit` 及 `used`。

```swift
try builder.setStoreLimitBytes(limitBytes: 2 * 1024 * 1024)
let usage = try await appSession.store().info()
```

```kotlin
builder.setStoreLimitBytes(2uL * 1024uL * 1024uL)
val usage = appSession.store().info()
```

### Swift 和 Kotlin 的应用 Store 后端

`setStorageBackend` 在原生宿主首次成功构建前选择 Store 后端。`Sqlite` 为默认值，保留应用目录中的 `app-kv.sqlite3`。`Memory` 在实例内保存 Store 值和同步检查点，重新绑定或 `unbindApp(keepData: true)` 后可继续访问。关闭 SDK 后内存 Store 释放。使用同一根目录重新构建为 `Sqlite` 时可以继续读取已有的磁盘数据。显式 `keepData=false` 的解绑清理该应用的数据。

`IndexedDb` 由浏览器宿主使用，原生 `setStorageBackend` 收到该值时返回 `9012`。该配置应用于 `AppSession.store()` 及其同步状态。受保护的凭据和 IM、文件、分发队列使用各自的配置。

```swift
try builder.setStorageBackend(backend: .memory)
let sdk = try await builder.build()
```

```kotlin
builder.setStorageBackend(StorageBackendType.MEMORY)
val sdk = builder.build()
```

### Swift 和 Kotlin 的实例日志

在 `build()` 前用 `setLogSink` 安装 `SdkLogSink`，用 `setLogging` 配置最低级别和文件输出。默认级别为 Info。启用文件日志时，可提供存储根下的单个文件名，默认 `sdk.log`，可选每行一条 JSON。首次成功构建后日志配置固定。宿主回调由后台线程按序调用，更新界面时由宿主切回主线程。

```swift
try builder.setLogSink(sink: logSink)
try builder.setLogging(config: LoggingConfig(level: .info,
    enableFileLogging: true, logFilePath: "sdk.jsonl", enableJsonFormat: true))
```

```kotlin
builder.setLogSink(logSink)
builder.setLogging(LoggingConfig(LogLevel.INFO, true, "sdk.jsonl", true))
```

回调和文件共享同一份脱敏文本。日志可包含应用 ID、请求 ID 和错误码。队列满时丢弃新事件，SDK 业务请求继续执行。已有的 `initLogging` 接口仍面向进程级兼容日志。

### Swift 和 Kotlin 的应用 OAuth

已绑定的宿主通过 `AppSession.auth()` 取得当前应用的 `AuthClient`。`authorize(scopes, prompt)` 按启动票据核对作用域，按需通过构建器配置的 `PlatformConsentUi` 请求用户同意。`login()` 静默申请 `openid` 授权码。绑定失效和权限拒绝等平台错误保留编号，宿主可以据此处理。

`AuthorizeResult` 是原生句柄。宿主使用 `code()` 和 `codeVerifier()` 显式取出一次性凭据交给开发者服务端兑换，通过 `grantedScopes()` 和 `expiresIn()` 读取授权结果。该入口在纯宿主和带 IM 的宿主构建中均可生成。

`getUserInfo(withScopes)` 使用 SDK 自己的应用 Bearer 访问受信 Auth issuer。`withScopes` 为空时只读取应用 OpenID。可请求 `profile`、`unionid`、`phone`、`email`，未获授权的可选字段为空。收到 1101 时 SDK 用新令牌重试一次。原生 `UserInfo` 句柄通过显式访问器返回字段，宿主可按需要释放句柄。

`getAuthorizations()` 复用 SDK 的应用 Bearer 读取当前小程序的有效同意记录，返回授权 ID、作用域、授予时间和可选的最近使用时间。时间为 RFC 3339。应用视图固定为 `view=app`，收到其他应用的记录或额外分页时拒绝该响应。

`revokeAuthorization(id)` 接收用户在授权列表中选中的授权 ID。Auth 确认后，SDK 清理当前应用的内存访问凭据及安全存储中的刷新令牌，并发布授权变更。该操作等待已经开始的令牌签发或续期结束，再发送撤销请求。若安全存储删除失败，调用返回存储错误。后续取令牌会先重试清理，清理完成后才申请新凭据。启动票据继续按原有生命周期管理。

```swift
let auth = try appSession.auth()
let grant = try await auth.authorize(scopes: ["openid", "profile"], prompt: .consent)
let scopes = grant.grantedScopes()
let profile = try await auth.getUserInfo(withScopes: ["profile"])
let authorizations = try await auth.getAuthorizations()
let nickname = profile.nickname()
// 用户确认撤销选中的授权后调用
// try await auth.revokeAuthorization(id: selectedAuthorization.id)
```

```kotlin
val auth = appSession.auth()
val login = auth.login()
val lifetimeSeconds = login.expiresIn()
val openid = auth.getUserInfo(emptyList()).use { it.openid() }
val authorizations = auth.getAuthorizations()
// 用户确认撤销选中的授权后调用
// auth.revokeAuthorization(selectedAuthorization.id)
```

### Swift 和 Kotlin 的应用本地 Store

应用绑定完成后，`AppSession.store()` 检查当前启动票据是否批准了 `store`。`get`、`set`、`delete`、`query` 和 `clear` 在 Swift 中为异步方法，在 Kotlin 中为挂起函数。值以 `Data` 或 `ByteArray` 传入，可包含任意字节。读取不存在或已过期的键返回空值，`ttlSecs` 以秒为单位。每次操作均重新校验票据和绑定，解绑或退出后的旧句柄会拒绝访问。原生宿主构建可独立于 IM 使用这些方法。

`query(prefix, limit, cursor)` 按存储键顺序返回匹配字面前缀且未过期的记录。空前缀查询所有键，`limit = 0` 使用默认 50 条，最大 100 条。下一页从 `nextCursor` 继续，游标绑定同一应用和前缀。`updatedAtMs` 为 Unix 毫秒时间戳。`clear()` 原子清理当前应用 Store，并返回实际删除的记录数，包括已过期记录。

```swift
let store = try appSession.store()
try await store.set(key: "draft", value: Data("draft text".utf8), ttlSecs: 3600)
let draft = try await store.get(key: "draft")
let drafts = try await store.query(prefix: "draft", limit: 25, cursor: nil)
try await store.delete(key: "draft")
```

```kotlin
val store = appSession.store()
store.set("draft", "draft text".encodeToByteArray(), ttlSecs = 3600uL)
val draft = store.get("draft")
val drafts = store.query("draft", limit = 25u, cursor = null)
store.delete("draft")
```

应用启动票据批准 `store.sync` 后，Store 按账号保存本地数据，宿主可显式调用 `sync()`。返回的 `SyncReport` 包含服务端已确认写入数 `pushed`、本地已应用的拉取变更数 `pulled` 和已协调冲突数 `conflicts`。写入先记入本地队列，连接恢复后可再次调用 `sync()`。未授权同步时调用返回 `3413`。既有仅限本地的数据保留在原存储中。

云同步键最多 1024 字节，二进制值连同 Base64 和过期时间的 JSON 封装最多 64 KiB。发生版本冲突时可通过 `get("__conflict::draft")` 读取保留七天的败方值。

```swift
let store = try appSession.store()
let report = try await store.sync()
```

```kotlin
val store = appSession.store()
val report = store.sync()
```

### Swift 和 Kotlin 的应用文件上传

`AppSession.file()` 校验启动票据的 `file` 能力并返回 `AppFileClient`。上传及任务队列操作需要 `file.write`，元数据与下载操作需要 `file.read`。客户端从当前设备会话获取应用权限。关闭启动票据后复用文件客户端返回 `1302`。上传返回已发布的文件引用。

```swift
let files = try appSession.file()
let file = try await files.uploadFile(filename: "notes.txt", contentType: "text/plain", data: bytes)
let queue = try await files.openFileQueue()
let task = try await queue.enqueueUpload(filename: "backup.txt", contentType: "text/plain", data: backup)
```

```kotlin
val files = appSession.file()
val file = files.uploadFile("notes.txt", "text/plain", bytes)
val queue = files.openFileQueue()
val task = queue.enqueueUpload("backup.txt", "text/plain", backup)
```

队列保存源字节及已提交的分片检查点，`getTask` 和 `listTasks` 返回任务状态，完成后可读取 `fileId`。重新打开 SDK 后，用同一账号、应用和设备绑定启动票据，再通过原来的 `taskId` 调用 `resumeTask`。启动票据撤销或解绑后，原句柄停止提供任务访问。 [内核队列契约](mp-sdk-core.md#open-api-文件上传)

### Swift 和 Kotlin 的应用文件读取

绑定会话获准使用 `file.read` 后，`fileMetadata` 返回文件引用、名称、字节数、MIME 类型与创建时间。`downloadFileToPath` 把文件保存到宿主选择的路径并返回同一份元数据。宿主应先创建父目录。完整下载成功后才替换目标文件。 [Rust 与 Open API 契约](mp-sdk-core.md#open-api-文件读取)

```swift
let files = try appSession.file()
let metadata = try await files.fileMetadata(fileRef: fileRef)
let downloaded = try await files.downloadFileToPath(fileRef: fileRef, destination: localURL.path)
```

```kotlin
val files = appSession.file()
val metadata = files.fileMetadata(fileRef)
val downloaded = files.downloadFileToPath(fileRef, cacheFile.absolutePath)
```

### 原生本地媒体缓存

宿主用 `FileManager.openLocal` 在自己的缓存目录中处理本地媒体。可以导入本地文件、处理封面、合成视频或读取已缓存的动图帧。使用宿主可写的绝对目录，文件索引和缓存存放在其 `file_cache/` 子目录。应用文件的授权上传与下载由 `AppSession` 提供。

```swift
let media = try await FileManager.openLocal(storageRoot: mediaCacheURL.path)
let file = try await media.importLocalMediaFile(localPath: sourceURL.path, fileIdHint: nil)
```

```kotlin
val media = FileManager.openLocal(mediaCacheDirectory.absolutePath)
val file = media.importLocalMediaFile(sourceFile.absolutePath, null)
```

### Swift 和 Kotlin 的受信请求

`AppSession.request().send()` 按当前启动票据校验 `request` 能力和 HTTPS 域名。宿主传入方法、字节请求体和毫秒截止时间，收到开发者服务器的实际 HTTP 状态、响应字节和各头字段。相同头名可出现多次。

`tokenScopes` 为 Swift 的 `nil` 或 Kotlin 的 `null` 时使用匿名请求。传入非空作用域列表时，SDK 从当前应用授权取得 Bearer。宿主提供的 `Authorization`、`Cookie`、`Host` 和 `Proxy-Authorization` 会被拒绝。传输失败返回 9001，超时返回 9002。重定向状态直接返回给宿主。 [内核请求契约](mp-sdk-core.md#rust-宿主受信请求)

```swift
let client = try appSession.request()
let reply = try await client.send(options: TrustedRequestOptions(
    url: developerURL.absoluteString, method: .post, headers: [],
    body: payload, timeoutMs: 5000, tokenScopes: nil
))
```

```kotlin
val client = appSession.request()
val reply = client.send(TrustedRequestOptions(
    url = developerUrl, method = TrustedRequestMethod.POST, headers = emptyList(),
    body = payload, timeoutMs = 5000uL, tokenScopes = null,
))
```

### Swift 和 Kotlin 的启动与更新事件

启用 Updates 的宿主可在应用绑定后通过 `AppSession.track()` 打开持久队列。`track` 记录一条事件，`trackBatch` 一次最多记录 50 条，两者返回入队后的待发条数。SDK 从验证过的启动票据读取应用引用、发布版本和默认场景。调用方传入事件类型和 Unix 毫秒，可覆盖场景。只有 `update_failed` 接收原因，原因限定为 `network`、`sha_mismatch`、`unzip`、`disk` 和 `other`。

宿主可在网络恢复等时机调用 `flush()`，每次发送一批签名事件。`Empty` 表示队列为空。`Deferred` 包含下次允许提交的 UTC 毫秒。`Delivered` 返回接收及丢弃数量。`pendingCount()` 可读取剩余条数。SDK 重启后，同设备为该应用重新取得票据并绑定，即可续发已落盘的事件。退出或关闭票据后，旧句柄会拒绝操作。

```swift
let tracker = try appSession.track()
_ = try await tracker.track(event: LaunchTrackEvent(
    kind: .launch, timestampMs: timestampMs, scene: nil, reason: nil
))
let delivery = try await tracker.flush()
```

```kotlin
val tracker = appSession.track()
tracker.track(LaunchTrackEvent(
    kind = LaunchTrackEventKind.LAUNCH, timestampMs = timestampMs,
    scene = null, reason = null,
))
val delivery = tracker.flush()
```

### Swift 和 Kotlin 的应用沙箱路径

原生宿主在 `build()` 前通过 `setPathResolver` 注入 `VirtualPathResolver`。`sandboxRoot(appId)` 返回以该应用 ID 命名的现存沙箱目录。`resolve` 按 Dimina 的规则读取虚拟路由，`toVirtual` 把沙箱内的真实文件映射回虚拟路由。回调在 SDK 阻塞工作线程执行，必须支持并发调用。真实路径供受信宿主内部使用。小程序继续使用 `virtualFilePrefix` 下的虚拟路径。

`AppSession.resolveVirtualPath` 和 `toVirtualPath` 都需要仍有效的绑定和已批准的 `file` 或 `media` 能力。SDK 校验真实文件的归属，反向转换后还会检查虚拟路径确实指向同一个文件。找不到文件时返回 1600，目录逃逸或无效路径返回 1103。

```swift
try builder.setPathResolver(resolver: diminaResolver)
let localPath = try await appSession.resolveVirtualPath(path: selectedVirtualPath)
let virtualPath = try await appSession.toVirtualPath(path: localPath)
```

```kotlin
builder.setPathResolver(diminaResolver)
val localPath = appSession.resolveVirtualPath(selectedVirtualPath)
val virtualPath = appSession.toVirtualPath(localPath)
```

### Swift 和 Kotlin 的应用图片压缩

`AppSession.media()` 需要当前启动票据批准 `media`。配置 Dimina 路径解析器后，`compressImage` 可将 JPEG、PNG 或 WebP 文件按比例缩小并重新编码。省略格式时沿用输入格式。JPEG 的质量范围为 0 到 1，PNG 和 WebP 使用无损编码并保留透明度。SDK 读取图片方向后再计算缩放尺寸，输入文件保持原样。

入口接受当前应用的虚拟路径，返回应用 `tmp` 下的新虚拟路径、宽度、高度和字节数。输入上限为 32 MiB、单边 8192 像素及总计 2400 万像素。超过上限返回 1304。文件必须符合当前应用的沙箱映射，SDK 会清理由未完成操作生成的临时文件。

使用 Dimina 适配器启动时，iOS 可通过 `MpPlatform.initialize(config:signer:consent:pathResolver:)` 注入解析器，Android 使用 `MpPlatform.init(context, config, signer, consent, pathResolver, callback)`。绑定应用后，小程序调用 `sdk.media.compressImage` 走同一套编码和沙箱校验。宿主未提供解析器时，桥返回 9012 和 `details.reason=path_resolver_unavailable`。

```swift
let media = try appSession.media()
let thumbnail = try await media.compressImage(options: CompressImageOptions(
    path: selectedVirtualPath, quality: 0.7, maxWidth: 640, maxHeight: 640, format: .webp
))
```

```kotlin
val media = appSession.media()
val thumbnail = media.compressImage(CompressImageOptions(
    path = selectedVirtualPath, quality = 0.7,
    maxWidth = 640u, maxHeight = 640u, format = MediaImageFormat.WEBP,
))
```

### Swift 和 Kotlin 的应用视频任务

在构建 SDK 前调用 `setMediaProcessor` 注册平台编码器。iOS 和 Android 分别提供 `MpIOSPlatformMediaProcessor` 与 `MpAndroidPlatformMediaProcessor`。通过 `AppSession.media().compressVideo` 提交已获 `media` 授权的虚拟文件，SDK 返回一个 `Pending` 任务。任务 ID 只能在提交它的启动票据下查询或取消。

输出为应用临时目录中的新 MP4，完成后通过 `outputPath` 访问虚拟路径。SDK 拒绝直接复制原文件的结果。`bitrateKbps` 在目前的平台编码器中向上取整到整数 Mbps。`maxResolution` 接受 240、360、480、720 或 1080。任务进度目前只报告待处理及终止值，通过 `status` 区分运行、完成、失败和取消。

`videoTask` 查询当前状态，`cancelVideoTask` 取消待处理或运行中的任务。取消或关闭票据后，SDK 请求编码器停止，等待其回执并清除未发布文件。缺少编码器时返回 9016。SDK 每个启动票据最多保留 128 条视频任务记录。

Swift 和 Android 的 Dimina 宿主用 `MpPlatform` 初始化时，传入 `VirtualPathResolver` 会同时装配该平台的视频编码器，小程序可调用 `sdk.media.compressVideo`。自行构建 SDK 的宿主可用 `setMediaProcessor` 注册自己的编码器。 [小程序桥协议](ext-bridge-protocol.md#mpmedia-cmedia)

显式转码调用 `MediaClient.transcodeVideo(TranscodeVideoOptions)`。Apple 与 Android 均接受 H.264 或 HEVC 视频目标，并将非 AAC 音轨转换为 AAC。Android 的 `co.mp:mp-sdk` 从 Google Maven 传递解析 Media3 Transformer 1.4.1，支持单视频轨和最多一条音轨。输出 HEVC 需要 API 24 或以上及设备支持的 HEVC 编码器。已有 AAC 音轨可以保留，无音轨的输入仍为静音视频。对现有 `processVideoUploadJson` 回调，转码请求额外携带 `operation: "transcode"`。成功回执的 `video_result_json` 记录回读的 `video_codec` 和 `audio_codec`，无音轨用 `null`，两项共同决定是否发布结果。

```swift
try builder.setMediaProcessor(processor: MpIOSPlatformMediaProcessor())
let media = try appSession.media()
let pending = try await media.compressVideo(options: CompressVideoOptions(
    path: selectedVirtualPath, quality: .medium, bitrateKbps: 2400, maxResolution: 720
))
let snapshot = try media.videoTask(taskId: pending.taskId)
let transcode = try await media.transcodeVideo(options: TranscodeVideoOptions(
    path: selectedVirtualPath, container: .mp4, videoCodec: .h264, audioCodec: .aac
))
```

```kotlin
builder.setMediaProcessor(MpAndroidPlatformMediaProcessor(context))
val media = appSession.media()
val pending = media.compressVideo(CompressVideoOptions(
    path = selectedVirtualPath, quality = VideoQuality.MEDIUM, bitrateKbps = 2400u, maxResolution = 720u,
))
val snapshot = media.videoTask(pending.taskId)
val transcode = media.transcodeVideo(TranscodeVideoOptions(
    path = selectedVirtualPath, container = VideoContainer.MP4,
    videoCodec = VideoCodec.H264, audioCodec = VideoAudioCodec.AAC,
))
```

### Swift 和 Kotlin 的应用视频合成

通过 `AppSession.media().composeVideoJson` 提交时间线。JSON 使用桥协议字段，轨道素材引用来自应用授权的 Open API 文件。SDK 使用该启动票据的虚拟路径解析器与签名下载。iOS 和 Android 的 Dimina 宿主在初始化时传入 `VirtualPathResolver` 即会注册默认合成处理器。自行构建 SDK 的宿主可在构建前调用 `setMediaCompositionProcessor` 安装处理器。 [小程序桥协议](ext-bridge-protocol.md#mpmedia-cmedia)

iOS 默认处理器接受一条从时间线起点开始的主视频轨。`source_start_ms` 选择输入起点，`timeline.duration_ms` 确定导出长度，`track.time.duration_ms` 如提供须与时间线长度一致。处理器将素材方向烘焙到画面，按比例居中放入指定画布，可指定 `fps`，以 H.264 输出 MP4。

默认将源音轨编码为 AAC。支持单条外部音轨替换和多条音轨混音，按各轨的 `start_ms`、`source_start_ms`、`duration_ms`、音量与淡入淡出参数合成。设置 `audio_codec: "none"` 可输出静音视频。

iOS 和 Android 把静态图片轨渲染到输出画布，保留图片透明度并应用图层的不透明度。每条轨道按 `time.start_ms` 和 `time.duration_ms` 在输出帧上显示，结束时间受时间线长度限制。`transform.center`、`size` 和 `anchor` 使用以左上角为原点的归一化坐标，支持缩放、旋转和 `z_index`。相同层级的图层按输入顺序叠放。`keyframes` 按轨道相对时间控制位置、缩放、旋转和不透明度，支持 `linear` 与 `hold`。当前 iOS 默认处理器对精确码率、分辨率预设和非默认质量选项返回 9016。 [图片图层示例](miniapp-js-api.md#图片图层)

原生 `probeCompositionCapabilitiesJson()` 的 `app_session.tracks` 和 `app_session.image_keyframe_interpolation` 描述应用时间线支持范围。探测结果的顶层字段描述旧资源导出入口。

Android 默认处理器通过 Media3 1.4.1 裁切一条主视频轨，以 H.264 输出精确的播放画布。主轨从时间线起点开始，可用 `source_start_ms` 选择素材起点。播放竖屏视频时按输出文件方向信息应用画布尺寸。裁切需要重排序参考帧时，解码器可预读，导出仍在请求边界结束。

设置 `output.fps` 可请求 1 至 240 的整数帧率，受设备编解码能力约束。Android 按输出时间生成等间隔样本，按需丢弃或重复源图像，并在该时钟上渲染图层。视频发布前以 MP4 实际样本时间戳核对帧率。非默认编码设置当前返回 9016。 [Android 帧率验收](../../bugfix/BugFix-20261206-android-composition-clock.md) [Android 图片验收](../../bugfix/BugFix-20261206-android-image-composition.md)

iOS 和 Android 支持 `tgs` 轨。iOS 将 Lottie 4.3.4 离屏生成的透明帧交给 Core Image 合成，SwiftPM 和 CocoaPods 均声明该依赖。Android 使用 Lottie Android 渲染出含透明度的纹理。`source_start_ms` 设置素材偏移，`render.loop` 默认开启。关闭循环后，图层在素材播放结束时消失。图片层级、轨道时段和变换关键帧同样适用于 TGS，原生能力探测通过 `app_session.tracks` 报告该轨道类型。 [iOS 回读验收](../../bugfix/BugFix-20261206-ios-tgs-composition.md) [Android 回读验收](../../bugfix/BugFix-20261206-android-tgs-composition.md)

iOS 和 Android 默认应用时间线支持 VP8 和 VP9 WebM 图层。应用会话在票据授权下载后，使用 Rust 解码器将颜色和 Alpha 转成 PNG 帧，并为每帧记录微秒时间戳。两个宿主均通过 `app_session.webm_frame_source` 声明接收 `sdk_png_v1`，由 SDK 在轨道的 `source.webm_frames` 内交付时间表。iOS 使用 Core Image，Android 使用 Media3 在输出时钟合成图层。任务取消会停止暂存，导出结束后清理素材。自定义宿主可直接读取签名下载的 WebM 文件。 [iOS WebM 验收](../../bugfix/BugFix-20261206-ios-webm-composition.md) [Android WebM 验收](../../bugfix/BugFix-20261206-android-webm-composition.md)

Android 默认保留源音轨的 AAC 或将其转为 AAC。提供一个外部音轨时可替换原声，也可用 `audio_mix_policy: "mix"` 将原声和外部音轨混合。外部音轨接受单声道或双声道，起点、素材偏移、时长、增益及淡入淡出由时间线指定。设置 `audio_codec: "none"` 可输出静音视频。 [Android 音轨验收](../../bugfix/BugFix-20261205-android-composition-audio.md)

```swift
try builder.setMediaCompositionProcessor(processor: renderer)
// 构建 SDK 并绑定启动票据后调用。
let task = try await appSession.media().composeVideoJson(compositionJson: timelineRequest)
```

```kotlin
builder.setMediaCompositionProcessor(renderer)
// 构建 SDK 并绑定启动票据后调用。
val task = appSession.media().composeVideoJson(timelineRequest)
```

### Swift 和 Kotlin 映射账号

已有账号体系的原生宿主可通过 `MpSdkBuilder.forMappedAccount` 配置 `PlatformHostUserTokenProvider`。

```swift
let builder = try MpSdkBuilder.forMappedAccount(
    config: config, signer: deviceSigner, provider: hostTokens
)
let sdk = try await builder.build()
let launch = try await sdk.prepareLaunch(appId: appId)
if let ticket = launch.ticket {
    let session = try await sdk.bindApp(
        appId: appId, options: BindOptions(launchTicket: ticket, hostUserToken: nil)
    )
    try await launchContainer(session)
}
```

```kotlin
MpSdkBuilder.forMappedAccount(config, deviceSigner, hostTokens).use { builder ->
    val sdk = builder.build()
    val launch = sdk.prepareLaunch(appId)
    val session = sdk.bindApp(appId, BindOptions(requireNotNull(launch.ticket), hostUserToken = null))
    launchContainer(sdk, session)
}
```

`currentToken()` 在 SDK 工作线程同步读取线程安全的内存缓存。有效票据且省略显式令牌时才调用此方法。缓存为空时等待宿主缓存就绪，再重试应用绑定。`requestRefresh(reason:)` 在同一宿主端口收到 `.rejected`（Kotlin 为 `REJECTED`）时应调度宿主异步刷新并立即返回。已绑定账号由宿主调用 `updateHostUserToken` 提交新令牌。同账号续期后原应用会话仍可使用。首次绑定失败时，宿主更新缓存后重试 `bindApp`。

生成的 Swift/Kotlin 代码与同一 feature 配置的原生库一起分发。原始构造器继续支持在绑定时显式传入宿主令牌。

### Swift 和 Kotlin 的应用凭据存储

映射和原生账号宿主在 `build()` 前调用 `setSecureStorage`。SDK 在阻塞工作线程依序调用 `get(namespace, key)`、`put(namespace, key, value)` 和 `delete(namespace, key)`。宿主按 SDK 传入的不透明命名空间和记录键保存原始字节。存储接口在替换或删除提交后返回，缺失记录读出为空，重复删除成功。宿主为每个命名空间只启动一个 SDK 进程。

Android SDK 提供 API 23+ 的 `AndroidSecureCredentialStore(context)`。它使用 AndroidKeyStore 的 AES-GCM 密钥，将密文放在应用的 `noBackupFilesDir` 下，并擦除传入的写入缓冲区。Swift SDK 提供 `KeychainSecureStorage()`，在 iOS 使用当前应用默认访问组及 `AfterFirstUnlockThisDeviceOnly` 的 Keychain 条目。两个实现均兼容 `setSecureCredentialStore`，其 `readCredential`、`writeCredential`、`deleteCredential` 与统一端口使用同一命名空间的 `grants` 键。切换构建器入口可继续使用原有记录。

```kotlin
MpSdkBuilder.forNativeAccount(config, signer).use { builder ->
    builder.setSecureStorage(AndroidSecureCredentialStore(context))
    val sdk = builder.build()
    // 由宿主持有 sdk，在退出账号和关闭时等待相应的异步入口。
}
```

```swift
let builder = try MpSdkBuilder.forNativeAccount(config: config, signer: signer)
try builder.setSecureStorage(storage: KeychainSecureStorage())
let sdk = try await builder.build()
```

应用 OAuth 只将设备绑定的刷新记录持久化。SDK 在重新确认票据和账号后读取它。应用解绑时按应用清理，宿主退出时删除整个设备记录，`shutdown()` 保留下一次启动可恢复的记录。 [验收与复验](../../handoff/TASK-SNAPSHOT-2026-12-03-f6-mobile-credential-storage.md)

### Swift 和 Kotlin 原生账号

使用 `MpSdkBuilder.forNativeAccount` 构建的宿主可以异步发码、注册或登录。`requestNativeOtp` 返回验证码有效秒数。`registerNativeAccount` 和 `loginNativeAccount` 返回平台用户引用。可信宿主用 `bindNativeApp` 提交有效的启动票据，已认证时直接复用设备会话。有效票据返回 9011 时可打开宿主登录界面，认证后用原票据重试。1302 表示票据不适用或已失效，应结束本次绑定。

需要展示授权时，在 `build()` 前用 `setConsentUi` 注册 `PlatformConsentUi`。宿主把 `showConsent` 调度到 UI 线程，展示签发方提供的应用名、范围标题和说明。用户选择后使用 `ConsentCallback.complete` 返回拒绝或已展示范围的子集。回调只接受一次决定。宿主关闭提示时完成拒绝，或释放回调以取消等待。

已绑定应用的 `imWithConsent()` 优先尝试既有授权。仅在 3413 时展示 `im.session` 授权，同意后复用同一个 `AppSession` 建立 Wire2 连接。拒绝返回 9003，其余平台错误保留原错误码。需要静默检查时可调用 `im()`。授权回调也供本机 `MPAuth.authorize` 桥接调用使用。

```swift
let sdk = try await MpSdkBuilder.forNativeAccount(config: config, signer: deviceSigner).build()
let expiresIn = try await sdk.requestNativeOtp(loginId: email, purpose: .register)
// 宿主在有效期内收集用户输入的验证码。
let user = try await sdk.registerNativeAccount(loginId: email, kind: .email, password: password, otp: otp)
let session = try await sdk.bindNativeApp(appId: appId, launchTicket: ticket)
```

```kotlin
val user = sdk.loginNativeAccount(email, NativeLoginProof.Password(password))
// 收到 1104 后请求登录验证码，再提交用户输入。
val expiresIn = sdk.requestNativeOtp(email, NativeOtpPurpose.LOGIN)
val verifiedUser = sdk.loginNativeAccount(email, NativeLoginProof.Otp(otp))
val session = sdk.bindNativeApp(appId, ticket)
```

Swift 抛出 `NativeAccountError`，Kotlin 抛出 `NativeAccountException`。`Platform` 保留 Auth 和绑定的数字错误码。收到 1104 时宿主可以提示用户改用验证码，1005 表示当前操作受限流约束。SDK 不会自动重放发码或登录请求。宿主退出沿用 `onHostLogout` 清除设备会话和应用授权。Kotlin 和 Swift 的原生库须与各自生成文件成套更新。

#### Android 受信宿主登录

Android 宿主可为每个原生账号 SDK 实例创建一个 `MpNativeAccountBinder(sdk)`，在 Activity 的生命周期协程中调用 `binder.bind(activity, appId, ticket)`。有效票据返回 9011 时，默认弹窗在主线程提供注册、口令和验证码登录。其他错误直接返回。认证成功后绑定同一张票据，并将 `AppSession` 交给宿主管理。

```kotlin
val binder = MpNativeAccountBinder(sdk)
val plan = sdk.prepareLaunch(appId)
if (plan.allowed) {
    val session = binder.bind(activity, appId, requireNotNull(plan.ticket))
    // 由宿主保留、使用和释放应用会话。
}
```

用户关闭弹窗时返回 `NativeAccountException.Platform(9003)`。Activity 销毁时宿主应取消协程。若认证在窗口关闭后才成功，绑定入口等待设备会话撤销后才允许下一次绑定。 [Android 宿主演示](../../../examples/host-demo/android/README.md#原生账号登录)

Android 受信宿主可复用 `MpNativeConsentUi(activity)`，在构建 SDK 前调用 `setConsentUi`。运行界面从已绑定的 `AppSession` 调用 `imWithConsent()`。活动窗口展示作用域，用户可允许、拒绝或按返回键取消。宿主关闭会话时调用 `close()` 结束未处理的提示，再释放 SDK。IM 界面从认证后的客户端读取 `userId()`，用于组成私聊引用。

#### iOS 受信宿主登录

iOS 演示使用 `MpNativeAccountBinder` 调用 `bindNativeApp`，遇到 9011 在宿主的 SwiftUI sheet 中收集注册或登录信息。宿主退出表单时使用 9003。认证成功后沿用原票据，取消后完成的认证会在绑定队列恢复前退出。SwiftUI 表单与绑定逻辑可复用。 [iOS 宿主演示](../../../examples/host-demo/ios/README.md#原生账号登录合同)

### 应用 IM 会话

启用 `host,im` 的 Swift 与 Kotlin 绑定可从 `AppSession.im()` 返回的客户端调用 `userId()`，取得当前 Wire2 认证的数字账号。应用票据或会话失效后，旧句柄不能继续读取账号。此方法用于应用绑定的客户端。

启用 `host,im` 时，Swift 和 Kotlin 可等待 `AppSession.im()` 打开当前应用的 Wire2 会话。应用绑定同时决定发件箱的账号与存储位置。断开期间可通过已取到的句柄入队，再次调用 `AppSession.im()` 后继续投递。宿主退出使用 `MpSdk.onHostLogout()`。

```swift
let im = try await appSession.im()
try await im.send(conversation: conversation, clientMessageId: messageId, text: text)
let status = try await im.sendStatus(clientMessageId: messageId)
```

原生 `ImClient.history` 返回当前账号的私聊历史。可传一个正数序号读取更早、更新或相邻消息。省略序号时读取最新一页。`limit` 为 0 时取 50 条，单页最多 100 条。连接断开或暂停时，只要应用票据和账号绑定仍有效，就可读取已验证覆盖的本地范围。票据关闭、解绑和宿主退出会终止本地读取。

```swift
let query = ImHistoryQuery(
    beforeConvSeq: nil, afterConvSeq: nil, aroundConvSeq: nil, limit: 20
)
let page = try await im.history(conversation: conversation, query: query)
```

Swift 和 Kotlin 保留完整的 64 位会话序号和消息 ID。`text` 提供编辑后的显示文本。`messageJson` 使用 Wire2 `StoredMessage` 的 ProtoJSON，保留位置、附件、回复和注解等字段。

原生和 WASM 的历史消息转换使用 `mp_im_protocol::PROTOCOL_HISTORY_DESCRIPTOR_SET`。构建从 `StoredMessage` 和 `MessageContent` 跟踪递归类型依赖，保留所需的字段、枚举、嵌套定义和 proto 文件导入。`descriptor-set` 同时提供全量反射常量 `PROTOCOL_REFLECTION_DESCRIPTOR_SET`，以及带源码位置和注释的 `PROTOCOL_DESCRIPTOR_SET`。

宿主可以在连接前调用 `AppSession.subscribeImMessages`，接收当前应用的私聊消息。消息写入本地事务后，回调提供会话引用、64 位会话位置、作者和可用的文本。应用通过同一票据重连时继续使用原订阅。已存在的消息通过 `history` 读取。

```swift
let messages = try appSession.subscribeImMessages(listener: listener)
let im = try await appSession.im()
// Retain messages while the screen is active, then call messages.cancel().
```

监听器运行在 SDK 回调工作线程。更新界面时，Swift 宿主切到 `MainActor`，Kotlin 宿主切到 `Dispatchers.Main`。订阅缓冲最近 64 条通知。接收速度落后时，`onHistoryRequired` 提供跳过的事件数，宿主通过历史页重新同步。取消、释放订阅或关闭应用票据会停止后续调度。已经开始的回调可以执行完毕。

需要根据平台错误作出处理时，可用 Swift 或 Kotlin 的 `AppSession.imWithDetails()`。它使用同一应用票据、会话与发件箱。Swift 捕获 `PlatformImOpenError.PlatformRejected`，Kotlin 捕获 `PlatformImOpenException.PlatformRejected`。两端的 `failure` 均提供 `code`、`errorKey`、`displayMessage`、`requestId`、`retryable`、`detailsJson` 和 `retryClass`。`ImClient.fromPlatformWithEncryption` 也返回同一错误记录。

通用 UniFFI `SdkError` 使用同一错误记录。Swift 在错误分支绑定 `failure`，Kotlin 读取 `SdkException` 对应子类的 `failure`。判断失败原因时使用 `code` 或 `errorKey`，展示时读取 `displayMessage`。本地失败由 SDK 字典提供文案与恢复类别。

```swift
do {
    _ = try await sdk.prepareLaunch(appId: appId)
} catch SdkError.ApiError(let failure) where failure.code == 1206 {
    showDeviceLimit(message: failure.displayMessage, requestId: failure.requestId)
}
```

```kotlin
try {
    sdk.prepareLaunch(appId)
} catch (error: SdkException.ApiException) {
    val failure = error.failure
    if (failure.code != 1206) throw error
    showDeviceLimit(failure.displayMessage, failure.requestId)
}
```

通用错误的序号保留，序号后改用错误记录编码。原生库、Swift 或 Kotlin 生成件及配套头文件须从同一次 SDK 构建分发。

```swift
do {
    let im = try await appSession.imWithDetails()
    // Use im for the admitted application.
} catch PlatformImOpenError.PlatformRejected(let failure) {
    // Show failure.displayMessage and retain failure.requestId for support.
}
```

#### Swift 私聊实库合同

在 macOS 上使用同一次 `host,im` 构建输出的 `OUT_DIR/api.udl` 与静态库。以下命令中的 `SDK_BUILD_OUT` 指向该 `OUT_DIR`，`SDK_STATIC_LIB` 指向静态库。测试使用 `TEST_DATABASE_URL` 指定的 PostgreSQL 测试实例。

```sh
probe_dir="$(mktemp -d)"
CARGO_NET_OFFLINE=true target/debug/uniffi-bindgen generate "$SDK_BUILD_OUT/api.udl" \
  --config "$PWD/sdk/bindings-ffi/uniffi.toml" --language swift --out-dir "$probe_dir"
swiftc -parse-as-library -module-name MpSdk -I "$probe_dir" \
  -Xcc "-fmodule-map-file=$probe_dir/MpSdkFFI.modulemap" \
  "$probe_dir/MpSdk.swift" sdk/bindings-ffi/tests/im_platform_probe.swift \
  "$SDK_STATIC_LIB" -framework Security -framework SystemConfiguration \
  -framework CoreFoundation -lresolv -liconv -Xlinker -dead_strip \
  -o "$probe_dir/ImPlatformProbe"
MP_TEST_F6_IM_SWIFT="$probe_dir/ImPlatformProbe" \
  cargo test --locked -p mp-server --features im \
  --test im_platform_device_id_postgres_test \
  -- --exact should_reconnect_bound_swift_im_over_wss --include-ignored --nocapture
```

合同启动两个独立的 Swift 进程。网关先验证在线双向私聊，再切断一端的 TCP 连接。SDK 报告离线后，对端提交五条消息。恢复连接后，原订阅按序收到消息，历史页返回相同位置。成功回执为 `BOUND_SWIFT_IM_PASS`。

#### 普通私聊通知跳转

宿主收到 `type=im` 且 `session_ref` 为 `conv_…` 的通知后，使用当前账号的 `AppSession.im()` 重连。等待应用报告 `im=CaughtUp` 后，在该绑定的 `ImClient` 上解析通知引用。返回的对端账号 ID 可交给现有私聊页面，页面按当前账号和对端读取历史。返回空值时停留在会话列表。

```swift
func privateNotificationPeer(_ im: ImClient, sessionRef: String) async throws -> Int64? {
    try await im.resolvePrivatePushPeer(sessionRef: sessionRef)
}
```

```kotlin
suspend fun privateNotificationPeer(im: ImClient, sessionRef: String): Long? =
    im.resolvePrivatePushPeer(sessionRef = sessionRef)
```

#### Kotlin JVM 私聊实库合同

Kotlin JVM 使用同一 Auth、PostgreSQL 17 和 WSS 合同。运行依赖 JDK 21、Kotlin 标准库、协程、JNA 和 `org.json`。将编译器类路径设为 `KOTLIN_COMPILER_CP`，将运行依赖类路径设为 `KOTLIN_RUNTIME_CP`。将 `SDK_DYLIB_DIR` 指向与 `SDK_BUILD_OUT` 同次编译的原生动态库目录。本地 macOS 可用 Mach-O LLD 从同次静态库重链接动态库。

```sh
probe_dir="$(mktemp -d)"
sed 's/android_cleaner = true/android_cleaner = false/' \
  sdk/bindings-ffi/uniffi.toml > "$probe_dir/uniffi.toml"
CARGO_NET_OFFLINE=true target/debug/uniffi-bindgen generate "$SDK_BUILD_OUT/api.udl" \
  --config "$probe_dir/uniffi.toml" --language kotlin --out-dir "$probe_dir"
java -cp "$KOTLIN_COMPILER_CP" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler \
  -no-stdlib -no-reflect -classpath "$KOTLIN_RUNTIME_CP" -d "$probe_dir/jvm" \
  "$probe_dir/co/mp/sdk/mp_sdk_ffi.kt" sdk/bindings-ffi/tests/ImPlatformProbe.kt \
  sdk/bindings-ffi/tests/kotlin-im/ImPlatformProbeProtocol.kt
export F6_KOTLIN_CP="$probe_dir/jvm:$KOTLIN_RUNTIME_CP" F6_KOTLIN_LIB="$SDK_DYLIB_DIR"
cat > "$probe_dir/ImPlatformProbe" <<'SH'
#!/bin/sh
exec java "-Djna.library.path=$F6_KOTLIN_LIB" -cp "$F6_KOTLIN_CP" ImPlatformProbeKt
SH
chmod +x "$probe_dir/ImPlatformProbe"
MP_TEST_F6_IM_KOTLIN="$probe_dir/ImPlatformProbe" \
  cargo test --locked -p mp-server --features im \
  --test im_platform_device_id_postgres_test \
  -- --exact should_reconnect_bound_kotlin_im_over_wss --include-ignored --nocapture
```

通过时输出 `BOUND_KOTLIN_IM_PASS`。该合同覆盖 JNA 装载、平台签名、消息回调和协程调用。

#### Android 私聊实库合同

Android 仪器测试复用同一 Kotlin 命令协议。两个 SDK 实例各自加载独立的 Keystore 条目和本地目录。Android 测试 APK 使用 Bouncy Castle 签署已登记的 Ed25519 测试身份。真实 Auth 校验设备证明，WSS 连接完成 Wire2 v2 协商和消息同步。

先构建 Android ARM64 原生库和 AAR，再在仓库根目录执行以下命令。将 `TEST_DATABASE_URL` 指向 PostgreSQL 测试库。将 `IM_PLATFORM_TEST_BINARY` 设为 Cargo 输出的测试可执行文件路径。

```sh
cargo test --locked -p mp-server --features im \
  --test im_platform_device_id_postgres_test --no-run
(cd sdk/platforms/android && ./gradlew \
  -Pmp.android.abis=arm64-v8a -Pmp.android.imProbe=true assembleDebugAndroidTest)
scripts/test/android-im-probe.py --serial "$ANDROID_SERIAL" \
  --apk sdk/platforms/android/build/outputs/apk/androidTest/debug/mp-sdk-android-debug-androidTest.apk \
  --test-binary "$IM_PLATFORM_TEST_BINARY"
```

测试器用 ADB 映射临时 Auth 和 WSS 回环端口。一次性 TLS 证书的信任范围限于测试进程。验收通过时输出 `BOUND_ANDROID_IM_PASS hosts=2 online=2 offline=5 history=5`。该回执已在 API 34 ARM64 模拟器上复核。

独立部署验收使用带 `im,redis-cache` 构建的同一 Rust 测试目标。将 `MP_TEST_STANDALONE_AUTH_BIN`、`MP_TEST_STANDALONE_GATEWAY_BIN` 与 `MP_TEST_MIGRATE_BIN` 指向本机构建的可执行文件，并通过隔离 Docker 夹具运行。

```sh
scripts/migrate/test-env.sh run -- scripts/test/android-im-probe.py \
  --serial "$ANDROID_SERIAL" --standalone-gateway \
  --apk sdk/platforms/android/build/outputs/apk/androidTest/debug/mp-sdk-android-debug-androidTest.apk \
  --test-binary "$IM_PLATFORM_TEST_BINARY"
```

两个 Android SDK 实例使用独立 Auth 签发的凭据，并经独立网关完成收发。回执额外输出 `BOUND_ANDROID_STANDALONE_PASS`，要求从独立网关日志核对在线推送入队。

原生 `p2p` feature 启用平台宿主 `AppSession.p2p()`。绑定导出在线发现、`onPeer` 订阅和带显式确认的邮箱同步。额外启用 `p2p-iroh` 时，`listen`、`connect`、`send` 和 `receive` 使用设备证书认证的 Iroh 传输。`send` 接收宿主提供的密文字节并返回 `sent` 或 `queued`。

```swift
let p2p = try appSession.p2p()
_ = try await p2p.listen()
if let peer = try await p2p.discover().first {
    let link = try await p2p.connect(peer: peer.id)
    let receipt = try await link.send(encryptedPayload: ciphertext)
}
```

```webidl
dictionary MpConfig {
  string host_key; string host_secret; string base_url; string? auth_issuer;
  DeviceMetadata device; string storage_root;
  IdentityMode identity;
};
enum IdentityMode { "Mapped", "Native" };
enum SdkModule { "File", "Media", "Store", "Request", "Updates", "Im", "P2p" };
dictionary LoggingConfig { LogLevel level; boolean enable_file_logging; string? log_file_path; boolean enable_json_format; };
[Trait, WithForeign] interface SdkLogSink { void log(LogLevel level, string target, string message); };

interface MpSdkBuilder {
  constructor(MpConfig config);
  [Throws=SdkError] void set_modules(sequence<SdkModule> modules);
  [Throws=SdkError] void set_locale(string locale);
  [Throws=SdkError] void set_store_limit_bytes(u64 limit_bytes);
  [Throws=SdkError] void set_storage_backend(StorageBackendType backend);
  [Throws=SdkError] void set_logging(LoggingConfig config);
  [Throws=SdkError] void set_log_sink(SdkLogSink sink);
  [Throws=SdkError] void set_secure_storage(SecureStorage storage);
  [Throws=SdkError] void set_secure_credential_store(PlatformSecureCredentialStore store);
  [Throws=SdkError] void set_consent_ui(PlatformConsentUi ui);
  void set_host_token_provider(HostUserTokenProvider provider);
  [Throws=SdkError] void set_media_processor(PlatformMediaProcessor processor);
  void set_composition_processor(PlatformMediaCompositionProcessor processor);
  [Throws=SdkError] void set_path_resolver(VirtualPathResolver resolver);
  [Async, Throws=SdkError] MpSdk build();
};

interface MpSdk {
  [Async, Throws=SdkError] AppSession bind_app(string app_id, BindOptions opts);
  [Async, Throws=SdkError] void unbind_app(string app_id, boolean keep_data);
  void update_host_user_token(string token);
  [Async, Throws=SdkError] void on_host_logout();
  [Async, Throws=SdkError] LaunchPlan prepare_launch(string app_id);   // ext-bridge-protocol §4：device 登记 → dist.launch.check → mplt_ 票据 → 清单 URL
  [Throws=SdkError] void verify_launch_ticket(string ticket, string app_id);   // 1302 ticket_mismatch
  ReadinessVector readiness();
  [Async] void shutdown();
  /// 桥统一入口：所有 MP* 事件都走这里，参数 / 结果为桥协议 JSON
  [Async, Throws=SdkError] string bridge_invoke(string module, string event, string data_json);
  [Throws=SdkError] Subscription bridge_subscribe(string module, string ticket, EventListener listener);
};
interface AppSession {
  [Throws=SdkError] ReadinessVector readiness();
  AuthClient auth(); StoreClient store();
  [Throws=SdkError] AppFileClient file();
  [Throws=SdkError] MediaClient media();
  [Throws=SdkError] RequestClient request();
  [Throws=SdkError] TrackClient track();
  [Async, Throws=SdkError] string resolve_virtual_path(string path);
  [Async, Throws=SdkError] string to_virtual_path(string path);
  [Async, Throws=SdkError] string upload_file(string filename, string content_type, bytes data);
  [Async, Throws=SdkError] OpenFileMetadata file_metadata(string file_ref);
  [Async, Throws=SdkError] OpenFileMetadata download_file_to_path(string file_ref, string destination);
  [Async, Throws=SdkError] OpenFileQueue open_file_queue();
// @feature(im) begin
  ImClient im();
  [Async, Throws=NativeAccountError] ImClient im_with_consent();
// @feature(im) end
// @feature(p2p) begin
  P2pClient p2p();
// @feature(p2p) end
};
interface AppFileClient {
  [Async, Throws=SdkError] string upload_file(string filename, string content_type, bytes data);
  [Async, Throws=SdkError] OpenFileMetadata file_metadata(string file_ref);
  [Async, Throws=SdkError] OpenFileMetadata download_file_to_path(string file_ref, string destination);
  [Async, Throws=SdkError] OpenFileQueue open_file_queue();
};
dictionary LaunchPlan { boolean allowed; string? app_id; string? reason; string? action; string? ticket; string? manifest_url; string? entry_path; boolean from_cache; i64? version_code; };
interface AuthClient {
  [Async, Throws=SdkError] AuthorizeResult authorize(sequence<string> scopes, Prompt prompt);
  [Async, Throws=SdkError] AuthorizeResult login();
  [Async, Throws=SdkError] UserInfo get_user_info(sequence<string> with_scopes);
  [Async, Throws=SdkError] sequence<Authorization> get_authorizations();
  [Async, Throws=SdkError] void revoke(string authorization_id);
};
interface StoreClient {
  [Async, Throws=SdkError] bytes? get(string key);
  [Async, Throws=SdkError] void set(string key, bytes value, u64? ttl_secs);
  [Async, Throws=SdkError] void delete(string key);
  [Async, Throws=SdkError] KvPage query(string prefix, u32 limit, string? cursor);
  [Async, Throws=SdkError] u64 clear();
  [Async, Throws=SdkError] StoreInfo info();
  [Async, Throws=SdkError] SyncReport sync();
};
dictionary StoreInfo { u64 keys; u64 bytes; u64 limit_bytes; };
interface RequestClient {
  [Async, Throws=SdkError] TrustedRequestResponse send(TrustedRequestOptions options);
};
interface TrackClient {
  [Async, Throws=SdkError] u32 track(LaunchTrackEvent event);
  [Async, Throws=SdkError] u32 track_batch(sequence<LaunchTrackEvent> events);
  [Async, Throws=SdkError] u32 pending_count();
  [Async, Throws=SdkError] TrackFlushResult flush();
};
interface MediaClient {
// @feature(animation) begin
  [Throws=SdkError] AnimationManager animation();
// @feature(animation) end
  [Async, Throws=SdkError] CompressedImage compress_image(CompressImageOptions options);
  [Async, Throws=SdkError] AppVideoTask compress_video(CompressVideoOptions options);
  [Async, Throws=SdkError] AppVideoTask transcode_video(TranscodeVideoOptions options);
  [Throws=SdkError] AppVideoTask video_task(string task_id);
  [Throws=SdkError] AppVideoTask cancel_video_task(string task_id);
};
interface Subscription { void cancel(); };                  // 幂等，任意线程
[Trait, WithForeign] interface EventListener { void on_event(string event_json); };
[Trait, WithForeign] interface SecureStorage {
  [Throws=SdkError] bytes? get(string namespace, string key);
  [Throws=SdkError] void put(string namespace, string key, bytes value);
  [Throws=SdkError] void delete(string namespace, string key);
};
[Trait, WithForeign] interface VirtualPathResolver {
  [Throws=SdkError] string sandbox_root(string app_id);
  [Throws=SdkError] string resolve(string app_id, string virtual_path);
  [Throws=SdkError] string to_virtual(string app_id, string real_path);
};
[Trait, WithForeign] interface PlatformConsentUi {
  void show_consent(ConsentPrompt prompt, ConsentCallback completion);
};
```

**设计选择**：ext 模块不在 Kotlin/Swift 里逐个事件映射到强类型方法，而是 `bridge_invoke(module, event, data_json)` 一个入口，由 Rust 侧 `bridge/` 路由（四端同一份逻辑，满足 `E-FX`）；强类型 `AppSession` 接口给宿主原生代码自用。

应用的动画入口需要编译 `animation`，并由同一个启动票据授予 `media` 和 `animation`。管理器每次访问时核对当前绑定与票据。关闭票据返回 `1302`，解绑返回 `9010`。

```swift
let animation = try appSession.media().animation()
let metadataJSON = try animation.loadAnimationJson(data: lottieBytes, cacheKeyHint: nil)
```

```kotlin
val animation = appSession.media().animation()
val metadataJson = animation.loadAnimationJson(lottieBytes, null)
```

`loadAnimationJson` 接收 Lottie JSON、TGS 或 APNG 的原始字节并返回 JSON 元数据。APNG 的 `format` 为 `apng`，`frame_rate` 为平均值，播放器按文件中每一帧的时长推进。`createPlayerJson` 的 `loop_enabled` 决定是否循环，单次播放在尾帧停止。`renderCurrentFrameJson` 读取当前 RGBA8 画布，`tickVisiblePlayersJson` 返回有变化的画布。`runtimeInfoJson` 可查询 Lottie 和 APNG 后端。

APNG 输入上限为 8 MiB，画布与播放器输出分别不超过 2048 × 2048，最多 1024 帧。每个管理器保留的原始解码画布共用 32 MiB 配额，并优先淘汰未被播放器引用的旧资源。解码支持局部帧、混合和处置，PNG 的独立默认图像不会进入播放序列。 [回归夹具](../../../sdk/core/tests/fixtures/media/apng-variable-delay.png)

### 2.2 udl_filter 推广

共享宿主与基础类型声明位于 `sdk/bindings-ffi/src/api.udl`。IM 独有的类型、监听器、会话与兼容客户端声明位于 `api_im.udl`。共享文件保留 `AppSession` 的绑定方法、配置字段及命名空间入口。`build.rs` 按 `CARGO_FEATURE_*` 校验两份文件各自的标记，编译启用 IM 时将两份接口组合为一个 `OUT_DIR/api.udl`。标记允许不同特性嵌套，须成对闭合，诊断包含对应源文件及行号。`management` 永不出现在原生 UDL。

Swift 和 Kotlin 生成命令使用与本次原生库匹配的 `OUT_DIR/api.udl`。Apple 打包脚本从 Cargo 的构建回执取得各架构接口，核对相同后生成 Swift。各类构建的 ABI 仍以生成文件中的 UniFFI 校验值为准。

## 3. Android（Kotlin）

从仓库根目录运行 `sdk/scripts/build-android.sh`。需要 Android SDK、NDK、JDK 17 和 `jq`。本机默认构建 `arm64-v8a`。发布流水线可用 `--all-abis` 加入 `armeabi-v7a` 和 `x86_64`。

Android 原生库启用 `android,host,im-group,animation`。脚本从同次 Cargo 构建读取 `OUT_DIR/api.udl`，据此生成 Kotlin。Gradle 按本次请求的 ABI 打包 AAR。现有宿主可以在协程中使用平台入口。

```kotlin
val sdk = MpSdkBuilder(config, signer).build()
val appSession = sdk.bindApp(appId, bindOptions)
val im = appSession.im()
```

### Android Keystore 凭据存储

`KeystoreSecureStorage` 在 Android API 23 及以上可用。宿主使用自己的命名空间保存凭据。实现用 AndroidKeyStore 的 AES-GCM 密钥加密，并将密文放入应用的 `noBackupFilesDir`。命名空间与键共同参与认证。读取缺失的键返回 `null`。认证失败和存储错误交由调用方处理。

当前宿主可在 I/O 协程加载已配发的 Wire2 密钥，再通过 `MpConfig` 传入。初始化完成后清理宿主持有的密钥副本。

```kotlin
val storage = KeystoreSecureStorage(context)
val noiseKey = withContext(Dispatchers.IO) {
    checkNotNull(storage.get(deviceNamespace, "wire2-noise-key"))
}
val sdk = try {
    val wire2Config = config.copy(im = MpWire2Config(wireAppRef, noiseKey))
    MpSdkBuilder(wire2Config, signer).use { it.build() }
} finally {
    noiseKey.fill(0)
}
```

凭据配发用 `put(namespace, key, bytes)` 持久化，撤销用 `delete(namespace, key)` 清理。SDK 的 `SecureStorage` 回调通过 `AndroidSecureCredentialStore` 复用这个后端，保留现有 `grants` 记录。

```
platforms/android/
├── mp-sdk/              co.mp:mp-sdk          UniFFI 生成代码 + jniLibs(arm64-v8a, armeabi-v7a, x86_64) + KeystoreSecureStorage + MediaCodecProcessor + ConsentActivity(UI Kit)
└── mp-sdk-dimina/       co.mp:mp-sdk-dimina   MpPlatform、MpExtModule、DiminaPathResolver；compileOnly 依赖 dimina
```

```kotlin
object MpPlatform {
    lateinit var sdk: MpSdk; private set
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val main = Handler(Looper.getMainLooper())
    val MODULES = listOf("MPAuth","MPFile","MPMedia","MPStore","MPRequest","MPUpdate","MPIM","MPP2P")
    val BRIDGE_EVENTS: List<String> = BridgeEvents.ALL      // 限定名 "<Module>.<event>"，由 sdk/tests/bridge-fixtures 生成（四端同一份）

    suspend fun init(ctx: Context, cfg: MpConfig) {
        sdk = MpSdkBuilder(cfg).apply {
            setSecureStorage(AndroidSecureCredentialStore(ctx))
            setConsentUi(ActivityConsentUi(ctx))
            setMediaProcessor(MediaCodecProcessor(ctx))
            setPathResolver(DiminaPathResolver(ctx))
        }.build()                                     // suspend，不阻塞主线程
    }

    fun registerExtModules(d: Dimina) {
        val compiled = sdk.readiness().modules        // 未编译的 feature 不注册
        MODULES.filter { it in compiled }.forEach { d.registerExtModule(it, MpExtModule(it)) }
    }

    /** 宿主唯一的启动入口（R27、R28）。返回 false 表示被 launch.check 拒绝。 */
    suspend fun startMiniProgram(act: Activity, appId: String, name: String, scene: Int, entry: String? = null): Boolean {
        val plan = sdk.prepareLaunch(appId)
        if (!plan.allowed) {
            if (plan.action == "uninstall") Dimina.getInstance().uninstallMiniProgram(appId)
            return false
        }
        val path = "${entry ?: plan.entryPath}?__mpt=${plan.ticket}"          // Android 票据经 MiniProgram.path 到达 getLaunchOptionsSync().query
        val mp = MiniProgram(appId = appId, name = name, path = path,
            updateManifestUrl = plan.manifestUrl!!, scene = scene)             // URL 只含 mt、lang（R26）
        withContext(Dispatchers.Main) { Dimina.getInstance().startMiniProgram(act, mp) }
        return true
    }

    /** 交叉校验：限定事件名作为“标准 API”注册，dimina 先于 ext 路由命中，handleAction 带 appId（R28） */
    fun registerAppIdProbes() {
        val compiled = sdk.readiness().modules
        BRIDGE_EVENTS.filter { it.substringBefore('.') in compiled }.forEach { name ->
            MiniApp.getInstance().registerApi(object : BaseApiHandler(name) {
                override fun handleAction(appId: String, params: JSONObject, cb: ApiCallback) = dispatch(appId, name, params, cb)
            })
        }
    }

    private class MpExtModule(private val module: String) : ExtModuleHandler {   // 全局单例（dimina Android 行为）
        override fun handle(event: String, data: JSONObject, callback: ExtCallback): Runnable? {
            if (event == "onEvent") {                 // extOnBridge：data 恒为空；只收事件（R29）
                val sub = sdk.bridgeSubscribe(module, TicketBook.lastWatched(module), object : EventListener {
                    override fun onEvent(eventJson: String) { main.post { callback.onSuccess(JSONObject(eventJson)) } }
                })
                return Runnable { sub.cancel() }
            }
            if (event.endsWith(".watch")) TicketBook.rememberWatch(module, data)   // 记下 ticket，供随后的 onEvent 归属
            scope.launch {
                try {
                    val out = sdk.bridgeInvoke(module, event, data.toString())   // Rust 侧校验 __mp.ticket（ext-bridge-protocol §4）
                    main.post { callback.onSuccess(JSONObject(out)) }
                } catch (e: SdkException) {
                    main.post { callback.onFail(e.toBridgeFail(event)) }
                }
            }
            return null                               // handler 立即返回
        }
    }
}
fun SdkException.toBridgeFail(ev: String) = JSONObject().apply {   // ev 已是限定名 <Module>.<event>
    put("errCode", code); put("code", code); put("error_key", errorKey)
    put("errMsg", "$ev:fail ${shortReason}"); put("request_id", requestId); put("retryable", retryable)
    detailsJson?.let { put("details", JSONObject(it)) }
}
```

`TicketBook.lastWatched` 取该 module 最近一次成功 `watch` 的票据；Android 订阅 key 含 appId（`ExtSubscriptionKey`），原生只把该票据名下的 sub 推给此回调。`registerAppIdProbes` 的 `dispatch` 与 ext 路径共用 `bridgeInvoke`，并额外调用 `verifyLaunchTicket(ticket, appId)`；dimina 路由命中标准 API 时 ext 处理器不会再收到同一调用。

## 4. iOS（Swift）

```
platforms/ios/
├── MpSdk.xcframework            UniFFI 静态库
├── Sources/MpSdk/              UniFFI Swift 源文件和 iOS 封装
└── Sources/MpSdkDimina/        Dimina 宿主桥
```

将 `Sources/MpSdkDimina` 加入宿主 target，链接启用 `host` 的 `MpSdk` 和 Dimina 核心产品。宿主保存初始化返回的 SDK 和当前启动句柄。 [宿主桥源码](../../../sdk/platforms/ios/Sources/MpSdkDimina/MpPlatform.swift) [启动源码](../../../sdk/platforms/ios/Sources/MpSdkDimina/MpMiniProgramLaunch.swift)

```swift
let sdk = try await MpPlatform.initialize(config: config, signer: deviceSigner)
let publishedLaunch = try await MpPlatform.startMiniProgram(
    sdk: sdk, appId: appID, appName: appName, navigationController: navigationController
)
// 在容器退栈后由宿主回调，或在主动关闭时调用 try await publishedLaunch.close()。
try publishedLaunch.containerDidClose()
```

`startMiniProgram` 以 SDK 签发的规范 App ID 构建 `DMPAppConfig`，设置 `updateManifestUrl`，并从 `DMPLaunchConfig` 传入入口、场景和启动票据。拒绝时抛出 `MpLaunchRefused`，携带 `9018`、`sdk.launch_refused`、原因及动作。`uninstall` 使用 SDK 解析的规范 ID 清除安装包，保留持久用户数据。卸载异常保存在 `uninstallError`，供宿主诊断和重试。启动失败时释放本次票据。DiminaKit v1.8.0 的胶囊关闭会先将 UI 退栈，宿主在回到承载页时调用 `containerDidClose()` 清理票据及保留的运行时。发布配置使用 DiminaKit 的 Release 构建，避免其 DEBUG 诊断记录清单地址或桥请求。

`registerExtModules` 从 `readinessJson` 读取编译出的模块。每次一次性调用在 `Task.detached` 中进入 `bridgeInvokeWithDetails`，并在 `MainActor` 通过 DiminaKit 回调。Swift 将 SDK 返回的 JSON 对象转换成 `DMPMap`，结构化拒绝保留 `code`、`error_key`、`request_id`、`retryable` 和 `details`。

DiminaKit v1.8.0 的公开 `DMPMap` 支持按键读取。启动参数 `__mpTransport=dimina-ios` 让公开 JS SDK 将完整请求放入 `data.request`，Swift 读取该字典后用 `JSONSerialization` 序列化。原有的扁平请求格式继续适用于未选择该传输方式的调用方。 [DiminaKit v1.8.0](https://github.com/didi/dimina/releases/tag/v1.8.0)

全局扩展回调提供模块事件和请求数据。一次性调用使用 Rust 校验已登记票据及其 App 绑定。v1.8.0 的 `extOnBridge` 传给回调的是空映射，iOS 在 `MpPlatform.startMiniProgram` 生成私有 `__mpStream`，随启动查询传给 JS。JS 在 `watch` 成功后以 `onEvent_<标识>` 注册，Swift 按该标识查找原生 SDK 实例、票据、appId，经原生桥挂载监听。关闭时撤销路由，Dimina 的取消闭包释放监听。F7 8.3 跟踪完整 fixture 与性能验收。 [iOS 一次性桥回执](../../gates/evidence/f7-local-ios-dimina-bridge/receipt.json)

在 macOS 可将 [Swift 桥错误探针](../../../sdk/bindings-ffi/tests/bridge_failure_probe.swift) 与同一 `--no-default-features --features host` 构建生成的 `MpSdk.swift` 和原生静态库链接。运行时传入 `sdk/tests/bridge-fixtures/catalog.json`，比较实际 FFI 返回的桥错误和共享样本。 [原生错误回执](../../gates/evidence/f7-local-native-bridge-errors-396382fa/receipt.json)

## 5. Web（wasm-bindgen）

启用 `animation` 的 Web SDK 导出 `WasmAnimationManager`。APNG 的画布由 Rust 解码，可直接读取首帧或按内置时序推进。Lottie 可继续使用宿主注册的 JavaScript 渲染适配器。 [WASM 回归](../../../sdk/bindings-wasm/tests/animation_apng_test.rs)

```ts
const animation = new WasmAnimationManager()
const asset = await animation.loadAnimation(apngBytes, undefined)
const player = await animation.createPlayer(asset.asset_id, {
  width: 0, height: 0, loop_enabled: true, speed: 1,
  initially_visible: true, autoplay: true
})
const firstFrame = animation.renderCurrentFrame(player.player_id)
const updates = await animation.tickVisiblePlayers(50n)
```

`mp-sdk-wasm` 默认构建平台 Web 宿主，包含 `MpSdk`、`WasmAppSession`、启动和 `MPUpdate`，使用浏览器 IndexedDB。启用 `client-storage-indexeddb` 后可通过 `AppSession.im()` 使用当前应用的 IM 会话与持久发件箱。该构建也支持通过 `MessagingClient.forWire2(apiEndpoint)` 创建独立的 IM 客户端，随后配置受权 Wire2 凭据。控制台构建规划见 `console-sdk.md` §9。

```sh
wasm-pack build sdk/bindings-wasm --target web -- --locked
wasm-pack build sdk/bindings-wasm --target web -- --locked --features client-storage-indexeddb
```

标准包的 JavaScript 和 TypeScript 声明由同一次 `wasm-bindgen` 生成。旧 `SdkClient`、`AuthManager` 与历史文件接口通过显式 `legacy-client` 构建供现有调用方迁移。 [Web SDK 构建与兼容用法](../../../sdk/bindings-wasm/README.md)

macOS 上使用 LLVM `llvm-ar` 归档 `ring` 的 WASM 对象。若曾用 Apple `ar` 生成缓存，按构建记录清理该依赖后重试。 [构建记录](../../bugfix/BugFix-20261128-wasm-host-browser.md)

`MpSdk.create` 接收 `HostConfiguration` 和 `HostDevicePorts`。由可信宿主提供 `hostKey`、`hostSecret`、`baseUrl`、`storageRoot`、`deviceId` 以及可选 `authIssuer`。`storageRoot` 是单段 IndexedDB 命名空间。`devicePublicKey` 是 32 字节 Ed25519 公钥。`signDevice` 接收待签字节，同步或异步返回 64 字节签名。签名回调可直接使用宿主保管的不可导出 `CryptoKey`。

### Web 映射账号

在 `MpSdk.create` 或 `createMiniProgramWebHost` 的设备端口中传入 `hostUserTokenProvider`。有效票据调用 `sdk.bindApp(appId, ticket)` 时同步读取缓存。缓存未就绪时返回 9011，宿主取得令牌后可重试。应用桥只接收授权结果及稳定的错误码。

```ts
import type { HostUserTokenProvider } from './pkg/mp_sdk_wasm.js'

const hostUserTokenProvider: HostUserTokenProvider = {
  currentToken() {
    return accountStore.cachedHostToken()
  },
  async requestRefresh() {
    const newToken = await accountStore.refreshHostToken()
    if (hasBoundApp()) {
      await sdk.updateHostUserToken(newToken)
    }
  },
}
```

`accountStore` 由可信宿主提供，刷新应更新其内存缓存。`hasBoundApp()` 由宿主根据已成功返回且仍在使用的应用会话维护。请求刷新时的 `reason` 为 `'rejected'`，SDK 发出通知后继续完成当前调用，由宿主决定后续重试。若首次绑定尚未成功，刷新缓存后重试 `bindApp`。已绑定会话用 `updateHostUserToken` 续期。同账号续期后原应用票据仍可使用。显式传给 `bindApp` 的令牌优先于缓存。平台原生账户模式不接受映射账号端口。

### Web 原生账号

受信 Web 宿主设置 `nativeAccount: true`，每个 SDK 实例创建并复用一个 `createNativeAppBinder`。这个入口先验证票据并尝试绑定。SDK 返回 9011 时，默认在宿主文档打开登录弹窗。弹窗支持邮箱或国际格式手机号、注册、口令登录与验证码登录。登录成功后用原票据继续绑定。宿主已经登录时直接复用设备会话。

```ts
import { createNativeAppBinder } from '@mp/host-web'

const bindNativeApp = createNativeAppBinder(sdk)
const launch = await sdk.prepareLaunch(appId)
if (launch.allowed && launch.ticket) {
  const session = await bindNativeApp(appId, launch.ticket, viewAbortSignal)
  // 宿主持有会话，退出时调用 sdk.onHostLogout() 并释放句柄。
}
```

取消登录返回 9003。若 Auth 在弹窗关闭后才接受登录，宿主先撤销新设备会话，再结束绑定请求。每个绑定入口串行处理同一 SDK 的请求，避免并发弹窗和会话切换。可选的第二个参数用于接入自有受信登录界面，它须在认证成功后返回 `true`，并撤销取消后才成功的登录。弹窗、凭据和设备会话由受信宿主管理。小程序桥不暴露这三个原生账号操作，匿名启动仍通过 `startMiniProgram`。

自有宿主界面可调用生成的 WASM 入口。`requestNativeOtp` 返回验证码有效秒数，注册与登录返回平台用户引用。成功后 SDK 持有已绑定设备会话，可用已验证的启动票据调用 `sdk.bindApp(appId, ticket)`。

```ts
const expiresIn = await sdk.requestNativeOtp(email, 'register')
// 宿主在有效期内收集用户键入的验证码。
const userRef = await sdk.registerNativeAccount(email, 'email', password, otp)
```

已有账号用 `sdk.loginNativeAccount(email, { password })` 登录。若错误的 `code` 为 `1104`，用 `requestNativeOtp(email, 'login')` 发码，再用 `loginNativeAccount(email, { otp })` 提交验证码。错误码 `1005` 表示操作受限流约束。登录允许且仅允许一种证明。原生账号入口只在宿主持有的 `MpSdk` 上提供。`onHostLogout()` 清除设备授权并使旧应用会话失效。

### Web IM

启用 IM 的 WASM 产物通过已绑定的 `WasmAppSession.im()` 打开 PLAIN 私聊。宿主使用 `subscribeImMessages` 接收已提交的消息。订阅沿用同一应用票据，允许断线后重连。保留每次发送的 UUIDv7，可查询发件箱状态或安全重试同一条消息。用户 ID、会话位置和 PTS 以十进制字符串传递。

```ts
const subscription = session.subscribeImMessages(event => {
  if (event.kind === 'message') renderMessage(event)
  else refreshHistory()
})
const im = await session.im()
await im.send(conversation, clientMessageUuidV7, '你好')
const sendStatus = await im.sendStatus(clientMessageUuidV7)
const history = await im.history(conversation, { limit: 20 })
```

`conversation` 使用当前 IM 用户参与的 `dm:<low>:<high>`。通过 `im.userId()` 读取当前账号 ID，通过 `session.readiness().connection` 读取连接状态。需要恢复连接时再次调用 `session.im()`。宿主卸载时释放订阅和外部句柄。

虚拟文件前缀默认是 `difile://`。需要自定义时，将同一个值（例如 `appfiles://`）传给 WASM 的 `config.virtualFilePrefix` 和 dimina 的 `containerOptions.virtualFilePrefix`。使用 Rust SDK 的原生宿主通过 `MpSdkBuilder::virtual_file_prefix("appfiles://")` 接入同一个 dimina 前缀。

```ts
import init, { MpSdk, type HostConfiguration } from './pkg/mp_sdk_wasm.js'

export async function createHost(config: HostConfiguration, publicKey: Uint8Array, privateKey: CryptoKey) {
  await init()
  return MpSdk.create(config, {
    devicePublicKey: publicKey,
    async signDevice(input) {
      return new Uint8Array(await crypto.subtle.sign('Ed25519', privateKey, input))
    },
  })
}

export async function watchLaunch(sdk: MpSdk, appId: string, rid: string, hostUserToken: string) {
  const plan = await sdk.prepareLaunch(appId)
  if (!plan.allowed || !plan.ticket) return

  const ticket = plan.ticket
  sdk.verifyLaunchTicket(ticket, appId)
  const app = await sdk.bindApp(appId, ticket, hostUserToken)
  const envelope = JSON.stringify({ __mp: { v: 1, appId, ticket, rid } })
  await sdk.bridgeInvoke('MPUpdate', 'MPUpdate.watch', envelope, appId)
  const subscription = sdk.bridgeSubscribe('MPUpdate', ticket, json => {
    const packet = JSON.parse(json)
    if (packet.type === 'event') renderReadiness(packet.payload.vector)
    if (packet.type === 'end') subscription.free()
  }, appId)
  return { app, close: () => sdk.closeLaunchTicket(ticket, appId) }
}
```

`rid` 由宿主提供 UUIDv7。`bridgeInvoke` 返回 JSON 字符串，失败抛出桥协议结构化出参。`bridgeSubscribe` 的回调收到 `event` 和 `end` JSON 包。关闭容器时调用 `closeLaunchTicket`，提前停止接收时调用订阅的 `cancel()`。提供 `platformAppId` 时，应取自可信容器上下文。`shutdown()` 关闭当前 WASM 句柄及其回调。启用 IM 的构建接受 `im.wireAppRef` 和 32 字节 `im.noisePrivateKey`，绑定后可 `await app.connectIm()` 并通过 `app.readiness()` 或桥订阅观察同步。

`@mp/host-web` 加载生成的 WASM，从 `compiledBridgeModules()` 取得模块，通过 dimina `apis` 和 `extModules` 选项在首次启动前注册生成事件目录。Web 只注册可用的 Web 模块。每次调用从真实 `MiniApp` 上取得 appId，订阅通过同一个实例解析当前启动票据。

```ts
import { createContainer } from '@dimina/fe-container-sdk'
import { createMiniProgramWebHost } from '@mp/host-web'

const host = await createMiniProgramWebHost({
  loadWasm: () => import('./pkg/mp_sdk_wasm.js'),
  config,
  ports,
  createContainer,
  containerOptions: { mount },
})
await host.startMiniProgram(appId, 'pages/index?source=home')
```

`startMiniProgram` 读取 `prepareLaunch` 返回的规范 appId，以原 URL 请求只带 `mt` 和 `lang` 的清单，校验 `data.appId`，将 `data.webBaseUrl` 交给 dimina。允许时把 `__mpt` 注入启动路径。同 appId 换票时销毁旧视图，容器销毁时通过 dimina 的清理回调撤销票据。为保护票据，启动宿主关闭 dimina 的地址栏和分享链接同步。拒绝启动时，宿主调用收到 `LaunchRefused`，包含 `code=9018`、`error_key=sdk.launch_refused`、`details.reason` 和 `details.action`。`uninstall` 时清除对应的持久清单记录及旧版 `sessionStorage` 记录。dimina 调用 `extOffBridge` 或销毁容器时释放 WASM 订阅。 [浏览器验收命令](../../../sdk/platforms/web/README.md)

Web IM 宿主为每个账号配置一个 `MessagingClient` 实例。使用宿主签发的 Wire2 授权后，调用 `registerPushToken` 登记或替换系统令牌。宿主退出调用 `onHostLogout`，先解绑当前账号再撤销授权。另一个账号继续使用自己的 Wire2 连接。

```ts
import { AuthManager, ImPushTokenProvider, MessagingClient } from '@mp/sdk-wasm/web'

const im = new MessagingClient(endpoint, new AuthManager(endpoint))
await im.configure_protocol_runtime_with_app_id(userId, authJson, endpoint, appId)
await im.registerPushToken(ImPushTokenProvider.Fcm, deviceToken)
await im.onHostLogout()
```

## 6. Harmony（C ABI → NAPI → ArkTS）

```
bindings-harmony/
├── (sdk/c-abi-core)      [参: acp/sdk/bindings-ffi/src/dart_c_abi.rs 模式] extern "C"，JSON 入出，句柄为不透明指针；与 Dart 共用（§7）
├── include/mp_sdk.h      cbindgen 生成（scripts/check-header.sh 校验漂移）
├── napi/mp_sdk_napi.cpp  NAPI 模块 libmp_sdk_napi.so
└── ets/                  MpSdk.ets、MpExtModules.ets、HarmonySecureStorage.ets（Asset Store Kit）、AVCodecProcessor.ets
```

```c
/* include/mp_sdk.h（2026-11-02 与实现对齐：前缀 mp_sdk_ffi_，与 Dart 共用同一套 C ABI，§7） */
typedef struct MpSdkHandle MpSdkHandle;
typedef void (*mp_result_cb)(uint64_t req_id, int32_t code, const char* json, void* user);   // code=0 成功
typedef void (*mp_event_cb)(uint64_t sub_id, const char* json, void* user);
typedef int32_t (*mp_port_cb)(const char* port, const char* req_json, char** resp_json, void* user); // 宿主 Port 同步回调（SecureStorage/PathResolver）
MpSdkHandle* mp_sdk_ffi_create(const char* config_json, mp_port_cb ports, void* user, char** err_json);
void     mp_sdk_ffi_free(MpSdkHandle*);
// platform_app_id：宿主注册时已知的 appId（Harmony 闭包、Android registerApi），与票据中的 appId 交叉校验（R28），可为 NULL
void     mp_sdk_ffi_bridge_invoke(MpSdkHandle*, uint64_t req_id, const char* module, const char* event, const char* data_json, const char* platform_app_id, mp_result_cb cb, void* user);
uint64_t mp_sdk_ffi_bridge_subscribe(MpSdkHandle*, const char* module, const char* ticket, mp_event_cb cb, void* user);
void     mp_sdk_ffi_unsubscribe(MpSdkHandle*, uint64_t sub_id);                                                // 幂等
void     mp_sdk_ffi_prepare_launch(MpSdkHandle*, uint64_t req_id, const char* app_id, mp_result_cb cb, void* user);   // → LaunchPlan JSON
int32_t  mp_sdk_ffi_verify_launch_ticket(MpSdkHandle*, const char* ticket, const char* app_id);                    // 0 或 1302
char*    mp_sdk_ffi_ticket_of(MpSdkHandle*, const char* app_id);   // 该 appId 当前的启动票据，宿主写入 __mpt；无则 NULL
char*    mp_sdk_ffi_readiness_json(MpSdkHandle*);                  // 含 modules 字段（ArkTS readiness().modules）
void     mp_sdk_ffi_shutdown(MpSdkHandle*, mp_result_cb cb, void* user);   // 回调的 req_id 为 0
void     mp_sdk_ffi_free_string(char*);
// Port 回调的 *resp_json 由宿主 malloc 分配、SDK free 释放
```

- 回调在 SDK runtime 线程触发；NAPI 层用 `napi_create_threadsafe_function`（每个 Promise / 订阅一个 TSFN，或全局一个 TSFN + req_id 表），`napi_call_threadsafe_function(…, napi_tsfn_nonblocking)` 投递到 ArkTS 线程后 `napi_resolve_deferred`。
- Port（SecureStorage）需要 ArkTS 侧实现：Rust 调 `mp_port_cb` 时 NAPI 用 `napi_call_threadsafe_function(…, napi_tsfn_blocking)` + `std::promise` 等 ArkTS 返回——**只允许在 SDK runtime 的 blocking 线程池中调用**，禁止在 ArkTS 线程上同步等待，避免死锁。
- ArkTS 包装：

```ts
// ets/MpExtModules.ets
export function registerMpExtModules(app: DMPApp, sdk: MpSdk, launchTicket?: string): void {
  for (const m of sdk.readiness().modules) {
    app.registerExtModule(m, (event: string, data: DMPMap, cb: DMPExtCallback) => {
      const appId = app.appConfig.appId      // 每次用本容器的当前配置交叉校验（R28）
      if (event === 'onEvent') {
        const ticket = launchTicket ?? sdk.ticketOf(appId)
        if (launchTicket !== undefined && sdk.verifyLaunchTicket(ticket, appId) !== 0) return null
        const id = sdk.bridgeSubscribe(m, ticket, (j: string) => cb.onSuccess(toDMPMap(j)))
        return () => sdk.unsubscribe(id)
      }
      const json = toJsonString(data)
      sdk.bridgeInvoke(m, event, json, appId)   // Harmony 注册时已知 appId，Rust 侧与 __mp.appId 比对
        .then((j: string) => cb.onSuccess(toDMPMap(j)))
        .catch((e: MpBridgeError) => cb.onFail(toDMPMap(e.failJson)))
      return undefined
    })
  }
}
```

经 `DMPApp.registerExtModule`（DMPApp.ets:694）注册，由 `DMPContainerBridgesModuleExt.handleExtBridge` 分发。Dimina 1.8.0 的 `DMPMap` 通过 `toMap().keys()` 枚举键。包装使用 `get`、`set` 和标准 JSON，嵌套对象、数组和空值保持原形。宿主创建 `DMPApp` 后、`launch` 前调用 `registerMpExtModules`，票据写入 `DMPLaunchConfig.query['__mpt']`。目标 ABI 为 `arm64-v8a` 和 `x86_64`，对应 Rust target `aarch64-unknown-linux-ohos` 和 `x86_64-unknown-linux-ohos`。


### 发布小程序启动

宿主按 Dimina 示例初始化 `DMPApp` 的窗口上下文，然后将同一 `MpSdk` 的 `prepareLaunch`、`verifyLaunchTicket` 和 `closeLaunchTicket` 接到 `MpLaunchSdk` 接口。接入回调负责初始化路由并注册当前 `DMPApp` 的扩展。 [ArkTS 启动包装](../../../sdk/bindings-harmony/ets/MpMiniProgramHost.ets)

```ts
const host = new MpMiniProgramHost(launchSdk, (app: DMPApp, ticket: string): void => {
  app.router.init(pageInfos)
  registerMpExtModules(app, sdk, ticket)
})
const launch = await host.startMiniProgram(context, appSelector, appName)
// 主动退出当前页面时调用 await launch.close()
// 胶囊关闭或宿主导航脱离后调用 await launch.containerDidClose()
```

包装用 SDK 返回的规范 App ID 创建应用。`appWithConfig` 的诊断会序列化创建参数，清单 URL 在应用创建及扩展注册后写入其仍由包加载器读取的 `appConfig`。入口与 `DMPMap` 票据随 `startDimina` 到达底层 `launch`，等待 `DMPLaunchConfig.completion` 确认展示。宿主使用 Release 配置运行，Dimina 1.8.0 的调试通道还可能序列化桥消息，完整脱敏由设备日志验收。

`LaunchRefused` 携带 `9018`、`sdk.launch_refused` 和 `details.reason`、`details.action`。`uninstall` 按规范 App ID 删除包并保留本地用户数据，`uninstallFailed` 反映卸载失败或缺少规范 ID。经包装调用的安装、卸载和退出使用同一条 Promise 队列。Dimina 胶囊可隐藏界面并保留运行时，宿主在路由返回后通过原启动句柄撤销确切票据并销毁该运行时。更换启动句柄后，迟到的旧关闭不会撤销新票据。

```sh
DIMINA_HARMONY_ROOT="$dimina_1_8_0/harmony/dimina" TSC="$tsc" \
  node --test sdk/bindings-harmony/napi/tests/mini-program-launch.mjs
```

本机合同用 Dimina 1.8.0 的实际配置类和 `DMPMap`，用设备边界夹具核对启动完成、关闭与包操作并发。真实 Harmony NEXT 启动与包装仍需验收。 [启动包装回执](../../gates/evidence/f7-local-harmony-launch-wrapper/receipt.json)

签名下架合同在真实分发和 Docker PostgreSQL 上验证 `delisted/keep`。已登记实例断线时，SDK 从本地缓存读取拒绝。重新打开 SDK 后，设备登记连接中断也会使用持久化拒绝。别名和规范 App ID 返回同一错误，并且不触发容器创建和卸载。 [本机 E-HOST-02 回执](../../gates/evidence/f7-local-harmony-delisted/receipt.json)

### 真实平台内核的原生构建

使用 `MP_HARMONY_KERNEL=real bash sdk/bindings-harmony/scripts/build-ohos.sh` 构建 arm64-v8a 与 x86_64 的 NAPI 库。真实模式使用同一份 C ABI，创建实例后通过 `mp-sdk-core` 执行设备登记、启动检查、桥调用及订阅。需要保留 F7 G2 骨架构建时，使用默认的 mock 模式。

真实模式的创建设备配置需要 `base_url`、`host_key`、`host_secret`、`storage_root`、`device_id` 及 `device_public_key_b64`。支持可选的 `auth_issuer`、`locale` 和 `virtual_file_prefix`。密钥由宿主配置加载，创建日志只记录是否有宿主 Port。

需要更新清单令牌时，SDK 在阻塞工作线程调用 `device.sign`。请求为 `{"message_b64":"…"}`，返回 `{"signature_b64":"…"}`。两者都使用无填充 base64url，签名是 64 字节 Ed25519 原始值。宿主持有签名私钥，并保留 Port 上下文直到句柄已释放且已接受的 Port 操作结束。

```sh
cargo test -p mp-sdk-harmony --no-default-features --features real-kernel
CARGO_NET_OFFLINE=true bash sdk/bindings-harmony/scripts/check-header.sh
```

本机 C ABI 合同使用实际 SDK 和回环分发服务，验证清单签名、应用 ID 校验、授权订阅与关闭。 [本机验收回执](../../gates/evidence/f7-local-harmony-real-kernel-d8f7f510/receipt.json)

ArkTS 宿主通过 `MpSdk.createPlatform(config, signer)` 传入 `PlatformMpConfig` 与 `PlatformDeviceSigner`。签名器的 `signDevice(messageB64)` 用宿主已经登记的 Ed25519 密钥签名并返回 Promise。NAPI 在 ArkTS 线程登记履约和拒绝处理器，SDK 工作线程仍遵循原有的 Port 超时。关闭实例会结束该实例正在等候的 Port 请求，迟到的 Promise 结果会被丢弃。

```sh
cargo build -p mp-sdk-harmony --no-default-features --features real-kernel
TSC="$PWD/sdk/platforms/web/node_modules/.bin/tsc" \
  bash sdk/bindings-harmony/scripts/test-napi-async-port.sh \
  "${CARGO_TARGET_DIR:-target}/debug/libmp_sdk_harmony.a"
```

该 macOS 测试用 Node 加载 NAPI 和真实 SDK，对回环分发服务校验异步签名及错误码。指定 `TSC` 时同时执行 ArkTS 包装的 TypeScript 兼容性核对和 Node 联测。Harmony 宿主的系统密钥实现、ArkTS/Hvigor 编译和设备运行独立验收。 [异步签名回执](../../gates/evidence/f7-local-harmony-async-port-fa5c74fb/receipt.json)

为同一条命令同时设置 `DIMINA_HARMONY_ROOT` 和 `TSC` 可运行扩展注册联测。`DIMINA_HARMONY_ROOT` 指向 Dimina 1.8.0 源码中的 `harmony/dimina` 目录。联测用该版本的公开 `DMPMap`、应用模块生命周期和扩展派发，连接真实 NAPI 及 Rust SDK，验证嵌套值与两份独立 App 配置。真实 `DMPApp` 及设备 BD-03 由 Harmony 工具链验收。 [扩展注册回执](../../gates/evidence/f7-local-harmony-ext-registration-a5883176/receipt.json)

### 宿主账号绑定

取得允许启动的 `plan` 后，宿主可绑定当前已登录的账号。Rust 校验本次启动票据，由已登记的 Ed25519 密钥签发设备证明。返回的 `AppSession` 通过本机句柄读取账号和就绪状态。调用 `closeLaunchTicket` 只终止给定容器，`unbindApp` 解除应用的所有绑定，`onHostLogout` 撤销当前宿主账号的绑定和票据。

```ts
const session = await sdk.bindApp(plan.app_id, {
  launchTicket: plan.ticket,
  hostUserToken: currentHostUserToken,
});
const account = session.userRef();
const status = session.readiness();
sdk.closeLaunchTicket(plan.ticket, plan.app_id);
```

设置 `MP_TEST_HARMONY_APPS=1` 和 `TSC` 后，`test-napi-async-port.sh` 会用实际包装代码跑本机账号绑定合同。 [验收回执](../../gates/evidence/f7-local-harmony-app-session-8f7744f9/receipt.json)

设置 `MP_TEST_HARMONY_PUBLISHED=1` 可对同一宿主包装跑真实分发冒烟。用本机种子工具发布示例包，并提供与 [原生发布夹具](../../../examples/host-demo/ios/README.md) 一致的 `MP_TEST_BR11_*` 环境。测试用 Harmony 设备签名请求，直接通过本机 NAPI 核对清单入口、包摘要、桥元数据及上报入库。 [分发回执](../../gates/evidence/f7-local-harmony-published-smoke/receipt.json)

#### Harmony 原生账号

在受信宿主的 `PlatformMpConfig` 中设置 `native_account: true`。宿主使用 `requestNativeOtp` 获取注册或登录验证码的有效秒数，调用 `registerNativeAccount` 或 `loginNativeAccount` 获取平台用户引用。登录证明只能指定 `password` 或 `otp` 之一。匿名设备用有效票据绑定时报 9011，认证后可用同一张票据重试 `bindApp`。

`createPlatform(config, signer, storage, paths, consent)` 的最后一个参数可接入受信宿主的 `PlatformConsentUi`。宿主收到 `auth.consent` 的应用名称及范围说明后显示提示，返回拒绝或本次显示范围的子集。已绑定的 `AppSession.imWithConsent()` 仅在需要授权时展示提示，用户拒绝返回 9003。宿主继续使用 `onHostLogout()` 撤销设备和应用绑定。这些账号操作属于宿主 SDK，不经小程序桥调用。 [本机联调和复验](../../handoff/TASK-SNAPSHOT-2026-12-03-f6-harmony-native-wire2.md)

### 宿主私聊

`mp-sdk-harmony` 的 `im` 特性启用 Rust 的应用会话 IM。构建 OHOS 库时选 `MP_HARMONY_KERNEL=real-im`。常规 `real` 切片遇到非空 IM 配置返回 9012，并且依赖图无 `mp-im-protocol`。IM 切片的 `PlatformMpConfig.im` 由宿主提供 `app_ref` 和 32 字节 X25519 私钥的无填充 base64url，可用 `expected_gateway` 核对 Auth 签发的 WSS 地址。已有 Ed25519 设备签名端口参与凭据交换。

```ts
const subscription = session.subscribeImMessages((event) => renderImEvent(event));
const im = await session.im();
await im.send(conversation, clientMessageId, text);
const sendStatus = await im.sendStatus(clientMessageId);
const page = await im.history(conversation, 50);
const readiness = session.readiness();
subscription.cancel();
```

发送沿用当前应用会话的持久发件箱和 UUIDv7 幂等键。退出、解绑和关闭启动票据会使相应句柄失效。网络中断或调用 `disconnect()` 后，可在同一个 `AppSession` 上再次调用 `im()`。消息订阅跟随应用会话并可跨重连，序号和用户 ID 以十进制字符串返回。共享 `MPIM` 事件和能力校验沿用 Rust 的编译目录。

通过 `MP_TEST_HARMONY_WSS_TEST` 指向编译好的 `im_platform_device_id_postgres_test` 可在 Node 跑真实 Auth 与 Wire2 双宿主合同。测试需要本机隔离 `TEST_DATABASE_URL`，同时设置 `TSC` 和 `MP_TEST_HARMONY_APPS=1`。 [Wire2 回执](../../gates/evidence/f7-local-harmony-wire2-2c714f4d/receipt.json)

Harmony 宿主从系统 Push Kit 获取 token 后，通过当前应用绑定的 `AppImClient.registerPushToken(ImPushTokenProvider.Harmony, token)` 登记或轮换。登出由 SDK 注销当前设备登记。系统通知点击携带 `session_ref` 时，宿主应先恢复 IM 连接并等待 `caught_up`，再用 `resolvePrivatePushPeer(sessionRef)` 获取当前账号可访问的对端。成功时返回保留完整精度的十进制字符串，未知引用返回 `null`，错误种类或失效会话会拒绝调用。

```typescript
const client = await appSession.im()
await client.registerPushToken(ImPushTokenProvider.Harmony, systemToken)
// After IM readiness reaches caught_up, resolve the reference from the tapped notification.
const peerId: string | null = await client.resolvePrivatePushPeer(sessionRef)
```

Harmony 演示可通过 `stage-demo.py` 组装独立 `@mp/sdk` HAR、`@mp/sdk-dimina` HAR 和 ArkUI 宿主。设置 `MP_TEST_HARMONY_DEMO=1` 可让上述本机 Wire2 合同使用演示控制器。 [Harmony 宿主演示](../../../examples/host-demo/harmony/README.md)

### 宿主 P2P

`MP_HARMONY_KERNEL=real-p2p-iroh` 为 Harmony 构建透过同一 AppSession 授权和 Wire2 运行态的原生切片。应用需要当前票据的 `p2p` 能力。常规 `real-im` 切片调用 `AppSession.p2p()` 返回 9012。已启用切片遇到缺少批准能力的票据返回 3004。

```ts
const p2p = await appSession.p2p();
await p2p.listen();
const peer = (await p2p.discover())[0];
const link = await p2p.connect(peer.id);
const receipt = await link.send(ciphertextBase64);
const batch = await p2p.mailboxSync(10);
const items = batch.items();
// 处理 items 后确认这一批。
await batch.acknowledge();
await link.close();
```

`onPeer` 提供可取消的已发现和离开事件。直连收发只传递 1 至 65536 字节的不透明密文，使用标准 Base64 穿过 NAPI。64 位账号与设备 ID 保持十进制字符串。发送结果以 `sent` 或 `queued` 表示实际路由。邮箱拉取保留当前批次，另一次拉取会替换旧确认句柄。绑定退出或关闭确切票据时清理该会话的连接、订阅与批次。

按宿主演示文档准备本机 PostgreSQL、Auth 和 Wire2，设置 `MP_TEST_HARMONY_P2P_TEST` 可复验两端合同。 [Harmony 宿主演示](../../../examples/host-demo/harmony/README.md)

### 安全存储 Port

Harmony 宿主可通过 `MpSdk.createPlatform(config, signer, new HarmonySecureStorage())` 接入 Asset Store Kit。存储条目以 `(ns, key)` 定位，缺键返回 `null`，删除缺键成功。创建时使用 `addSync`，收到同名资产的错误后使用 `updateSync` 写入新值，保留原有访问条件与标签。写入失败返回 9020。

```sh
node --test sdk/bindings-harmony/tests/secure-storage.mjs
```

测试默认使用 Web SDK 安装的 TypeScript，也可通过 `TSC` 指向其他本机编译器。Node 运行实际包装源码的编译结果，Asset Store 操作由 API 12 夹具执行。ArkTS/Hvigor 与设备的系统服务仍需验收。 [安全存储回执](../../gates/evidence/f7-local-harmony-asset-port-c594ffde/receipt.json)

## 7. Dart（Flutter）

Dart 平台制品使用 `mp_sdk_ffi_*` 前缀，由 `sdk/c-abi-core/` 提供 §6 的共享接口，再加五个 Dart 回调传输函数。验收按共享 C 头比对完整导出集合，排除 E2EE、raw messaging、feed 等上游专用入口。Dart 侧用 `NativeCallable.listener` 接收回调。Flutter 宿主若同时嵌 dimina，ext 注册在 Android/iOS 原生侧完成（§3/§4），Dart 只用强类型 API。

F6 3.4 的认证操作通过 `mp_sdk_ffi_auth_manager_*_async` 提交到实例执行器。每次提交使用独立的完成回调。成功提交后，回调传回状态和可选的 UTF-8 字符串。Dart 读取后调用 `mp_sdk_ffi_free_string`，并将失败状态和详情映射为类型化异常。同一 `AuthManager` 按提交顺序处理会话操作；释放开始后，已提交的操作继续完成。Dart 包及原生库须配套更新。 [C 接口](../../../sdk/bindings-dart/lib/src/mp_sdk_ffi.h)

`SdkClient` 的初始化、前后台切换、生命周期读取和关闭也通过完成回调。宿主应等待 `onAppBackground()`、`onAppForeground()` 和 `lifecycleState`，在删除应用存储前等待 `shutdown()`。`isReady` 供 UI 同步读取，返回原生实例的即时状态。多个关闭调用共用一个 Future。

应用 KV 和待处理请求也通过 SDK 实例的回调执行。`ProductSdkFacade` 的对应接口返回 Future；同一实例在关闭前按提交顺序完成已受理的读写。KV 回调将二进制结果交给 Dart 复制，随后释放原生内存。

协议运行时配置、更新同步、E2EE 指标与文件运行时诊断采用同样的完成回调。先等待 `configureProtocolRuntimeWithStorage()` 再使用更新同步。P2P 邮箱同步由启用 `p2p` 的原生库提供。

宿主等待 `setUpdateListener()` 或 `clearUpdateListener()` 完成后，即可视为注册更换或清理已生效。旧 Dart 回调在原生取消注册后关闭。SDK 在硬暂停时解除对当前内核的监听，恢复或更换协议运行时后重新注册仍有效的监听器。

`FileClient` 的直接上传、下载和取消在认证实例的执行器提交。Dart 上传的数据在提交时复制，下载数据通过二进制完成回调返回。释放 Dart 句柄后，原生任务持有必要的文件和认证实例直到返回结果。

`FileManager(fileClient)` 提交缓存初始化，文件方法在首次调用时等待初始化完成。调用者可等待 `ready` 单独检查结果，访问原生指针前也应等待 `ready`。文件客户端与文件管理器各自持有原生句柄，可以独立释放。管理器使用初始化提交时的 appId 访问缓存和发起请求。

管理器的直接上传和下载在实例执行器上完成，Dart 复制原生下载缓冲区后报告最终进度。新建上传、下载和写入指定路径的下载任务，在任务快照持久化后通过回调返回。

队列控制、任务快照、并发限制和缓存管理由完成回调返回。宿主可等待 `pauseTransfer()` 或 `clearCache()`，再读取任务状态或缓存大小。

本地文件准备、缓存查找与下载、文件或媒体租约以及删除变体采用实例完成回调。Dart 的包入口提供缓存查找选项、变体和结果类型。调用者使用完 `getOrPrepareFileJson()` 或媒体返回的租约后，等待 `releaseUsableFile()`。

文件发送记录的写入、查询及删除通过完成回调返回。批量删除返回实际删除的记录数。Dart 包入口导出 `FileSendRecord`。

组合文件上传、视频封面、WebM 帧解码与媒体任务使用相同的实例完成回调。媒体任务提交返回当前状态快照，后台处理结果通过 `getMediaTask()`、`listMediaTasks()` 查询。

旧版 `MessagingClient` 的构造提交存储初始化。可以等待 `ready` 获取初始化结果，原生消息操作也会等待共享的初始化。存储后端、历史和 E2EE 指标、监听器操作均返回 Future。关闭消息客户端会先解除原生更新监听，再释放句柄。

旧版 Dart 协议配置、连接、断开和主动更新同步由原生执行器完成。Dart 按提交顺序处理协议和监听变化，失败的连接回到断开状态，配置成功后才更新认证标记和连接状态。

旧版 protobuf 和频道举报接口采用相同的完成机制。C 入口复制请求缓冲区或消息 ID 列表，Dart 复制 protobuf 响应并释放原生缓冲区。协议及后端错误详情随完成状态返回。

旧版文本发送、历史与会话查询、标记已读、删除及 Feed 发布也使用实例完成回调。发送在原生出站队列接受后更新 Dart 本地历史。删除和 Feed 返回请求回执。Dart 在操作排队时复制列表和二进制输入，会话查询保留缺失时的空值。

共享 C ABI 的同步宿主 Port 仅在 SDK 阻塞工作线程调用。发起等待的线程不在该工作池时，debug 触发 BD-04 断言，release 提前返回 `9030 sdk.binding_thread`，错误详情包含端口名。两种构建都在判断之后才调用宿主回调。

### Dart 原生账号

Dart 的平台宿主从包入口导入 `MpSdk`，通过 `await MpSdk.create(...)` 开启 Foundation。传入实际登记平台、设备 Ed25519 公钥和宿主的异步签名回调。原生账号宿主启用 `nativeAccount`，并可通过 `consentUi` 呈现授权方提供的应用名称、图标及权限说明。Wire2 使用独立的 X25519 私钥，由 `PlatformWire2Config` 传入。

宿主先取得 `prepareLaunch` 的票据。`bindApp` 返回 9011 时打开登录或注册界面，再用原票据绑定。验证码发放、注册和口令或验证码登录均为 Future。应用级 IM 走 `AppSession.im()`，需要交互式授权时使用 `imWithConsent()`。发送时为每条消息提供固定 UUIDv7，使用 `sendStatus` 获取提交回执。首次会话快照与差量提交后，`AppSession.readiness()` 报告 `im=caught_up`，此时可以读取 `history`。切换账号先等待 `onHostLogout()`，销毁宿主前等待 `shutdown()`。

平台宿主从 `package:mp_sdk/platform_host.dart` 导入。`build-dart.sh --platform-host` 构建 `mp-sdk-dart-platform` 并按目标装入 Android `jniLibs`、Apple CocoaPods 路径或桌面 Flutter 打包目录。桌面 Dart VM 也可通过包 URI 定位库。iOS 的两个 Flutter isolate 从同一进程加载六个保留的运行时符号。`SdkClient` 和预签发凭据入口仍由 §2.1 的独立兼容构建提供。 [打包命令](../../../sdk/bindings-dart/README.md#platform-hosts-using-mpsdk)

Dart 先接收端口编号，再复制请求 JSON，结果 JSON 的所有权由内核移交给 Dart。关闭时先终止端口等待、排空已受理的结果，再释放 SDK 和 isolate 回调。 [本机用法与复验](../../handoff/TASK-SNAPSHOT-2026-12-03-f6-dart-native-wire2.md)

### Dart 与 Harmony 映射账号

Dart 使用 `MpSdk.create(hostUserTokenProvider: ...)`。Harmony 使用 `MpSdk.createPlatform` 的第六个参数传入 `PlatformHostUserTokenProvider`。两端的 `currentToken()` 仅读取宿主内存缓存。有效票据在未显式传入令牌时读取该缓存，空缓存返回 9011。原生账号模式仅接受自己的认证入口。

绑定或设备续期被 Auth 以 3414 拒绝时，宿主收到 `requestRefresh(rejected)`。宿主按自己的认证流程更新缓存，再调用 `updateHostUserToken(token)`。同一账号保留现有应用句柄。账号发生变化时，旧会话和票据被撤销，宿主需要重新启动及绑定应用。

共享 C ABI 在 SDK 阻塞工作线程上调用宿主端口。`ports.call("auth.host_user_token.current", "{}")` 返回 `{"token":"…"}` 或空值。`ports.call("auth.host_user_token.refresh", request)` 接收 `{"reason":"rejected"}` 通知。令牌提交使用宿主专用的 `mp_sdk_ffi_update_host_user_token`。 [本机合同与复验](../../handoff/TASK-SNAPSHOT-2026-12-03-f6-mapped-harmony-dart.md)

### Dart 与 Harmony 的应用凭据存储

Harmony 通过 `MpSdk.createPlatform(config, signer, storage)` 使用既有的 `HarmonySecureStorage`。Dart 通过 `MpSdk.create(secureCredentialStore: ...)` 注入 `PlatformSecureCredentialStore`，由宿主使用自身的系统凭据库。两者共享 C ABI 的 `secure_storage.get`、`secure_storage.put` 和 `secure_storage.delete`。刷新记录的 key 为 `grants`，命名空间由 SDK 从环境、宿主、设备和本地配置派生。若使用 C ABI 直接构建宿主，以 `secure_credential_store_port: true` 启用端口。

Dart 的存储接口返回 Future，并按顺序完成已排队的操作。宿主的替换和删除需在返回前持久化。调用 `onHostLogout()` 清理当前账号的记录，`unbindApp(..., keepData: true)` 保留应用数据并撤销该应用凭据。等 `shutdown()` 完成后再释放宿主或复用同一 SDK 存储根。 [回环验收与复验](../../handoff/TASK-SNAPSHOT-2026-12-03-f6-credential-ports.md)

## 8. PlatformMediaProcessor 原生实现

接口不变（`probe_capabilities_json` / `process_video_upload_json` / `cancel_media_task`），请求 JSON 即 `MediaTaskRequest`（[搬: media/types.rs]）：`{op, input:{kind:"local_file", local_path}, output:{container, width, height, bitrate_kbps}, options:{quality}}`；返回 `{task_id, status, output_path, width, height, duration_ms, size}`。进度通过 SDK 传入的 `task_id` 用 `ProgressListener` 回报。

| 端 | 实现 | 要点 |
|---|---|---|
| Android | 默认压缩由 `MediaCodec` 执行。显式转码和应用合成由 Media3 Transformer 调用系统编解码器。 | 一次导出由专用 `HandlerThread` 持有，取消在该线程释放管线，回读轨道后才返回成功。显式转码禁用编码格式降级，应用静态图片轨由 `OverlayEffect` 渲染。 |
| iOS | `AVFoundationProcessor`：`AVAssetExportSession`（preset 由 quality 选）；精确码率用 `AVAssetReader` + `AVAssetWriter`（`AVVideoAverageBitRateKey`） | 应用 compose 用 `AVMutableComposition` 构造时间线，静态图片轨由 `AVVideoCompositing` 和 Core Image 渲染 |
| Harmony | `AVCodecProcessor`：`@ohos.multimedia.media` AVTranscoder（API 12+）；不可用时 `AVCodec` Native API（`OH_VideoDecoder` / `OH_VideoEncoder` / `OH_AVMuxer`） | 在 NAPI worker 线程跑 |
| Web | 无（返回 9016），`compressImage` 走 OffscreenCanvas | 与 dimina Web 不支持 `compressVideo` 一致 |
| 桌面 | `ffmpeg-linked`（D14） | 仅桌面 / 自带 FFmpeg 宿主 |

所有实现：不得复制原文件冒充压缩结果；输出写到 `VirtualPathResolver` 给出的 appId 临时目录；`cancel_media_task` 幂等。`PlatformMediaCompositionProcessor` 同理（Android `Media3 Transformer` 可选依赖，P5 决定）。

## 9. 发布与版本

| 产物 | 渠道 | 坐标 | 版本 |
|---|---|---|---|
| Android | Maven（JitPack 首版，后迁私有 Maven / Central） | `co.mp:mp-sdk`、`co.mp:mp-sdk-dimina` | 与 `mp-sdk-core` 同号，如 `0.3.2` |
| iOS / macOS | SwiftPM（二进制 target 指向 Release 附件的 xcframework.zip + checksum） | `MpSdk`、`MpSdkDimina` | 同上，SwiftPM 发布仓库使用语义化 Git 标签，例如 `0.3.2` |
| Harmony | ohpm | `@mp/sdk`、`@mp/sdk-dimina`（.har） | 同上 |
| Web 宿主 | npm | `@mp/host-web` | 同上 |
| 控制台 | npm | `@mp/console-sdk` | 独立号，随 `contract_release_id` |
| 小程序 | npm | `@mp/miniapp-sdk` | 独立号；`bridge_version` 写入 package.json `mp.bridgeVersion` |
| Flutter | pub.dev（私有 hosted） | `mp_sdk` | 同 core |

兼容：服务端按 `X-SDK-Version` 保证最近 4 个 minor（api-conventions §8）；`mp-sdk-dimina` 声明支持的 dimina 版本区间（首版 `[1.8.0, 1.9.0)`），宿主启动时检查 `Dimina` 版本不在区间内打 warn 并上报。

### SDK 版本预检

在仓库根目录运行以下命令。脚本以 Cargo 工作区的 `mp-sdk-core` 版本为准，核对绑定 crate、Android Maven 发布配置、Dart 与 Flutter 清单、Dart Android 版本声明、共享构建配置以及 WASM 和 Web 宿主包清单。控制台和小程序 JS 包各自维护版本。

```sh
python3 scripts/ci/verify_sdk_versions.py
```

`sdk-core` CI 作业在运行 Rust 测试前执行同一检查。发布验收还需读取 JitPack POM、实际 SwiftPM 解析版本和 npm 包元数据，并比对真实 SDK 请求的 `X-SDK-Version`。

平台 HTTP 传输统一为分发和 Auth 请求添加 `X-SDK-Version`。签名 POST、资料 GET 和授权 DELETE 使用同一个 Cargo 版本。独立的 Wire2 凭据交换复用该值。 [回环和浏览器验证](../../bugfix/BugFix-20261204-sdk-platform-version-header.md)

SwiftPM 从发布 Git 仓库根目录的 `Package.swift` 读取产品，并用 Git 标签选择版本。Swift 6.4.2 的本地解析探针使用同一提交验证，只有 `ios-v0.1.0` 时精确依赖 `0.1.0` 解析失败，增加 `0.1.0` 标签后解析成功。 [回归记录](../../bugfix/BugFix-20261204-sdk-release-preflight.md)

### SwiftPM 发布制品

在同一次构建中生成 xcframework 并同步 Swift 绑定，然后将 `SWIFTPM_ARTIFACT_URL` 设为本次 Release 附件的 HTTPS 下载地址。使用新的输出目录执行以下命令。

```sh
sdk/scripts/build-xcframework.sh --sync-swift
python3 scripts/ci/stage_swiftpm_release.py \
  --artifact-url "$SWIFTPM_ARTIFACT_URL" \
  --output output/swiftpm-release
swift package --package-path output/swiftpm-release/package dump-package
```

`package/` 提供发布仓库根目录内容，其 `Package.swift` 将 `MpSdkFFI` 指向 ZIP 与 SHA-256。`artifacts/MpSdk.xcframework.zip` 用作 Release 附件，`receipt.json` 记录与 Cargo 同号的语义化 Git 标签。打包前核对三种 Apple 切片、UniFFI 头文件和管理面路径零命中。配置仓库变量 `MP_SDK_SWIFTPM_ARTIFACT_URL` 后，`sdk-ios` 将同一组文件上传为 CI 产物。 [本机验证](../../gates/evidence/f6-local-swiftpm-stage-20261204/receipt.json)

### Web 宿主 npm 制品

设置 `SDK_NPM_REGISTRY` 为私有 npm registry 的 HTTPS 地址，构建工具根据 Cargo 核心版本校验宿主版本，在临时目录重新编译 TypeScript，并为发布制品写入 registry 和 `restricted` 访问配置。工作区的开发包继续使用 `private: true`。打包器检查实际 tarball 的 ESM 与类型入口，并记录归档 SHA-256。

```sh
pnpm --filter @mp/host-web install --frozen-lockfile --ignore-scripts
python3 scripts/ci/stage_web_sdk_release.py \
  --registry "$SDK_NPM_REGISTRY" --output output/web-sdk-release
```

配置仓库变量 `MP_SDK_NPM_REGISTRY` 后，`sdk-web-release` 上传 tarball 与回执。发布渠道验收从该 registry 发布 `next` 标签，并在独立项目按标签下载后导入 `@mp/host-web`。本机回环 fixture 验证了受限发布、鉴权下载、匿名读取拒绝和消费者导入。 [本机验收](../../gates/evidence/f6-local-npm-stage-20261204/receipt.json)

### Android 发布产物校验

`sdk-android` 作业使用 JDK 17、Android SDK 34 和固定的 NDK r27c 版本，调用 `build-android.sh --all-abis`。Gradle 从同一 NDK 的 `source.properties` 取得版本，用该工具链处理原生符号。作业执行 Debug 与 Release 单测并生成发布 POM。校验器核对包内的三个 ABI、ELF 架构、生成绑定所需的全部 UniFFI 导出及宿主 Kotlin 类，并要求 `MpSdkBuilder.build` 和 `MpSdk.bindApp` 声明为 `suspend`。Maven 版本须与 `mp-sdk-core`、`mp-sdk-ffi` 一致。两份文件作为同一个 CI 产物上传。 [Ubuntu runner 的 Android 工具](https://github.com/actions/runner-images/blob/main/images/ubuntu/Ubuntu2404-Readme.md#android)

在仓库根目录运行完整发布构建，将 `ANDROID_LLVM_NM` 指向当前 NDK 的 `llvm-nm`。

```sh
sdk/scripts/build-android.sh --all-abis
(cd sdk/platforms/android && ./gradlew \
  -Pmp.android.abis=arm64-v8a,armeabi-v7a,x86_64 "-Pmp.android.ndkDir=$ANDROID_NDK_HOME" \
  test generatePomFileForReleasePublication)
python3 scripts/ci/verify_android_aar.py --llvm-nm "$ANDROID_LLVM_NM"
```

本机 ARM64 迭代可运行不带 `--all-abis` 的构建，并向校验器传 `--abi arm64-v8a`。

### Android JitPack 预发布

`sdk-android` 额外上传 `sdk-android-jitpack-<sha>`，其中包含经过校验的 AAR、Maven POM、制品回执和 JitPack 安装入口。CI 强制三个 ABI、JNI 导出、管理路径零命中和跨平台版本一致。发布目录使用单一 POM 描述依赖，保留 JNA 的 AAR 类型。

```sh
python3 scripts/ci/stage_android_jitpack_release.py \
  --llvm-nm "$ANDROID_LLVM_NM" --output output/android-jitpack-release
```

发布仓库使用该目录作为根目录，Git 标签与 `receipt.json` 的 `version` 同号。JitPack 传入标签，安装入口检查版本和两份 SHA-256，将配套 AAR 与 POM 安装为 `co.mp:mp-sdk:<version>`。消费者按 JitPack 为发布仓库提供的坐标解析。验收记录应包含 JitPack 返回的 POM 和实际下载的三 ABI AAR。 [JitPack 自定义安装](https://docs.jitpack.io/building/#custom-commands) [本机 Maven 消费回执](../../gates/evidence/f6-local-jitpack-stage-20261204/receipt.json)

## 10. CI 矩阵

| 维度 | 取值 |
|---|---|
| 目标 | `aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`、`aarch64-apple-ios`、`aarch64-apple-ios-sim`、`aarch64-apple-darwin`、`aarch64-unknown-linux-ohos`、`x86_64-unknown-linux-ohos`、`wasm32-unknown-unknown`、`x86_64-unknown-linux-gnu`（单测） |
| feature 组合 | `default`；`default,im`；`default,im,im-group`；`default,p2p,p2p-iroh`（无 wasm）；`default,animation`；`--no-default-features`（核心）；wasm `host`；wasm `console-dev/tenant/ops` |
| 门禁 | `cargo clippy -D warnings`；`udl_filter` 每个 feature 正反测试；绑定生成后 Kotlin `./gradlew :mp-sdk:test`、Swift `swift test`、Harmony `hvigorw test`、wasm `wasm-pack test --headless --chrome`；`grep -R "block_on" sdk/bindings-*/src` 零命中；native 产物 `strings` 不含 `/api/v1/admin|/api/v1/tenant|/api/v1/dev`；体积报告 `E-SZ` 对比 mp-sdk-core §3 |
| 跨端 fixture | `sdk/tests/bridge-fixtures/*.json`：每个桥事件的请求 / 成功 / 失败样本；四端 + desktop 跑同一份（`E-FX`） |
| 真机 | 每个 release：Android 2 台（API 26 / 34）、iOS 2 台（16 / 18）、Harmony NEXT 1 台、Chrome / Safari；跑 dimina 示例小程序 + BR-01–BR-11、JS-01–JS-08、BD-01–BD-04 |

## 11. 决定与测试点

- 启动票据与 appId：按桥协议 §4（R27、R28，四端已核实）；Android `MiniProgram.path`、iOS / Harmony `DMPLaunchConfig.query`、Web `openApp` path。
- `animation` / `e2ee`：UDL 的 `@feature(animation)` 首版只导出 Lottie / APNG 接口。`mp-sdk-ffi/e2ee` 沿用 `mp-sdk-core/e2ee` 的预留构建拒绝，`@feature(e2ee)` 段在 P7 前从发布绑定中过滤（`mp-sdk-core.md` §14 决定 4）。
- Harmony 注册时机：宿主创建 `DMPApp` 后立刻 `registerMpExtModules(app, sdk)`，再启动；不依赖 dimina 的 app 创建回调。
- 已核实 dimina 签名（2026-10-30）：Android `Dimina.uninstallMiniProgram(appId: String, clearUserData: Boolean = false, completion: (Result<Unit>) -> Unit = {})`（Dimina.kt:239）、`startMiniProgram(context: Activity, miniProgram: MiniProgram)`（:159）；iOS `DMPAppManager.uninstallMiniProgram(appId:clearUserData:) async throws`（DMPAppManager.swift:366）、`appWithConfig(appConfig:)`（:285）、`DMPApp.launch(launchConfig:) async`（DMPApp.swift:69）；Harmony `DMPAppManager.uninstallMiniProgram(appId, clearUserData=false): Promise<void>`（DApp/DMPAppManager.ets:345，并发操作会抛 `another mini program operation is in progress`，SDK 需串行化）。

| 编号 | 用例 |
|---|---|
| BD-01 | `udl_filter`：每个可过滤 feature 关时 UDL 无对应 API；`management*` 永不出现在 UDL |
| BD-02 | 四端 `startMiniProgram`：`allowed=false` 不启动；`action=uninstall` 调 dimina 卸载 |
| BD-03 | Android `registerApi` / Web `registerApi` / Harmony 闭包的 appId 与票据不一致 → 1302 |
| BD-04 | Harmony NAPI：Port 回调只在 blocking 线程池同步等待；ArkTS 线程无同步等待（`E-PERF`） |
