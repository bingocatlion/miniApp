# mp-sdk-core：SDK 内核详细设计

> 对应架构文档 U 节、W 节；约定以 `_conventions/` 为准。来源根目录 `agent-code-platform`（下文简写 `acp/`）。fork 对象：`acp/crates/uakweb-sdk-core`（约 15 万行）+ `acp/sdk/bindings-{ffi,wasm,dart}`。绑定层见 `bindings.md`，桥协议见 `ext-bridge-protocol.md`。

## 1. 定位与边界

| 项 | 决定 |
|---|---|
| crate 名 | `mp-sdk-core`（库名 `mp_sdk_core`），版本从 `0.1.0` 起，语义化；`X-SDK-Version` 上报该版本 |
| 宿主构建 | native（Android/iOS/Harmony/Flutter/桌面）编译 `realtime + media-http` 面，**不编译 `management`**（D-W 凭据隔离） |
| 控制台构建 | wasm 每个应用只编译一个子 feature：`management-dev` / `management-tenant` / `management-ops`（R20；ops 可再加 `im`），见 `console-sdk.md` §9 |
| 不做 | 不改 dimina；不含 AppSecret / client_secret；不含 UakWeb 的 Bot / Workbench / Federation / Billing / Matchmaking（整段删除） |
| 运行时 | 每个 `MpSdk` 实例持有自己的 tokio runtime（native）；绑定层禁止在 UI 线程 `block_on`（doc 29 §3） |

## 2. crate 布局与来源映射

```
mp-sdk-core/
├── Cargo.toml                     feature 见 §3
└── src/
    ├── lib.rs                     [参: acp/crates/uakweb-sdk-core/src/lib.rs] 导出 MpSdk、MpSdkBuilder、模块 facade；删除 SdkClient 的 protocol-runtime 装配
    ├── facade.rs                  [新] MpSdk / MpSdkBuilder / Foundation / AccountBinding（§5、§7）
    ├── readiness.rs               [新] ReadinessVector（§6）
    ├── namespace.rs               [新] AppNamespace：规范 appId（`mp_app_…`）→ Store 前缀 / 文件目录 / IM 会话域 / token 族
    ├── config.rs                  [搬: config.rs] SdkConfig → MpConfig：app_id: i64 改为 host_key/base_url；去掉 invoke_layer、legacy_secret_chat_enabled
    ├── error.rs                   [搬: error.rs + errors.rs 合并] SdkError 加 `code: i32`、`error_key`、`request_id`、`retryable`（§9）
    ├── callbacks.rs               [搬: callbacks.rs] ProgressCallback / ConnectionStateCallback；MessageCallback 移到 im/
    ├── platform_adapter.rs        [搬: platform_adapter.rs，6502 行削到 ~800] 只留 PlatformAdapter / PlatformStorage / PlatformTransport trait 与 Native/Wasm 适配器；删除 Rpc callback 桥
    ├── time.rs, lock.rs, traits.rs, data_models.rs, utils.rs   [搬: 同名]
    ├── http/
    │   ├── api_client.rs          [搬: api_client.rs] HttpClient trait、ApiClient、HttpRequest/HttpResponse；删除 SimpleHttpClient 的同步 ureq 路径（doc 12 §2），native 只留 reqwest 异步
    │   ├── envelope.rs            [新] `{code,message,data,pagination,request_id}` 解析（api-conventions §2）
    │   ├── retry.rs               [新] R0–R4 重试类别（error-codes.md）
    │   └── headers.rs             [新] X-SDK-Version / X-Dimina-Version / X-Platform / Accept-Language / traceparent
    ├── auth/                      feature 核心
    │   ├── mod.rs                 [参: auth.rs AuthManager] 改为 OAuth 2.0 客户端（§8）：DeviceSession、PkceState、ConsentFlow、TokenFamily
    │   ├── device.rs              [新] Ed25519 device_key（私钥存 SecureStorage）、`dist.device.register`、`oauth.device.challenge` / `oauth.device.session`（`mpdv_`，24h）
    │   ├── host_identity.rs       [新] HostIdentity::Mapped（host_user_token → `oauth.device.session`）/ Native（`oauth.native.otp/register/login`、`oauth.session.logout`）
    │   ├── pkce.rs                [新] S256；交给 JS 的 code_verifier 在 SDK 内留 60 秒副本（D13，仅用于同一 `rid` 的桥结果重投，不用于兑换）
    │   └── token_store.rs         [参: auth.rs AuthToken] 按 appId 隔离的 `<app_id>.sdk` token 族（`oauth.token.device` / refresh），SecureStorage Port 加密落盘
    ├── request/                   feature `request`
    │   └── trusted.rs             [新] mp.request：域名白名单（`dist.launch.check` 返回的 `allowed_domains.request`；缺失时失败关闭 3416）、自动附 `Authorization: Bearer mpat_`（`.sdk` token）
    ├── file/                      feature `file`
    │   ├── manager.rs             [搬: file_manager.rs] FileManager，RedbStore/RexieStore 元数据
    │   ├── transfer.rs            [搬: file_transfer.rs] FileTransferQueue、MultipartTransferSession、续传
    │   ├── client.rs              [搬: file_client.rs + file_client_enhanced.rs] 分片 PUT 到签名 URL（`open.files.presign/complete`）
    │   ├── resource_task.rs       [搬: file_resource_task.rs]
    │   └── models.rs              [搬: file_models.rs]；IM 文件 RPC 由 `file_protocol_client.rs` 在 `im` 下提供
    ├── store/                     feature `store`
    │   ├── kv.rs                  [搬: app_kv.rs] scoped_key 改为 `appkv::v1::{app_id}::{key}`，app_id 为字符串
    │   ├── backend.rs, factory.rs, redb_impl.rs, rusqlite_impl.rs, indexeddb_impl.rs, sqlite_wasm_impl.rs, memory_impl.rs  [搬: storage/*]
    │   ├── layout.rs              [搬: storage_layout.rs] 目录规则 `{root}/{tenant}/{app_id}/`
    │   ├── cache.rs               [搬: cache.rs]
    │   └── sync.rs                [新] `open.store.sync.push/pull`（scope `store.sync`，可选）
    ├── media/                     feature `media`
    │   ├── types.rs, composition.rs  [搬: media/{types,composition}.rs]
    │   ├── ffmpeg.rs              [搬: media/ffmpeg.rs] cfg(feature="ffmpeg-linked")
    │   ├── processor.rs           [新] PlatformMediaProcessor / PlatformMediaCompositionProcessor trait（与 UDL 同名，§4）
    │   └── image.rs               [新] compressImage 纯 Rust（image crate，png/jpeg）；视频一律走 processor
    ├── updates/                   feature `updates`
    │   ├── events.rs              [新] `dist.events.batch` 批量上报（≤500 条，离线队列 §10）
    │   ├── manifest.rs            [新] 清单 URL 组装 `…/manifest?mt=<mpmt_>&lang=`（R26，不做逐次签名）；`mpmt_` 到期前 7 天 `dist.manifest_token.rotate`；SDK 不自取清单：`capabilities[]/scopes[]/allowed_domains/app_id/path` 全部来自 `dist.launch.check`；清单与包由 dimina 自行拉取
    │   └── launch.rs              [新] `dist.launch.check`（R27）：签发 `mplt_` 启动票据、本地票据表、离线缓存（allowed 24h；delisted / suspended 不过期）
    │   （删除 updates/{channel_poller,hole_manager,qts_confirmer,pending_queue,update_applier,…} 共 3.3 万行——那是 IM 更新流，归 im/）
    ├── im/                        feature `im`
    │   ├── client.rs              [搬: messaging_client.rs] PlatformMessagingClient
    │   ├── sync.rs                [搬: sync_manager.rs + updates/ 的 IM 部分]
    │   ├── adapter.rs             [搬: im_protocol_adapter.rs]
    │   ├── transport/             [搬: transport/{ws,ws_native,tcp}.rs, transport_manager.rs]
    │   ├── dialog.rs              [搬: dialog_id.rs, conversations.rs]
    │   ├── credentials.rs         [新] OAuth IM 凭据、设备签名证明与 Wire2 首连配置
    │   ├── session.rs             [新] 客服 / 通知会话（D9）
    │   └── group/                 feature `im-group` [搬: group_channel_session/]
    ├── p2p/                       feature `p2p` [搬: p2p/*]；`p2p-iroh` 启 iroh endpoint
    ├── animation/                 feature `animation` [搬: animation/*，含 rlottie_backend.rs]
    ├── sticker/                   feature `animation` [新] `open.stickers.packs.list` + 缓存
    ├── e2ee/                      feature `e2ee` [参: p2p/e2ee.rs, crypto.rs, secure_connection.rs]；D15：取回或 MLS 重写
    ├── management/                feature `management-dev/tenant/ops`（`console-sdk.md`）
    │   ├── mod.rs                 ManagementClient{dev,tenant,ops}：每个 namespace 分别 `#[cfg(feature = "management-<ns>")]`
    │   ├── generated/             由 catalog.json 生成，勿手改
    │   └── pipeline.rs            request_id、expected_revision、单飞刷新、X-Tenant-Id
    ├── log/
    │   ├── mod.rs                 [参: lib.rs init_logging] tracing 订阅器，按实例 span
    │   └── scrub.rs               [新] 脱敏（§11）
    └── sdk_api/                   `im` 下的绑定兼容模块，由平台 IM 会话和原生、Web 绑定使用
```

按 [逐模块迁移表 §2](../migration/sdk-fork-plan.md#2-core-逐模块处置src)，`integrated_sdk.rs`、`sdk_api.rs` 与 `sdk_api/`、`file_protocol_client.rs`、`storage_legacy.rs` 仅在 `im` 下编译。原生和 Web 的 IM 运行态仍使用其中的会话装配、对话读取、协议文件 RPC 和本地库兼容入口。默认平台宿主从 `facade.rs` 进入，应用文件可用 `AppSession` 的 Open HTTP 入口。

F6 1.2 移除 SDK crate 的 `bin/`、`src/bin/`、`examples/*_harness` 和 `sdk-difference-harness` feature。上游专用符号的清理范围继续包括 `wire2_config.rs` 中的 UakWeb 专用常量、`group_channel_session` 的 Bot、Matchmaking、Feed 和 Assistant Summary 与方法，以及 `platform_adapter.rs` 的 Rpc callback 桥。

IM 源码位于 `sdk/core/src/im/`。`client` 管理消息客户端，`session` 装配票据授权的应用会话，`adapter` 连接 Wire2 协议与 SDK，`transport` 负责端点设置、套接字和连接状态。`group` 提供账号、群组和频道的协议会话，`dialog` 定义对话身份，`sync` 管理游标与增量，`outbox` 持久化待发消息。Cargo 的 `im`、`updates` 和 `p2p` 门控继续按各入口生效。

宿主可以从 `mp_sdk_core::im::client` 导入消息客户端类型，从 `mp_sdk_core::im::session` 导入应用 IM 会话。已有的 `messaging_client`、`im_protocol_adapter`、`dialog_id`、`group_channel_session`、`transport_manager`、`wire2_config` 和 `im::app_runtime` 导入路径仍指向相同类型。群组独立门控按 F6 2.5 跟踪。

`im::transport::manager::TransportConfig` 的 `connection_timeout_ms` 限制单次连接尝试。首次重试等待取 `initial_retry_delay_ms` 和 `max_retry_delay_ms` 的较小值，后续按指数退避到上限。浏览器超时会取消正在等待的 WebSocket 握手并关闭套接字，重试使用新的连接。

原生通用传输默认选择 TCP，浏览器通用传输使用 WebSocket。传入 Wire2 WSS 配置时，`ProtocolClientRuntime::connect_with_client_config` 固定使用 WebSocket，连接失败按 WebSocket 的尝试预算返回错误。若同时指定 TCP，入口会在打开连接前返回配置错误。应用宿主使用凭据响应给出的 WSS 地址。

消息客户端属性测试启动独立的发送方和接收方 Wire2 会话。接收方经 `SdkApi::with_updates_runtime` 建立同步基线，并在 SQLite 事务提交后接到 `SdkUpdate::NewMessage`。测试使用 `AccountSession::messages_send` 核对回执，再比较 `SdkApi::get_envelope_history` 与协议历史页的消息及作者引用。

调用 `TransportManager::disconnect()` 会进入 `Disconnected` 并清除当前载体。打开失败后也可以这样结束当前连接流程，再调用 `connect()` 用原配置连接。累计的成功、失败和回退计数可通过 `get_stats()` 读取。

## 3. feature 矩阵

| feature | 默认 | 依赖 | 内容 | 体积增量（stripped，arm64，估） |
|---|---|---|---|---|
| （核心） | — | — | facade、auth、http、store 的内存后端、readiness、log | 2.5 MB |
| `file` | 开 | 核心 | file/、`open.files.*` | +1.2 MB |
| `media` | 开 | `file` | media/types、composition、processor trait、image 压缩 | +1.0 MB（image crate） |
| `store` | 开 | 核心 | redb / rusqlite / IndexedDB 后端（平台决定 `client-storage-*`） | +1.5 MB（rusqlite bundled）或 +0.6 MB（仅 redb） |
| `updates` | 开 | 核心 | 事件上报、清单签名 | +0.1 MB |
| `request` | 开 | `auth` | 受信请求 | +0.1 MB |
| `management-dev` / `management-tenant` / `management-ops` | 关 | 核心 | 各自一个 namespace，catalog 生成；三者互不依赖；`management` = 三者之和，仅用于 CI 全量编译 | wasm 各 +0.3–0.5 MB；native 禁止开启（CI 断言 SC-04） |
| `im` | 关 | `store` | 协议客户端、WSS、同步、客服 / 通知会话 | +2.0 MB |
| `im-group` | 关 | `im` | 群 / 频道 | +0.6 MB |
| `p2p` | 关 | `store` | 发现、传输、mailbox | +0.8 MB |
| `p2p-iroh` | 关 | `p2p` | iroh endpoint | +3.0 MB |
| `animation` | 关 | `media` | Lottie / rlottie / APNG、贴纸 | +1.0 MB |
| `e2ee` | 关 | `im` 或 `p2p` | 会话加密 | +0.3 MB |
| `ffmpeg-linked` | 关 | `media` | 链接系统 FFmpeg（桌面 / 自带 FFmpeg 宿主，D14） | 外部库另计 |
| `client-storage-redb` / `-sqlite` / `-indexeddb` | 平台 | `store` | [搬] | 见上 |
| `native-tls` / `rustls-tls` | native-tls | — | [搬] | — |

核心 + file + media + store(redb) + updates + request ≈ 6.4 MB，落在架构估计 6–9 MB 内；首版实测后更新。CI 对每个 feature 产出 `E-SZ` 报告。

Rust 宿主启用 `im-group` 后使用 `GroupSession`、`ChannelSession` 和 `PeerSession`。账号及共享 RPC 类型由 `im` 提供。旧原生和 Web `MessagingClient` 使用 `im-group` 提供原有的群组与频道操作。

## 4. 对外 trait（宿主 / 绑定层实现）

```rust
// src/ports.rs [参: doc 29 §3 HostPorts]
#[async_trait]
pub trait SecureStorage: Send + Sync {            // token 族、device_key 落盘；Keychain / Keystore / Harmony Asset
    async fn get(&self, ns: &AppNamespace, key: &str) -> SdkResult<Option<Vec<u8>>>;
    async fn put(&self, ns: &AppNamespace, key: &str, value: &[u8]) -> SdkResult<()>;
    async fn delete(&self, ns: &AppNamespace, key: &str) -> SdkResult<()>;
}
pub trait HostUserTokenProvider: Send + Sync {    // HostIdentity::Mapped；宿主同步返回缓存，SDK 不在 UI 线程等它
    fn current_token(&self) -> Option<String>;
    fn request_refresh(&self, reason: HostTokenRefreshReason); // 宿主异步刷新后调 MpSdk::update_host_user_token
}
pub trait ConsentUi: Send + Sync {                // SDK UI Kit 默认实现；宿主可换肤或自绘
    fn show_consent(&self, req: ConsentRequest, done: Box<dyn FnOnce(ConsentDecision) + Send>);
    fn show_login(&self, req: LoginRequest, done: Box<dyn FnOnce(LoginOutcome) + Send>);
}
pub trait PlatformMediaProcessor: Send + Sync {   // [搬: api.udl 641-650，签名不变]
    fn probe_capabilities_json(&self) -> SdkResult<String>;
    fn process_video_upload_json(&self, request_json: String) -> SdkResult<String>;
    fn cancel_media_task(&self, task_id: String) -> SdkResult<()>;
}
pub trait PlatformMediaCompositionProcessor: Send + Sync { /* [搬: api.udl 656-666] */ }
pub trait VirtualPathResolver: Send + Sync {      // dimina `difile://` → 沙箱真实路径；宿主用 dimina PathUtils 实现
    fn resolve(&self, app_id: &str, virtual_path: &str) -> SdkResult<std::path::PathBuf>;
    fn to_virtual(&self, app_id: &str, real: &std::path::Path) -> SdkResult<String>;
}
pub trait SdkLogSink: Send + Sync { fn log(&self, level: LogLevel, target: &str, msg: &str); }
```

## 5. 两阶段初始化（doc 29 §4 适配）

```rust
// src/facade.rs
pub struct MpConfig {
    pub host_key: String,                 // tenant.host_apps.keys.create 的 host_key（hk_…）
    pub host_secret: SecretString,        // 同一次签发的 secret；build() 时 HKDF 派生 sign_key（services/mp-identity.md §3）后立即清零，只保留 sign_key 于内存；
                                          // 用于 SDK 主动发起的分发面请求头签名（device.register、manifest_token.rotate、launch.check、events.batch、oauth.device.*）。
                                          // 宿主半可信（security/threat-model.md），AppSecret / client_secret 仍绝不进客户端
    pub base_url: String,                 // https://dist.example.com；派生 /v1/dist、/oauth2、/v1/open
    pub auth_issuer: Option<String>,      // 缺省从 public.tenant_branding.get 发现
    pub device: DeviceMetadata,           // [搬: SdkDeviceMetadata] + dimina_version
    pub storage_root: PathBuf,            // native；wasm 用 database_name
    pub identity: HostIdentity,           // Mapped{provider} | Native
    pub modules: ModuleSet,               // 位集；未编译的 feature 置位 → ConfigurationError
    pub timeouts: TimeoutConfig,          // [搬]
    pub offline_queue: OfflineQueueConfig,
}
pub enum HostIdentity { Mapped { provider: Arc<dyn HostUserTokenProvider> }, Native }

pub struct MpSdkBuilder { /* MpConfig + ports */ }
impl MpSdkBuilder {
    pub fn new(config: MpConfig) -> Self;
    pub fn locale(self, locale: impl Into<String>) -> Self; // 平台请求的 Accept-Language 与默认清单语言
    pub fn store_limit_bytes(self, limit_bytes: u64) -> Self; // 本地 Store 每应用的逻辑字节上限
    pub fn store_backend(self, backend: AppStoreBackend) -> Self; // 原生应用 Store 使用 SQLite 磁盘或实例内存
    pub fn secure_storage(self, s: Arc<dyn SecureStorage>) -> Self;
    pub fn consent_ui(self, ui: Arc<dyn ConsentUi>) -> Self;
    pub fn media_processor(self, p: Arc<dyn PlatformMediaProcessor>) -> Self;
    pub fn composition_processor(self, p: Arc<dyn PlatformMediaCompositionProcessor>) -> Self;
    pub fn path_resolver(self, r: Arc<dyn VirtualPathResolver>) -> Self;
    pub fn logging(self, config: LoggingConfig) -> Self;
    pub fn log_sink(self, s: Arc<dyn SdkLogSink>) -> Self;
    pub fn runtime(self, rt: tokio::runtime::Handle) -> Self;   // 可选：宿主共享 runtime（引用计数，不 drop 宿主执行器）
    /// 阶段一 Foundation：装配配置、HTTP、存储 factory、能力表；不登录、不同步、不扫描宿主数据。
    /// 相同 (host_key, base_url, storage_root) 重复调用返回同一 Arc；不同配置返回 AlreadyInitialized。
    pub async fn build(self) -> SdkResult<Arc<MpSdk>>;
}
```

Foundation 完成后 `ReadinessVector.foundation = Ready`，但没有任何用户身份。**阶段二**按 appId 绑定：

```rust
impl MpSdk {
    /// 阶段二 Bind：为某个小程序建立用户会话。幂等；同 appId 并发调用单飞。
    /// 设备：未登记则 dist.device.register；oauth.device.challenge → 私钥签名 → oauth.device.session 得 mpdv_（24h，过期前 1h 静默重做）
    /// Mapped：oauth.device.session 带 host_user_token 绑定用户；1206 → account=Unbound 并上抛
    /// Native：复用已绑定设备会话，否则 ConsentUi.show_login → oauth.native.otp / register / login
    pub async fn bind_app(&self, app_id: &str, opts: BindOptions) -> SdkResult<AppSession>;
    pub async fn unbind_app(&self, app_id: &str, keep_data: bool) -> SdkResult<()>;  // 停请求、取消订阅、关 scope；keep_data=false 清本 namespace
    pub async fn update_host_user_token(&self, token: String) -> SdkResult<()>;  // 宿主提交已刷新的映射令牌
    pub async fn on_host_logout(&self) -> SdkResult<()>;         // 本地清除全部 appId 的 .sdk token 与 mpdv_；Native 另调 oauth.session.logout；Mapped 的服务端吊销由宿主服务端调 dist.host_sessions.revoke
    /// 启动前置（R27、R28）：device 登记 → launch.check → 票据 → 清单 URL；allowed=false 返回 LaunchPlan{allowed:false, reason, action}
    pub async fn prepare_launch(&self, app_id: &str) -> SdkResult<LaunchPlan>;   // LaunchPlan{allowed, reason, action, ticket, manifest_url, entry_path}
    pub fn verify_launch_ticket(&self, ticket: &str, app_id: &str) -> SdkResult<()>;   // 1302 ticket_mismatch
    pub async fn shutdown(self: Arc<Self>) -> SdkResult<()>;     // 只关本实例资源；等待受控回调完成，最长 5s
}
```

### Rust Foundation 接入示例

当前 Rust 入口接收 Host Key、配对密钥、平台 origin 和专用存储根。原生宿主可通过 `MpSdkBuilder::runtime` 注入已有 Tokio 执行器。构建期间只解析目录标识，按实例装配执行器和签名密钥。存储根由存活实例持有，同一根目录上的凭据、origin 或执行器配置冲突返回 `AlreadyInitialized`（本地码 9021）。采用不同存储根的实例可以同时运行。

Rust 宿主可以通过 `MpSdkBuilder::modules` 传入 `ModuleSet`。默认选择当前制品支持的模块。配置中请求未编译的模块时，构建在注册实例前返回 9012。原生 P2P 同时要求启用 IM。同一存储根只能复用模块集相同的实例。模块选择只限制该宿主对小程序开放的能力。平台启动、设备登记和授权仍使用已有接口，SQLite 或 IndexedDB 在首次 Store 操作时打开。

```rust,no_run
use std::{path::PathBuf, sync::Arc};
use mp_sdk_core::{ModuleSet, MpConfig, MpSdk, MpSdkBuilder, SdkModule, SdkResult};
use zeroize::Zeroizing;

async fn foundation(
    host_key: String,
    host_secret: Zeroizing<String>,
    storage_root: PathBuf,
) -> SdkResult<Arc<MpSdk>> {
    MpSdkBuilder::new(MpConfig {
        host_key,
        host_secret,
        base_url: "https://dist.example.com".into(),
        storage_root,
    })
    .modules(ModuleSet::empty().with(SdkModule::Store).with(SdkModule::Updates))
    .build()
    .await
}
```

### 宿主映射账号续期

宿主获取新的 `mphu_` 后，等待 `update_host_user_token` 完成。SDK 与绑定、解绑和登出串行执行，使用已登记的设备签署 Auth 挑战，并校验签发的设备会话属于当前账号。并发提交相同令牌时复用签发结果。同账号正常续期保留已绑定应用。签发失败进入 `ReauthRequired` 并退役旧应用句柄。在此状态成功续期后，可使用已签发的设备会话重新绑定应用。认证返回其他账号时，SDK 清除旧应用、设备会话和启动票据，调用返回 3414。登出后再次提交续期令牌返回 9011。

Swift 和 Kotlin 生成的 `MpSdk`，以及 Web 的 `MpSdk`，均提供异步 `updateHostUserToken` 和 `onHostLogout`。映射宿主的远程撤销由宿主服务端使用 `dist.host_sessions.revoke` 完成。

```rust,ignore
sdk.update_host_user_token(refreshed_mapped_token).await?;
// 宿主退出时调用
sdk.on_host_logout().await?;
```

使用平台原生账号的宿主在 Rust 构建时选择 `.identity(HostIdentity::Native)`，在 Kotlin 和 Swift 使用 `MpSdkBuilder.forNativeAccount`，在 Web 设置 `nativeAccount: true`。此模式绑定已登录设备时省略 `host_user_token`。登出先清除当前实例的应用凭据、设备会话和票据，再使用退出前的设备会话调用 `oauth.session.logout`。Auth 返回失败时，SDK 保持本地退出并将错误返回给宿主。

Rust 宿主可从 `sdk.native_account()` 获取账号端口，在受信的宿主登录界面调用 `request_code`、`register` 或 `login`。SDK 用现有登记和 Ed25519 证明取得匿名设备会话，通过配置的 Auth issuer 发码及提交凭据。成功后校验并缓存新设备会话，账号端口只返回平台用户引用。应用仍需有效启动票据才能调用 `bind_app`。

```rust,ignore
use mp_sdk_core::native_account::{NativeLoginIdKind, NativeLoginProof, NativeOtpPurpose};

let account = sdk.native_account()?;
let ttl = account.request_code(login_id, NativeOtpPurpose::Register).await?;
// 宿主在 ttl 内收集用户输入的验证码，再提交注册。
let user_ref = account.register(login_id, NativeLoginIdKind::Email, password, otp).await?;
// 已有账号可提交 NativeLoginProof::Password(password) 或 NativeLoginProof::Otp(otp)。
```

口令登录收到 1104 后，宿主以 `NativeOtpPurpose::Login` 请求验证码，再提交 `NativeLoginProof::Otp`。SDK 保留服务端拒绝码和同一个有效的匿名设备会话。认证请求没有自动重放。设备凭据失效，或注册、登录发生网络或回执校验错误时，下一次操作通过新签名证明获取当前设备绑定。已登录设备续期后变为匿名时，SDK 退役旧应用句柄与启动票据。

`AppSession` 是每个 appId 的句柄，所有模块 facade 从它派生，天然带 namespace：

```rust
pub struct AppSession { ns: AppNamespace, sdk: Weak<MpSdk>, epoch: u64 }
impl AppSession {
    pub fn auth(&self) -> AuthClient;                 // §8
    #[cfg(feature = "file")]    pub fn file(&self) -> FileClient;
    #[cfg(all(feature = "media", not(target_arch = "wasm32")))]
    pub fn media(&self) -> SdkResult<MediaClient>;
    #[cfg(feature = "store")]   pub fn store(&self) -> StoreClient;
    #[cfg(feature = "request")] pub fn request(&self) -> TrustedRequestClient;
    #[cfg(feature = "updates")] pub fn track(&self) -> SdkResult<TrackClient>;
    #[cfg(feature = "im")]      pub fn im(&self) -> ImClient;
    #[cfg(feature = "p2p")]     pub fn p2p(&self) -> P2pClient;
    pub fn readiness(&self) -> ReadinessVector;
    pub fn subscribe(&self, kind: EventKind) -> EventSubscription;   // 见 ext-bridge-protocol.md §5
}
```

模块 facade 的关键签名（仅列小程序可见的）：

```rust
impl FileClient {
    pub async fn upload(&self, req: UploadRequest, progress: Option<Arc<dyn ProgressCallback>>) -> SdkResult<FileRecord>;
    pub async fn download(&self, req: DownloadRequest, progress: Option<Arc<dyn ProgressCallback>>) -> SdkResult<LocalFile>;
    pub async fn cache(&self, file_id: &str) -> SdkResult<Option<LocalFile>>;
    pub async fn query(&self, q: FileQuery) -> SdkResult<Page<FileRecord>>;
    pub async fn clear_cache(&self, policy: CachePolicy) -> SdkResult<u64>;   // 只清本 namespace，返回释放字节
    pub fn abort(&self, task_id: &str) -> SdkResult<()>;
}
impl StoreClient {
    pub async fn get(&self, key: &str) -> SdkResult<Option<Vec<u8>>>;        // [搬: app_kv::kv_get]
    pub async fn set(&self, key: &str, value: Vec<u8>, ttl_secs: Option<u64>) -> SdkResult<()>;
    pub async fn delete(&self, key: &str) -> SdkResult<()>;
    pub async fn query(&self, prefix: &str, limit: u32, cursor: Option<String>) -> SdkResult<Page<KvEntry>>; // [新]
    pub async fn clear(&self) -> SdkResult<u64>;
    pub async fn info(&self) -> SdkResult<StoreInfo>;    // 字节数、条目数、上限（默认 10 MiB / appId；超限 1304 `details.quota.name=store_bytes`）
    pub async fn sync(&self) -> SdkResult<SyncReport>;   // feature store + scope store.sync：open.store.sync.push / pull
}
impl MediaClient {
    pub async fn compress_image(&self, options: CompressImageOptions) -> SdkResult<CompressedImage>;
    pub async fn compress_video(&self, options: CompressVideoOptions) -> SdkResult<AppVideoTask>;
    pub async fn transcode_video(&self, options: TranscodeVideoOptions) -> SdkResult<AppVideoTask>;
    pub fn video_task(&self, task_id: &str) -> SdkResult<AppVideoTask>;
    pub fn cancel_video_task(&self, task_id: &str) -> SdkResult<AppVideoTask>;
    pub async fn submit(&self, req: MediaTaskRequest) -> SdkResult<MediaTask>;   // [搬: media/types.rs] op ∈ compress_video | transcode | compose
    pub async fn task(&self, task_id: &str) -> SdkResult<MediaTask>;
    pub fn cancel(&self, task_id: &str) -> SdkResult<()>;
}
impl TrustedRequestClient {
    pub async fn send(&self, req: HttpRequest) -> SdkResult<HttpResponse>;   // 白名单 + Bearer 注入 + 1101 刷新重放一次
}
impl TrackClient {
    pub async fn track(&self, event: LaunchTrackEvent) -> SdkResult<usize>;
    pub async fn track_batch(&self, events: Vec<LaunchTrackEvent>) -> SdkResult<usize>;
    pub async fn pending_count(&self) -> SdkResult<usize>;
    pub async fn flush(&self) -> SdkResult<EventFlush>;
}
```

具备 `store.sync` 授权的启动会话使用当前应用账号的本地 Store。旧的仅限本地 Store 继续使用原有命名空间。SDK 在 SQLite 或 IndexedDB 的同一事务中保存值与待推送变更。待发送批次保存完整请求及请求 ID，回执丢失后可在重开绑定时重放。客户端持久化服务端版本和读取游标，提交一页结果时同时推进游标。

服务端返回冲突时，SDK 将败方值以 `__conflict::{key}` 保存 7 天，并按最新服务端版本重试本地变更。按实际提交的服务端版本确定最终值。SDK 值封装携带绝对过期时间，同步到其他设备时沿用原过期时间。同步日志只记录变更与冲突计数。

原生视频任务由当前 `BoundContainer` 持有。编码器写入任务状态后唤醒该票据的媒体流，流按各逻辑订阅关联的任务 ID 读取快照，并按订阅独立编号。新订阅先读取当前状态，覆盖编码器在注册回调前已完成的情况。票据关闭或解绑后，媒体流丢弃待送快照并发送 `end`。

## 6. 就绪向量

```rust
pub struct ReadinessVector {
    pub foundation: Foundation,          // Cold | Ready | Stopping | Stopped
    pub account: Account,                // Unbound | Binding | Authenticated | ReauthRequired | Revoked
    pub connection: Connection,          // Offline | Connecting | Online | Degraded（仅 im/p2p 面；HTTP 独立）
    pub im: ImState,                     // Disabled | Syncing | CaughtUp | Recovering
    pub p2p: P2pState,                   // Disabled | Stopped | Discovering | Running
    pub store: StoreState,               // Disabled | Ready | Migrating | Failed
    pub capabilities: CapabilitySet,     // 本 appId 审核通过的能力集（清单 `data.capabilities`），用于 3004 门控
    pub contract_release_id: Option<String>,
}
```

规则（doc 29 §5）：各轴独立报告；`foundation=Ready` ≠ 已登录；`im=Disabled` 时 IM 调用返回 `SurfaceDisabled`；`account=ReauthRequired` 时只允许 auth 模块调用；向量变化通过 `EventKind::Readiness` 推送。

## 7. 线程与 runtime 归属

| 规则 | 实现 |
|---|---|
| 每个 `MpSdk` 实例一个 `tokio::runtime::Runtime`（多线程，线程数 `min(4, cores)`，线程名 `mp-sdk-{instance}`） | [参: acp/sdk/bindings-ffi/src/runtime.rs] 的全局 `RUNTIME: Lazy` 改为实例字段；`MpSdkBuilder::runtime` 注入时只持 `Handle` |
| 绑定层异步到底 | UniFFI `async fn`（Kotlin 协程 / Swift async）、Dart port 回调、wasm Promise。SDK 的第一方代码由 `node scripts/ci/sdk-static.mjs` 检查，出现 `block_on` 时报告文件、行号并以 1 退出。 |
| 回调线程 | SDK 在 runtime 线程调用 `ProgressCallback` / 监听器；绑定层负责切到平台主线程（Kotlin `withContext(Main)`、Swift `MainActor`） |
| 阻塞 IO | 文件读写、sqlite 用 `spawn_blocking`；wasm 下单线程，大文件分块 yield |
| shutdown | `Runtime::shutdown_timeout(5s)`；未完成的上传任务写回持久队列 |
| wasm | 无 runtime，`wasm_bindgen_futures::spawn_local`；`single-threaded` feature |

Rust 宿主通过 `MpSdk::shutdown().await` 关闭 Foundation。关闭开始后拒绝新请求，并在取消应用绑定和启动票据之前写回未完成的上传。调用等待最长 5 秒，宿主注入的执行器继续可调度。自有执行器上的关闭调用共用关闭结果，最后一个等待者返回或取消后触发执行器退出。实例进入 `Stopped` 后可在同一存储根构建新实例。单独集成文件传输可调用 `FileManager::shutdown().await` 保存队列进度。

```rust,ignore
let closing = sdk.clone();
sdk.runtime().spawn(async move { closing.shutdown().await }).await??;
```

原生文件队列按需启动一个线程绑定的异步工作线程。该线程并发轮询上传、下载和文件资源任务，支持跨 `.await` 保存线程本地数据的传输实现。文件队列关闭时等待这些任务保存检查点，并在完成或到达截止时间后释放执行器。IM 接收循环的本地执行器随连接结束释放。QTS 批量及定时确认共享确认器的执行器，确认器释放时结束后台工作。浏览器将任务提交给浏览器事件循环。

原生平台 `ImClient` 为每个客户端持有自建执行器。连接、凭据更新、宿主登出及 Dart outbox 回调通过该实例的执行器调度。Dart 平台凭据构造器在接收请求后通过完成回调返回客户端句柄或错误。Rust Foundation 与原生绑定共用自建运行时的线程数、命名和释放逻辑。

旧版绑定的 `SdkClient` 在首次操作时启动本实例的原生执行器。它返回的认证及文件对象持有同一个运行时。独立创建的认证对象建立自己的运行时，由基于该凭据创建的文件对象继承。最后一个绑定对象释放后，运行时结束其剩余任务。

原生绑定在执行器内部使用同一种装箱结果，让不同返回类型共享 Tokio 任务调度代码。绑定在等待完成后恢复请求对应的类型。普通调用随等待者取消，已接受的持久任务保留实例直到完成。固定线程任务仍在目标线程创建并执行非 `Send` future。 [Android 体积与回归](../../handoff/TASK-SNAPSHOT-2026-12-10-f6-android-worker-output.md)

`MessagingClient` 继承认证对象的运行时。独立 P2P 聊天及发现对象各自持有运行时。使用本地请求 ID 的同步消息兼容方法在调用线程执行，绑定的异步导出迁移由 F6 3.3 和 3.4 跟踪。

旧版 UniFFI `MessagingClient` 提供可等待的连接、重连、断开、连接快照及消息与连接监听登记。连接和重连先检查认证，同一个实例在核心客户端锁内变更连接。Swift 可用 `await messaging.setConnectionStateListener(listener: listener)`，再 `try await messaging.connect()`。需要确认关闭结果时，可等待 `messaging.disconnect()` 后读取 `getConnectionState()`。

旧版消息客户端创建可用 Swift `try await MessagingClient.create(apiEndpoint: endpoint, authManager: auth)` 或 Kotlin 协程中的 `MessagingClient.create(endpoint, auth)`。指定更新存储时，等待 `MessagingClient.newWithStorageConfig`。原生存储目录由阻塞线程验证和创建。Rust 调用点保留路径错误详情，Swift 与 Kotlin 可处理 `ConfigurationError`。客户端继续使用该认证实例的执行器。

旧版消息实例的更新存储类型、历史空洞和 E2EE 同步计数均可异步查询。完成协议配置后，宿主可等待 `getLocalDialogsPage(folderId:limit:offset:)` 或按会话 ID 读取同一应用内的摘要。Dart JSON 与原生结果共用存储查询。显式执行 `triggerUpdatesSyncOnce()` 时，实例接收后推进该轮同步。

旧版消息的协议配置和更新监听可等待。实例先在阻塞线程打开更新存储，再初始化协议，成功后一起发布账号、SDK API 和原始 RPC 传输。协议切换与监听更新顺序执行，切换时从旧协议摘除已迁移的监听。Swift 可先调用 `try await messaging.setUpdateListener(listener: listener)`，再等待 `configureProtocolRuntimeWithStorageAndAppId`。Dart 兼容入口暂用原 C ABI。

旧版消息的发送、回复、文件消息、已读、历史查询与本地编辑使用异步入口。配置协议的发送返回本地持久化请求 ID。实例接收发送后继续更新本地消息、元数据和回复引用。历史保留现有游标与缓存规则，导入和导出的文件读写在阻塞线程执行。Swift 可调用 `try await messaging.sendMessage(content: text, recipient: recipient)`，再通过 `getMessage(messageId:)` 读取本地记录。

本地会话成员、输入状态、表情反应、在线状态、设置和缓存清理均可等待。状态使用该消息句柄的锁，与共享认证对象的其他消息句柄各自维护。Swift 可调用 `await messaging.setMessageRetentionDays(days: 7)`，然后读取 `getMessageRetentionDays()`。

已配置协议的旧版调用可异步上报频道垃圾信息、反馈误判和使用原有 protobuf 请求。原始调用从同一协议会话取得授权账号及 RPC 传输。Swift 可等待 `accountSetAuthorizationTtlRaw(requestBytes:)` 并取得 protobuf 响应。错误保留原生绑定的分类。

旧版群组、频道、贴纸和其他兼容入口使用可等待的 UniFFI 导出。兼容会话由认证实例的协议线程推进。各方法保留原有参数校验、返回值和可用能力。Swift 可等待 `sendMessageToPeer(peer:content:)` 获得本地请求 ID。

UniFFI `P2pDiscoveryService` 的启动、停止、已发现设备查询和发现事件提取使用异步调用。实例按顺序处理生命周期和后端事件。宿主结束等待后，已接收的生命周期命令会完成，轮询取得的事件保留在 SDK 队列。Swift 可用 `try await discovery.start()` 启动，再调用 `try await discovery.discoveredPeersJson()`；Kotlin 在协程中调用对应方法。`localAdvertisementJson()` 从本地配置立即生成。

UniFFI `P2pChatService` 的启停、设备票据登记、发送与收件箱读取同样可等待。已接收的启停命令按顺序完成。收件箱先把传输包交给实例缓存，再由当前读取者提取。Swift 宿主可用 `try await chat.registerDiscoveryPeerJson(peerJson: peerJson)` 登记发现结果，通过 `try await chat.sendTextToPeer(accountId: accountId, deviceId: deviceId, content: text, endpointTicket: ticket)` 等待发送回执。

UniFFI 认证提供异步工厂 `AuthManager.create`。登录、凭据恢复、刷新和退出提交给该 SDK 实例，外部调用等待任务完成。查询在异步方法中等待认证状态锁。同步构造器只配置客户端连接参数，供已有调用方继续创建句柄。Swift 用 `try await AuthManager.create(apiEndpoint: endpoint)`，Kotlin 在协程里调用 `AuthManager.create(endpoint)`。

UniFFI `FileClient` 的本地文件元数据和分片控制通过异步锁访问。分片及暂停状态记录在同一个会话中。Swift 使用 `try await fileClient.startChunkedUpload(filename: name, totalSize: size, metadata: nil)`，Kotlin 可在协程中调用 `startChunkedUpload(name, size, null)`。

`FileClient` 的普通上传、元数据上传和完整或 Range 下载在实例的本地运行时完成，支持底层跨等待点保留线程本地数据的协议传输。取消外部 future 会停止关联工作。Swift 可调用 `try await fileClient.downloadRange(fileId: id, startByte: 0, endByte: 1023, progressListener: nil)`。

`completeChunkedUpload` 取出一次性提交的本地会话，由阻塞线程按分片序号组装字节，再用协议执行器上传。文件 SHA-256 计算也使用阻塞线程。Swift 可使用 `try await fileClient.calculateFileChecksum(fileData: data)` 计算摘要，再通过 `verifyFileIntegrity` 核对下载数据。

UniFFI `FileManager` 的队列变更在实例上执行完整的持久化步骤。调用方停止等待后，可以通过异步列表查询已接受任务的状态。Swift 使用 `try await fileManager.enqueueUploadFile(fileData: data, filename: name)` 取得任务。

文件资源任务用可等待的入队、查询、控制和移除方法访问。入队返回资源任务 JSON，请求快照包含重新执行所需的参数。可用文件句柄通过异步 `releaseUsableFile` 释放。

文件消息发送记录使用异步的新增、状态更新、筛选和删除方法。原生 Swift 通过 `try await fileManager.listFileSendRecords(fileId: id, status: "sent")` 获取该文件的本地发送记录。

本地路径导入并上传及直接上传缓存文件使用实例的文件协议执行器。调用方通过异步方法获得服务端文件 ID 和可复用的本地缓存 ID。

本地文件缓存准备可以等待字节或路径写入。Swift 资源 facade 读取获授权的 URL 后等待 SDK 写入，Android 资源 facade 在 IO dispatcher 上读取 URI 再提交字节。调用方在完成时获得缓存路径和文件 ID。

字节准备并上传及获取可用文件使用异步调用。收到上传结果后可使用服务端文件 ID 获取可读的缓存句柄。用毕通过异步释放入口交还句柄。

原生媒体 facade 可等待首要文件与封面句柄。视频与封面上传及自动封面流程通过实例的协议执行器返回视频和封面的文件标识。

高层 FileManager 兼容下载入口支持异步等待。普通下载和重试沿用缓存与操作统计，批量按传入顺序读取并返回首个错误。指定路径的整文件写入由阻塞线程执行，分片路径保留续传日志。Swift 可调用 `try await fileManager.downloadFileToPath(fileId: id, localPath: path, progressListener: nil)`；Kotlin 可在协程中调用 `downloadFileToPath(id, path, null)`。

高层 FileManager 兼容上传通过实例的文件协议执行器运行。直接上传可保存本地元数据，批量上传顺序与输入一致。已有会话的 `resumeUpload` 更新服务端分片进度，需要重传数据的场景使用文件资源或传输队列。Swift 可调用 `try await fileManager.uploadLargeFile(fileData: data, filename: name, progressListener: nil)`。

原生缓存控制和查询提供异步入口。查找或下载缺失文件由实例的本地协议执行器处理，清理和索引对账在实例上完成后返回。Swift 可用 `await fileManager.clearCache()` 清理，再通过 `await fileManager.getCacheSize()` 获取总大小。按文件 ID 移除兼容记录用 `clearCacheForFile`，清理持久化原件及派生文件用 `removeCachedFileFamily`。

媒体任务和合成任务可以异步等待终态。调用方停止等待后，已接收的任务继续记录结果。可在另一协程中按状态查询任务，并用任务 ID 请求取消运行中的作业。Swift 使用 `try await fileManager.enqueueMediaTaskJson(requestJson: request)`，Kotlin 在协程里调用 `enqueueMediaTaskJson(request)`。

应用会话的 `MediaClient::compose_video` 使用同一时间线协议。`source.file_id` 指向应用可以读取的 Open API 已发布文件。SDK 使用当前票据的 `file.read` 授权下载各个素材，再将任务目录内的路径交给宿主注册的合成处理器。处理器结束后校验分配的输出路径及 MP4 文件，并清理暂存素材。任务取消后等待处理器退出，回收未发布文件。

导入本地媒体、探测媒体及解码 WebM 首帧、PNG 或 RGBA 序列均可异步等待。SDK 解码在缓存线程上完成，Swift 播放器从后台准备首帧，再在主线程显示当前加载结果。Kotlin 播放器由 UI 协程调用。Swift 示例使用 `try await player.loadFromFileManager(fileManager, fileId: id, autoplay: true)`。

独立使用文件模块时，Swift 用 `try await FileManager.create(fileClient: client)` 初始化缓存，Kotlin 在协程中调用 `FileManager.create(client)`。从已初始化的 SDK 获取文件管理器时等待 `getFileManager()`，返回的句柄继承该 SDK 的实例运行时。

平台媒体处理器和合成处理器的设置在等待完成时已对后续任务生效。Swift 用 `await MpFileResourceFacade(fileManager: manager)` 创建资源 facade，Kotlin 用 `MpAndroidFileResourceFacade.create(context, manager)`。两端均在返回前完成原生处理器注册。

原生 `SdkClient` 的初始化、关闭、重启及前后台切换在实例运行时依次完成。宿主停止等待后，已接收的生命周期变更继续执行。硬暂停计时器和前台恢复共用实例的生命周期锁，前台恢复等待正在进行的关闭。Swift 可调用 `try await client.initialize()`，再通过 `await client.isReady()` 查询状态。Kotlin 在协程中调用 `initialize()` 和 `isReady()`。

SDK 配置、统计、功能开关与事件订阅通过异步接口访问。文件统计、缓存清理和备份文件读写使用阻塞线程。备份只包含 SDK 配置、功能开关和订阅数据，导出与恢复共用生命周期锁读取或更新这些状态。Swift 可用 `try await client.exportData(filePath: path)` 生成 JSON，再通过 `try await client.importData(filePath: path)` 恢复。

SDK KV、待处理请求及更新同步入口可异步等待。应用进入暂停状态后拒绝提交新的应用操作。已开始的请求重试由线程绑定的协议执行器推进到终态，避免调用方停止等待后留下发送中状态。Swift 可用 `try await client.kvSet(key: key, value: data)` 写入应用 KV，再通过 `try await client.pendingRequestCount()` 查询队列深度。Android JNI 平台入口在调用线程登记 JVM 和 Context。

## 8. 凭据提供者与命名空间

```rust
pub struct AppNamespace { app_id: String }   // 规范 appId：取 dist.launch.check 返回的 app_id（别名启动也归一到 mp_app_…，全局唯一）
impl AppNamespace {
    pub fn new(app_id: &str) -> SdkResult<Self>;   // 校验 mp_app_ 与规范 Crockford UUID
    pub fn app_id(&self) -> &str;
    pub fn kv_prefix(&self) -> String    { format!("appkv::v1::{}::", self.app_id) }
    pub fn file_dir(&self, root: &Path) -> PathBuf { root.join(&self.app_id) }   // root = 实例 storage_root，实例之间已隔离（P-ENV-ISO）
    pub fn im_scope(&self) -> String     { format!("im::{}", self.app_id) }
    pub fn token_key(&self) -> String    { format!("tok::{}", self.app_id) }
}
```

Rust `AppKv` 从实例存储和已解析的 `AppNamespace` 构造，使用相同的 KV envelope 和 TTL。宿主可以用 `AppKv::new(&instance_storage, &namespace).set("theme", b"dark").await?` 写入应用专属键。已有数值 app ID 调用保留原物理键。

绑定后的 Rust 宿主用 `AppSession::store()` 取得本次启动票据的 KV 门面。票据必须批准 `store`，操作执行前重新验证应用绑定代数及票据。实例首次访问时打开应用专属的 SQLite 或 IndexedDB，读写使用规范 KV 前缀。过期记录读取为空。解绑时可保留数据，或清除该应用的持久化存储。旧句柄在解绑后失效。

```rust,ignore
let store = session.store()?;
store.set("theme", b"dark".to_vec(), Some(3600)).await?;
let theme = store.get("theme").await?;
store.delete("theme").await?;
```

| 面 | CredentialProvider | 持有 | 刷新 |
|---|---|---|---|
| 设备会话 | `DeviceSessionProvider` | `device_key`（`dist.device.register`）、`mpdv_` 设备会话（`oauth.device.session`） | 24h；过期前 1h 或收到 3414 时重做 challenge / session；`device_key` 吊销 → `Revoked` |
| 清单令牌 | `ManifestTokenProvider` | `mpmt_`（`dist.device.register` 返回，30 天） | 到期前 7 天 `dist.manifest_token.rotate`，新旧并存 7 天 |
| 用户（宿主映射） | `HostMappedProvider` | `host_user_token` → `oauth.device.session(host_user_token)` | 宿主 `request_refresh` 后重做 session |
| 用户（平台原生） | `NativeAccountProvider` | `oauth.native.login` 绑定的设备会话 | 口令 / OTP 重登 |
| 小程序用户 token | `AppTokenProvider`（按 appId） | `client_id=<app_id>.sdk` 的 `mpat_` / `mprt_` 族（`oauth.token.device`） | `oauth.token` refresh（`Authorization: Device`），1101 / 401 单飞 |
| 管理面 | `ManagementCredentialProvider` | Bearer JWT（D18） | `auth.refresh`，单飞；见 `console-sdk.md` |

同一进程两个 `MpSdk`（不同 host_key / base_url）互不共享 provider、Store 路径、token（`P-ENV-ISO`）。

Rust 映射宿主通过 `MpSdkBuilder::host_user_token_provider(Arc<dyn HostUserTokenProvider>)` 接入现有登录缓存。Foundation 构建及无效票据请求均不调用缓存。有效票据绑定先用显式 `BindOptions.host_user_token`，省略时读该端口。已配置的缓存为空时返回 9011，由宿主取得令牌后重试。绑定或已绑定设备续期收到 3414 时，SDK 在释放设备锁后调用 `request_refresh(HostTokenRefreshReason::Rejected)`。宿主应立即返回，再异步取得新令牌。已绑定账号可调用 `MpSdk::update_host_user_token`。同账号保留现有应用会话，换账号继续遵守原有重新绑定校验。

应用 OAuth 回执由实例内的应用绑定和 scope 集合持有。即使同一进程中 app ID 和 scope 同时相同，另一实例的 SDK 子客户端仍需用自己的设备授权请求凭据。解绑使指定应用代数的凭据门面失效，退出清除当前实例剩余应用的授权缓存。

Rust 宿主可通过 `MpSdkBuilder::secure_credential_store` 注入受保护的存储。只有取得 `offline_access` 的应用刷新令牌会持久化。记录按分发 origin、Auth issuer、宿主密钥标识、SDK 存储根和登记设备分区，内部再按账号、应用和规范化 scope 集合隔离。访问令牌、设备会话、PKCE 验证串和授权码留在内存。

原生统一 `SecureStorage` 回调接收不透明命名空间和 SDK 固定的 `grants` 键。Swift、Kotlin 和共享 C ABI 使用同一个刷新记录键。UniFFI 原有凭据端口通过相同的存储工作线程与生命周期规则接入。

冷启动先重新验证应用票据和设备账号，之后才能从受保护的存储恢复刷新令牌。每次刷新都先持久化移除旧令牌，再调用 OAuth 兑换。兑换结果不确定时，下一次获取走新的授权流程。成功兑换后，SDK 保存通过验证的新刷新令牌。解绑清除本应用的凭据，退出清除整个 SDK 账号的凭据。普通关闭等待正在执行的持久化写入，保留可恢复的刷新令牌。

宿主存储需要在返回前提交替换或删除，同一凭据命名空间由一个活跃 SDK 进程独占。没有注入端口的宿主使用进程内缓存。SDK 不会把刷新记录写入普通 KV 或应用文件。 [持久化合同与复验](../../handoff/TASK-SNAPSHOT-2026-12-03-f6-app-refresh-storage.md)

启用原生 `p2p` 时，`AppSession::register_p2p_endpoint` 要求启动票据批准 `p2p` 和当前 IM 会话。SDK 从平台获取新设备证书，确认回执的应用、账号和设备与已认证 Wire2 通道一致，通过登记时配置的 `DeviceSigner` 签署端点 ID。重新调用会更新端点与证书。租户停用 P2P 时，端点登记返回 9012，已有普通 IM 通道保持可用。

```rust,ignore
use im_protocol::protocol::P2pEndpointInfo;

let registered = app_session.register_p2p_endpoint(P2pEndpointInfo {
    endpoint_id,
    endpoint_ticket,
    ..Default::default()
}, 60).await?;
```

Web 宿主的 `MPP2P` 直连与发现入口返回 9012。可选的旧版邮箱兼容接口使用创建存储句柄的浏览器事件循环。

原生 `AppSession::p2p()` 按启动票据校验 `p2p` 能力。`P2pClient::discover()` 通过当前应用的 Wire2 通道查询服务端在线设备，排除调用设备，并按当前账号标记 `same_user`。租户策略在服务端核对，解绑后旧句柄失效。Web 即使启用 `p2p-iroh` feature 也不链接 Iroh，`AppSession::p2p()` 返回 9012。

```rust,ignore
let peers = app_session.p2p()?.discover().await?;
```

启用原生 `p2p-iroh` 后，`P2pClient::listen().await` 在 SDK 实例的执行器绑定 Iroh 端点，使用同一份已验证证书完成本地认证配置和网关登记。并发调用复用当前票据的端点。登记有效期为 120 秒，90 秒后再次调用会登记新端点。解绑、票据关闭、登记失败和监听到期会关闭端点。

```rust,ignore
let client = app_session.p2p()?;
let local_peer = client.listen().await?;
```

原生 `connect` 通过当前 Wire2 通道查询目标设备的最新端点，检查它仍与发现回执匹配，然后完成双向设备认证。连接的 `send` 接受至多 64 KiB 的加密字节。收到 QUIC 流回执时返回 `Sent`。已认证链路断开或 15 秒内未收到回执时，SDK 用当前 Wire2 设备将原密文和 trace ID 提交至目标邮箱，收到回执后返回 `Queued`。邮箱条目由 SDK 请求保留 24 小时。`receive` 只返回发往本监听端点的应用载荷，发送者账号和设备引用来自已验证的设备证书。

```rust,ignore
let connection = client.connect(&peer.id).await?;
let receipt = connection.send(encrypted_payload).await?;
let messages = client.receive().await?;
```

原生 `mailbox_sync` 从当前 Wire2 设备拉取待处理密文。默认单批 100 条，服务端上限 500 条。应用处理后调用该批的 `acknowledge`，SDK 复核当前的应用、账号和设备。未确认的条目会再次返回。相同批次的重复确认会将先前已删除的条目标为缺失。

```rust,ignore
let batch = client.mailbox_sync(Some(10)).await?;
for item in batch.items() {
    process_encrypted_item(item).await?;
}
batch.acknowledge().await?;
```

原生 `P2pClient::on_peer()` 返回独立订阅。调用 `next().await` 时查询当前在线目录，同一个订阅每 3 秒最多查询一次。设备出现时返回 `Found`，离开目录时返回 `Lost`。同设备的地址更新沿用设备标识。目录查询出错时保留上次状态；应用解绑或启动票据到期会结束等待。

```rust,ignore
let mut events = client.on_peer()?;
let event = events.next().await?;
```

原生 `IrohNativeP2pTransport::with_certificate_identity` 使用 `mp-p2p/1` 的首个双向流交换平台设备证书及独立随机挑战。校验使用本地可信 issuer 公钥和当前证书的租户、宿主。设备签名覆盖 QUIC 连接派生值、双方随机挑战、双方证书摘要及签名者角色。接收端确认双方证明后才接收载荷。拨号前，SDK 核对目标票据中的 Iroh ID 与登记端点。

原生 `AppSession::p2p_certificate_identity()` 复用当前 Wire2 账号和设备绑定。SDK 从已配置的 Auth origin 匿名请求 `/.well-known/jwks.json`，限制响应为 64 KiB，并禁止重定向。证书对应的 Ed25519 issuer 公钥必须存在于该响应，证书内设备公钥须与登记签名端口一致。

```rust,ignore
let identity = app_session.p2p_certificate_identity().await?;
let transport = IrohNativeP2pTransport::with_certificate_identity(identity);
transport.start(&local_peer).await?;
```

**AuthClient（OAuth 2.0 授权码 + PKCE）**：

```rust
impl AuthClient {
    /// 返回 client_id=<app_id> 的 code + verifier 给小程序 JS（D13），供开发者服务器兑换；SDK 自用 token 另走 client_id=<app_id>.sdk 静默授权 + oauth.token.device（§14 决定 1）
    pub async fn authorize(&self, scopes: &[Scope], prompt: Prompt) -> SdkResult<AuthorizeResult>; // {code, code_verifier, granted_scopes, expires_in}
    pub async fn login(&self) -> SdkResult<LoginCode>;              // = authorize([openid], Silent)，兼容 wx.login / code2session
    pub async fn get_user_info(&self, with: &[Scope]) -> SdkResult<UserInfo>;   // oauth.userinfo，按 scope 裁剪
    pub async fn get_authorizations(&self) -> SdkResult<Vec<Authorization>>;    // open.authorizations.list
    pub async fn revoke(&self, authorization_id: &str) -> SdkResult<()>;
    pub fn open_authorizations(&self) -> SdkResult<()>;             // SDK UI Kit 页面
    pub async fn session(&self) -> SdkResult<SessionSnapshot>;      // {openid, unionid?, scopes[], account_state}
}
```

### Rust 设备会话

宿主通过 `MpSdkBuilder::auth_issuer` 配置受信任的 Auth origin。省略时使用平台 origin。原生签名请求在 SDK 实例的执行器发出，禁止重定向。签名正文包含与 `X-Request-Id` 相同的 UUIDv7，同秒发出的两次独立请求各有签名，服务端仍可拒绝原请求的重放。

宿主传入稳定设备标识及实现 `DeviceSigner` 的 Ed25519 密钥端口。可在多个应用绑定流程中共享同一个设备会话提供者。它在首次使用时登记设备，使用 `challenge ‖ HTTPS issuer` 完成证明，按同一个宿主用户绑定复用会话。首次登记的 `mpmt_` 由 `initial_manifest()` 返回，凭据值只借出给请求调用方。

```rust,ignore
let provider = DeviceSessionProvider::new(&sdk, &device_id, "ios", device_signer)?;
let mut device = provider.current(host_user_token.as_deref()).await?;
if let Err(error) = call_platform(device.token()).await {
    if error.error_code() == 3414 {
        device = provider.refresh_revoked(&device, host_user_token.as_deref()).await?;
    } else {
        return Err(error);
    }
}
```

`current()` 在服务端有效期剩余一小时内重新签发。收到 3414 时传入被拒绝的会话，并发收到同一旧会话拒绝的调用可以共享新回执。应用绑定收到 1206 时返回原错误，并将账户状态更新为 `Unbound`。

`provider.manifest_tokens().current().await?` 在清单令牌剩余七天或更短时执行签名轮换，并发请求共享成功回执。轮换与设备登记使用同一个 Ed25519 密钥端口，完成后更新实例内的令牌缓存。

轮换遇到网络错误、超时、1003 或 1005 时，SDK 可以继续使用尚未过期的现有清单令牌。设备或验签被明确拒绝时，调用返回对应平台错误码。

### Rust 在线启动

用 `MpSdkBuilder::device(device_id, "ios", device_signer)` 为实例配置设备身份。启动流程在第一次使用时登记设备，按 `prepare_launch_with` 提供的宿主版本和 locale 请求分发服务。成功回执中的 `LaunchPlan.app_id` 是规范 ID，宿主用它打开对应容器。发布清单 URL 只有 `mt` 与 `lang` 两个参数。

```rust,ignore
let plan = sdk.prepare_launch("demo_app").await?;
if let (Some(ticket), Some(app_id)) = (&plan.ticket, &plan.app_id) {
    sdk.verify_launch_ticket(ticket, app_id)?;
    let authz = sdk.launch_policy(ticket, app_id)?;
    // 宿主在容器关闭时调用 sdk.close_launch_ticket(ticket, app_id)。
}
```

SDK 本地票据索引以 SHA-256 摘要记录应用归属、过期时间、审批能力、scope 和域名。在线拒绝时透传 reason 和 action，撤销该 SDK 已识别的应用票据。票据验证失败返回 1302 并记录脱敏信息。在线启动所用的样本含请求、成功和错误信封。 [启动检查样本](../../contracts/fixtures/dist/launch.json) [清单样本](../../contracts/fixtures/dist/manifest.json)

### Rust 应用会话

宿主使用启动回执中的规范 ID 和当前票据绑定应用。宿主映射账户提供 `mphu_`，已绑定平台账户的设备可省略该字段。相同应用、票据与宿主凭据的并发调用共享一次设备会话交换。 `MpSdk::subscribe_readiness()` 提供 SDK 实例状态，`AppSession::readiness()` 同时返回票据批准的应用能力。

```rust,ignore
use mp_sdk_core::app_session::BindOptions;

let plan = sdk.prepare_launch("demo_app").await?;
if let (Some(ticket), Some(app_id)) = (&plan.ticket, &plan.app_id) {
    let session = sdk
        .bind_app(app_id, BindOptions {
            launch_ticket: ticket,
            host_user_token: Some(host_user_token),
        })
        .await?;
    let user_ref = session.user_ref()?;
    let readiness = session.readiness()?;
    // 应用绑定结束时保留本地文件。
    sdk.unbind_app(app_id, true).await?;
}
```

解绑作废该应用的句柄和票据。原生宿主传入 `keep_data=false` 会清理该应用在专用存储根下的文件目录。交互式登录、应用 Store 与 IM 生命周期由相应模块接入。

### Rust 应用 OAuth 令牌

宿主 Rust 代码调用 `AppSession::token_provider` 选择启动票据批准的 scope。SDK 以当前已绑定的设备会话发起 `<app_id>.sdk` 静默 PKCE 授权，并在配置的 Auth origin 兑换凭据。需要刷新族时同时请求已批准且已同意的 `offline_access`。

```rust,ignore
let tokens = session.token_provider(&["im.session", "offline_access"])?;
let response = tokens
    .with_access(async |receipt| trusted_request(receipt.access_token()).await)
    .await?;
```

调用方在业务端点返回 1101 时交给 `with_access` 重试一次。同一应用绑定和 scope 集合共享刷新结果。刷新发出后，SDK 即退役旧刷新凭据。若结果无法确认，下一次主动取凭据通过新 PKCE 授权恢复。凭据暂存在 SDK 实例内的应用绑定中。Native 和浏览器宿主代码应通过受控接口使用凭据。

### IM 凭据交换

宿主通过 `MpSdkBuilder::im_wire2` 提供 Wire2 宿主应用引用和独立、持久的 X25519 私钥。已绑定应用调用 `AppSession::im()`，SDK 检查启动票据的 IM 能力及 `im.session` scope，复用登记的设备签名端口。成功后在 `AppSession::readiness()` 报告连接为 `Online`。

```rust,ignore
let sdk = builder.im_wire2(wire_app_ref, noise_private_key).build().await?;
let session = sdk.bind_app(app_id, bind_options).await?;
let im = session.im().await?;
let runtime = im.runtime()?;
let renewals = im.subscribe_renewals();
```

部署有固定 WSS 地址时，宿主可用 `builder.im_wire2_with_expected_gateway(wire_app_ref, noise_private_key, expected_url)?`。SDK 在首次连接、重连和续期时校验 Auth 给出的地址。地址配置也参与 SDK 实例复用判断。 [真实 HTTP 合同](../../../sdk/core/tests/platform_device_session.rs)

Rust 宿主需要显式选择加密模式时，可调用 `session.im_with_encryption(ImEncryption::Plain)`。`ImEncryption::E2ee` 返回 9012，请求会在申请凭据和打开 Wire2 通道之前结束。已打开的 PLAIN 会话仍可继续使用。

同一应用绑定及容器票据共享连接。续期重新取得适用的 `mpat_` 和设备会话，仍沿用 Noise 通道。网关重查新旧授权，要求同一租户、账号、已登记设备及 OAuth 客户端。关闭票据、票据到期或解绑会停止读取、续期和底层传输。

#### Rust 应用消息与断线恢复

连接认证后，SDK 为当前票据及已验证的 Wire2 账号和设备装配本地同步库。原生 SQLite 库在应用目录内，`unbind_app(app_id, false)` 清理该目录。并行票据各自拥有游标，同票据断开后再次调用 `session.im()` 从已提交的 PTS、QTS 与 SEQ 恢复。Web 构建沿用 WASM Updates 存储工厂。未启用 WASM SQLite 的构建使用内存存储。

原生异步 SDK 在阻塞线程打开和迁移 IM SQLite 存储。独立的消息、会话、游标及维护操作异步取得连接访问权，然后在阻塞线程执行 SQL。直接集成存储时，宿主可在 `spawn_blocking` 中调用 `RusqliteUpdatesStorage::open_with_app_id`，再对返回的存储使用异步 `UpdatesStorage` 方法。`try_commit_owned_batch(Box::new(batch)).await` 允许 SQLite 在同一阻塞线程执行完整事务，供账户差分、实时推送、Wire2 历史页、会话快照、收件箱游标和缓存恢复使用。账户批次提交后在释放账户锁前发布内存游标或恢复标记。缓存重建按持久代数加载基线，并保留设备原有 QTS。

直接使用 `try_commit_batch(&mut batch).await` 时，回调可读取和修改调用方的借用数据。SQLite 事务及其操作在同一阻塞线程执行，回调只调用事务视图上的存储接口。取消等待会关闭事务请求通道，工作线程在恢复连接前回滚本次写入。

网络中断后，同一票据调用 `session.im()` 时，SDK 重新向 Auth 取凭据。应用、账号、设备和 Noise 密钥匹配时，新握手带上一次性的 Wire2 恢复令牌及 PUSH 位置。恢复成功后，首次续期以网关确认的旧会话到期时间为准。恢复令牌过期时，网关使用同次握手附带的新凭据认证。显式断开后的下一次调用走完整认证。

本地断链合同 `should_resume_bound_app_im_after_bearer_loss` 在真实 WSS、OAuth 与 PG17 上切断收件端连接，继续保留发件端。收件端重新上线并报告 `CaughtUp` 后，测试直接读取 SQLite，核对连续五条离线消息和 PTS 差值。`APP_IM_RESUME_DIFFERENCE_PASS` 是成功回执。

`AppSession::readiness()` 分开报告连接和 IM 同步状态。连接认证后为 `Online`，当前连接首轮差量入库前为 `Syncing`，提交后为 `CaughtUp`。连接关闭后，同一票据重新获取 IM 运行时可以恢复同步。宿主可用 `catch_up()` 调度新一轮差量，用 `register_update_listener` 接收已提交的消息事件和差量事件，并用 `unregister_update_listener` 解除订阅。获得新运行时后重新注册监听器。

`AppSession::subscribe_readiness()` 为当前绑定与启动票据提供就绪事件。宿主用 `current()` 读取初始快照，用 `next()` 等待不同的快照。事件序列化为 `{"kind":"readiness","vector":{…}}`，可用在 `MPUpdate.onEvent` 的 payload。相邻变化可以合并为最新快照。网络断开、重连和差量提交沿用同一票据的订阅。解绑、票据关闭或到期会唤醒等待，并返回该会话对应的失效错误。

```rust,ignore
let mut readiness = session.subscribe_readiness()?;
let current = readiness.current()?;
let event = readiness.next().await?;
let payload = serde_json::to_value(event)?;
```

长连合同从公开的 `AppSession::im()` 打开真实 WSS。应用就绪事件与每 5 秒的读取均应保持 `Online/CaughtUp`。测试核对原 Noise 会话、Wire2 心跳，以及网关确认的续期时间。标准凭据使用 900 秒 TTL，长连窗口覆盖自动轮换 `mpat_` 的时点。

```sh
cargo test --locked -p mp-server --no-default-features \
  --features diesel-backend,protocol-storage-postgres,im,redis-cache \
  --test im_platform_device_id_postgres_test \
  should_keep_bound_app_im_ready_for_twenty_minutes -- --ignored --exact --nocapture
```

`send` 使用在线 Wire2 v2 批量发送。宿主等待 `CaughtUp` 再发送，网关在同步基线建立前返回 `428 SYNC_BASELINE_REQUIRED`。调用方为每条消息提供非零 `random_id`，重试同一消息时复用该 ID。密封消息返回 9012。`history` 读取 PLAIN 私聊的本地覆盖区间，缺页时向网关取回。

在可恢复的承载中断后，应用会话保留已认证的本地历史读取授权，读取时继续校验绑定和启动票据。原生应用的 `AppImSession::disconnect()` 同样可暂停网络并保留本地访问。协议撤销或应用会话结束后，原句柄不能继续读历史。

```rust,ignore
let im = session.im().await?;
im.register_update_listener(listener.clone())?;
let receipt = im.send(MessagesSendRequest {
    envelopes: vec![plain_envelope],
    ..Default::default()
}).await?;
let history = im.history(MessagesGetHistoryRequest {
    conversation: Some(conversation),
    limit: 20,
    ..Default::default()
}).await?;
im.unregister_update_listener(&listener)?;
```

#### 稳定群创建与当前群读取（实施中）

原生 `AppImSession::queue_group_creation(operation, title, invited_users)` 先保存不可变的 UUID 和请求字节，独立于文本发件箱恢复；`group_creation_status` 保留 Queued、Created 或 Rejected。未知确认继续重用原操作，不能把传输编号当作最终群引用。原生持久化及三账号真实 Auth/WSS 的同键恢复合同见 [稳定群操作 API](../../../web/apps/im/docs/group-operations-sdk-api.md)。

`AppImSession::queue_group_role_change(operation, group_id, target_user, is_admin)` 和 `group_role_status(operation)` 使用同一持久队列和原始启动票据。SQLite 版本 2 在事务中保留旧操作顺序及回执，角色确认要求确切的群引用及完整的成员版本。宿主将操作回执用于恢复，将当前群视图用于展示角色。 [角色变更 API 与示例](../../../web/apps/im/docs/group-operations-sdk-api.md#原生稳定角色变更)

`im::group_view::fetch_current_group(&transport, group_id)` 单独读取当前授权基本群，返回 CurrentGroupView、GroupMember 和 GroupMemberRole。应用/调用者来自已验证的 v2 transport，资料 revision 与 member_revision 保持完整 i64 且拥有独立计数器域；兼容 int32 版本、消息 PTS 和状态资源 rev 不参与补齐或比较。当前成员的角色、邀请者和 wire 时间按实际构造读取；用户资料单独加载。接口和示例见 [当前群 API](../../../web/apps/im/docs/current-group-api.md)，实现与验收状态见 OpenSpec 任务快照。

`AppImSession::current_group_view(group_id)` 使用本实例 runtime 与原始 ImLease，发送前检查、等待中取消、返回后复核；关闭原票据为 1302，解绑为 9010。下层投影不反向依赖 session，不从旧建群回执恢复当前权限。当前三账号实测是公开低层 SDK 查询，完整 Foundation/Auth 生命周期及浏览器导出仍待验收。


该读取路径不修改旧 LocalChat 的必填字段或 raw 查询合同。群列表的持久投影、角色写入、更新传播、WASM 导出和 Web 群入口继续单独验收；新的 WASM 构建保持暂停。

#### 普通群消息更新

应用通过 `AppImSession::register_update_listener` 订阅已提交的账号更新。`SdkUpdate::NewMessage` 中 `peer_type == 2` 表示普通群，`peer_id` 是群 ID，`message_id` 是完整的会话序号。实时推送与 `updates.getDifference` 使用相同的时间线键。账户 PTS 在同一事务中推进。成员移除触发 `HistoryInvalidated`，原因值为 `group_membership_removed`。范围为该群的整条时间线，随后可能收到清空消息摘要的 `DialogUpdated`。

```rust,ignore
// In the registered UpdateListener:
match update {
    SdkUpdate::NewMessage { message } if message.peer_type == 2 => {
        show_group_message(message.peer_id, message.message_id, message);
    }
    SdkUpdate::HistoryInvalidated { peer_type: 2, peer_id, .. } => {
        clear_group_timeline(peer_id); // 0 denotes a reset of all cached groups.
    }
    _ => {}
}
```

群更新保留原始信封和完整序号。缓存内容受同一应用、账号、设备作用域和成员移除状态约束。应用会话的群历史逐页通过独立网关校验当前成员资格与可见历史区间。成员状态、账户重建代次或连接在请求期间改变时，SDK 取消该请求。网关对离群账号返回 404。

```rust,ignore
let group = im.history_conversation("chat:9007199254740993")?;
let page = im.history(MessagesGetHistoryRequest {
    conversation: Some(group),
    before_conv_seq: 9007199254741000,
    limit: 30,
    ..Default::default()
}).await?;
```

Web 绑定源码的 `history("chat:<id>", query)` 使用同一应用会话路径，锚点和返回序号都使用十进制字符串。新的 WASM 生成包仍待构建和浏览器验收。

独立浏览器 IM 使用实例级 `MessagingClient`。当前群资料导出返回 `appId`、`callerId`、`groupId` 与 `title`。浏览器在展示群前复核当前实例身份。消息更新刷新该群的授权历史。群撤权的 `history_invalidated` 事件提供十进制 `group_id`，前端可立即清除对应活动内容。

`edit_basic_group_info` 通过当前 Wire2 transport 单独写入群名称或简介，并校验提交回执。浏览器绑定 `editWire2BasicGroupInfo` 复核原连接是否仍有效，`getWire2BasicGroupRoster` 提供十进制资料版本 `infoRevision` 和当前调用人的 `canEditInfo`。 [接口与示例](../../../web/apps/im/docs/group-operations-sdk-api.md#普通群资料编辑)

```ts
const group = await client.getCurrentBasicGroup('9007199254740993');
const conversation = `chat:${group.groupId}`;
const history = await client.getHistory(conversation, { limit: 30 });
await client.queueWire2Text(conversation, clientMessageUuidV7, text);
```

Web 应用仅在当前 SDK 提供 `getCurrentBasicGroup` 时开启群会话投影。群已读回执与群成员管理继续单独接入。

Wire2 连接协商 `im.dialogs.basic_groups.v1` 后，SDK 在 `messages.getDialogs` 请求中设置 `include_basic_groups`。新设备从账户基线开始发现普通群。已有私聊快照的设备从第一页补扫，在旧检查点可用期间仍可读原私聊数据。SDK 与页内会话一起保存分页模式和下一页游标，重连时沿用同模式的已提交游标。接入旧网关或省略该选项时收到私聊页。类型化群摘要保存群 ID 和排序信息，群资料和历史由在线授权接口读取。

#### 原生 Rust 发件箱

已取得的 `AppImSession` 可在连接中断时调用 `queue_message`。SDK 在本地提交后返回，按应用、Auth origin 及已验证的 Wire2 账号与设备保存队列。新连接打开时会按入队顺序提交待发送消息。输入使用 UUIDv7，SDK 为它生成固定的 Wire2 `random_id`。重复提交相同内容复用本地状态，复用 ID 提交不同内容返回 409。应用解绑并选择清理本地数据时同时清理发件箱。

`outbox_status` 返回 `Queued`、`Sent(SendResult)` 或 `Rejected { code }`。SDK 收到匹配的服务端回执并写盘后才报告 `Sent`。连接问题或不确定的回执保留原始请求，退避后复用同一请求重试。

回复、回应和文件引用消息收到服务端 403 或 404 时，原操作以 `Rejected { code }` 结束，发件箱继续处理下一条。重试原 UUIDv7 仍返回保留的拒绝结果。原生与浏览器发件箱共用这一回执处理逻辑。

服务端已经提交消息但连接在回执到达前中断时，宿主仍会看到 `Queued`。同一账号和设备重新打开发件箱后，SDK 重发该消息的原始信封和 `random_id`，并将服务端返回的原消息位置写入回执。待发消息随后继续按入队顺序发送。

```rust,ignore
let client_message_id = uuid::Uuid::now_v7();
im.queue_message(client_message_id, plain_envelope).await?;
let state = im.outbox_status(client_message_id).await?;
```

#### 原生宿主 `ImClient.send`

Swift、Kotlin 和 Dart 的 `ImClient` 在认证后调用 `configureOutbox(storageRoot)`，传入宿主专用的绝对目录。SDK 按认证服务、Wire2 应用、账号和设备选取 SQLite 文件。连接关闭后，已配置的句柄仍可以入队和查询。再次认证并以同一目录打开新句柄时，SDK 恢复待发送请求。退出宿主账号后，原句柄的本地访问随授权一起关闭。

`send(conversation, clientMessageId, text)` 接收 `dm:<小用户号>:<大用户号>`、UUIDv7 和普通文本，返回代表本地提交完成。`sendStatus` 返回已入队、已送达或拒绝，已送达回执包含完整的 64 位 `convSeq`、`randomId`、`pts` 和服务端毫秒时间。重试同一消息时复用 UUIDv7。相同 ID 提交不同内容时，Swift 和 Kotlin 收到 `AlreadyExists`，Dart 收到 API 409。

```swift
try await client.configureOutbox(storageRoot: storageDirectory.path)
try await client.send(conversation: conversation, clientMessageId: clientMessageID, text: "你好")
let status = try await client.sendStatus(clientMessageId: clientMessageID)
```

#### 浏览器发件箱

已完成 Wire2 v2 认证的 Web `MessagingClient` 可调用 `queueWire2Text`。IndexedDB 按网关和应用建立数据库，按认证后的账号和设备隔离记录。SDK 等本地事务提交后返回，即使 WebSocket 已关闭仍可用当前句柄入队。页面刷新后需重新认证同一账号和设备，SDK 随新连接恢复待发请求。宿主主动退出后，现有客户端需要重新认证才能访问队列。

`getWire2OutboxStatus` 返回 `null` 或与原生版一致的三种投递状态。已发送状态的 `convSeq`、`randomId` 和 `pts` 使用十进制字符串。Web 和原生版通过同一逻辑为 UUIDv7 生成 Wire2 幂等键，并只在收到匹配回执后确认投递。

```ts
await client.queueWire2Text(conversation, clientMessageId, "你好");
const status = await client.getWire2OutboxStatus(clientMessageId);
```

Rust WASM 的应用会话使用相同的 IndexedDB 发件箱。应用级 `unbind_app(app_id, false)` 清理自己的发件箱。

`ImCredentialProvider` 接收受信任的 Auth origin。使用当前的 `mpdv_` 设备会话。若同时传入小程序 `mpat_`，请求使用 `Authorization: Bearer` 和 `X-Device-Session`。两种方式都会委托宿主使用登记的 Ed25519 设备密钥签名，绑定当前设备会话摘要和独立持久化的 X25519 公钥。

宿主可以直接打开已认证的 IM 运行时。该入口使用 Auth 回执中的 WSS 地址、服务端公钥和协议 App ID，要求网关协商 `im.envelope.v2`。原生 WebSocket 使用系统信任与内置公开根校验证书。

原生 Wire2 传输在 WebSocket 接收一个二进制帧后确认该次写入的字节数。发送循环随后单独等待刷写完成。底层 TCP 回压只延迟刷写，下一次轮询继续推进已接受的帧。发送或刷写失败按传输错误结束连接，由既有重连和发件箱恢复逻辑处理。

```rust
let (runtime, renewals) = provider
    .connect(wire_app_ref, device_session, app_access_token, noise_private_key, device_signer)
    .await?;
// 使用 runtime 构建 IM 客户端，与宿主会话一同管理生命周期。
runtime.disconnect().await?;
```

Kotlin 和 Swift 宿主可等待 UniFFI 的 `ImClient.fromPlatform`。传入已绑定设备会话、可选小程序令牌、持久化的 32 字节 Noise 私钥和 `PlatformImDeviceSigner`。签名接口接收待签名字节，返回宿主密钥库生成的 64 字节 Ed25519 签名。SDK 的阻塞工作线程调用签名器，实例的本地协议线程推进凭据交换和连接。已有 Wire2 凭据的宿主可等待 `ImClient.create`，传入应用 ID、连接地址和凭据 JSON。释放 IM 句柄会调度断开连接并结束续期。

需要显式选择加密模式时，调用异步的 `ImClient.fromPlatformWithEncryption`。Kotlin 接收 `ImEncryption.PLAIN` 或 `ImEncryption.E2EE`，Swift 接收 `.plain` 或 `.e2ee`。请求 E2EE 在签名和交换凭据前返回 `EncryptionUnavailable`，其中 `code` 为 9012。PLAIN 打开失败时，`OpenFailed.reason` 保留 SDK 错误类型。

```swift
let im = try await ImClient.fromPlatformWithEncryption(
    authOrigin: authOrigin, wireAppRef: wireAppRef,
    deviceSession: deviceSession, appAccessToken: appAccessToken,
    noisePrivateKey: noisePrivateKey, deviceSigner: signer, encryption: .plain
)
```

浏览器宿主已有 Wire2 授权时，可用 `MessagingClient.configureProtocolRuntimeWithEncryption(userId, accessToken, serverUrl, ImEncryption.Plain, appId)` 配置 IM，其中最后一个参数为可选的 `bigint`。传入 `ImEncryption.E2ee` 时 Promise 以 `code === 9012` 拒绝，检查发生在使用授权和替换当前连接之前。

浏览器宿主也可由平台设备会话直接打开 IM。传入已登记设备的签名回调。回调接收待签名的 `Uint8Array`，返回 64 字节签名或解析为签名的 Promise。SDK 通过同源 Auth 入口换凭据，以回执中的账号、设备、WSS 地址与服务端公钥建立 Wire2。初始差量和发件箱准备完成后，发送、历史与推送登记使用该连接。续期在同一连接上调用签名回调并使用本次配置的宿主凭据。宿主轮换凭据后重新调用该入口。

启用 `p2p` 后，Rust `AccountSession::get_wire2_turn_grant()` 和绑定源码中的 `MessagingClient.getWire2TurnGrant()` 可在已认证设备上请求 `p2p.callGetIceServers`。应用与账号来自 Wire2 确认身份，回执返回前再次核对设备和客户端实例。`ImTurnGrant` 只携带 TURN 地址、用户名、凭据和 JavaScript 安全整数范围内的 Unix 毫秒过期时间。缺少中继配置、过期、身份变化时返回错误。调用方应在通话开始时获取，并仅在内存中使用。 [独立 Web IM 联验示例](../../../web/apps/im/README.md#浏览器音视频中继验收)

`AccountSession::pull_wire2_p2p_mailbox(limit)` 和绑定 `MessagingClient.pullWire2P2pMailbox(limit)` 使用同一已认证的应用、账号和设备。拉取时显式请求通话终态，校验整批条目的收件设备、数量及唯一 ID。应用持久处理条目后，用批次句柄确认处理成功的子集。已确认但回执丢失时可重试原子集。校验回执只覆盖本次 ID，身份发生变化时丢弃响应。浏览器接线保留密文字节及完整精度的 ID。 [绑定示例](../../../sdk/bindings-wasm/README.md#读取离线-p2p-邮箱)

`AccountSession::wire2_p2p_call(call_id, peer)` 捕获原 Wire2 连接和一个同应用的远端设备。宿主在完成设备登记和加密后，把指定设备的密文字节交给 `invite`、`answer` 或 `send_ice`。`reject` 和 `hangup` 以当前参与设备提交终态。重连后用原通话 ID 和设备重新创建句柄。返回的投递回执区分网关中继及设备邮箱。

```rust
let peer = mp_sdk_core::p2p::P2pDeviceTarget::new(app_id, peer_account_id, peer_device_id);
let call = account.wire2_p2p_call(&call_id, peer)?;
let delivery = call.invite(&encrypted_offer).await?;
```

应用使用 `mailbox_signal` 检查条目及内部信令的通话与设备坐标，随后交给加密组件。服务端的拒接或挂断通知使用 `mailbox_terminal`，处理后通过原邮箱批次确认。 [信令验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-wire2-call-lifecycle.json)

首次离线收件可使用 `Wire2P2pMailboxBatch::call_event(item_id)`，从已认证批次中读取指定条目并核对内外应用、设备和时间。Web 绑定源码通过 `readCallEvent` 返回与在线订阅相同的事件。收到新邀约后可用事件里的发送方设备坐标调用 `openWire2P2pCall`，随后提交由设备加密组件生成的字节。原链接退役后重新订阅、拉取和创建句柄。 [浏览器接口示例](../../../sdk/bindings-wasm/README.md#提交通话信令)

`ProtocolClientRuntime::subscribe_wire2_p2p_calls()` 订阅当前 Wire2 v2 连接的后续事件。应用先订阅，再完成同步基线和设备在线准备。收到 `Wire2P2pCallEvent::Signal` 后，将密文字节交给该设备的加密组件。收到 `Terminal` 后，按通话 ID 切换状态。读取等待在原连接退役时结束。若消费者超过有界缓冲，`recv` 返回跳过事件的错误，终态可从邮箱补收。

启用 `p2p` 的浏览器绑定源码提供 `MessagingClient.subscribeWire2P2pCalls()`。设备标识和时间使用完整十进制字符串，信令保持为 `Uint8Array`。关闭订阅可结束等待，聊天室连接继续工作。网页产品仍需接入经审查的设备加密组件与媒体界面，并用新版 WASM 验收。 [在线事件回执](../../../openspec/changes/standalone-web-im/evidence/local-web-wire2-call-online.json)

`ImCredentialProvider::register_wire2_relay_call_endpoint` 从现有 Auth 设备换取证书，复核当前 Wire2 应用、账号、设备、Noise 公钥和网关地址。端点 ID 由 SDK 生成并由同一设备密钥签名，登记有效期为 **60 秒**。操作句柄只能在原认证连接撤销原端点。旧端点被替换后，撤销原端点返回 `false`。

`AccountSession::wire2_call_directory()?.devices_for_account(peer_account_id)` 查找同应用指定账号的有效登记，返回完整设备坐标、显示名和中继标记。将选中的设备传给 `wire2_p2p_call`。提交时网关检查该设备的在线连接，并按现有合同选择在线中继或设备邮箱。 [端点验收回执](../../../openspec/changes/standalone-web-im/evidence/local-web-wire2-call-registry.json)

`ImCredentialProvider::publish_wire2_call_device_key` 复用 Auth 凭据交换和原 Wire2 设备保护，验证本地登记公钥的签名及证书期限，然后提交公钥证明。成功时返回是否重放。用 `AccountSession::wire2_call_directory()?.device_key(account_id, device_id, revision)` 读取指定设备的当前公钥或精确的历史版本。SDK 验证返回的作用域、版本和签名，并拒绝换连接后的结果。 [通话公钥目录回执](../../../openspec/changes/standalone-web-im/evidence/local-web-call-device-key-sdk.json)

同一目录的 `own_key_revision()` 查询认证设备最后一次发布的版本，当前证明过期后仍可用于续期。WASM 绑定入口 `getWire2OwnCallKeyRevision()` 返回十进制字符串。任一入口在版本缺失或在途连接被替换时返回错误。 [续期回执](../../../openspec/changes/standalone-web-im/evidence/local-web-call-key-renewal.json)

```ts
await client.configureProtocolRuntimeFromPlatform(
  location.origin, wireAppRef, deviceSession, appAccessToken,
  noisePrivateKey, signDeviceProof, ImEncryption.Plain,
);
await client.disconnect();
```

需要自行管理连接的调用方可以使用凭据交换和续期接口。

```rust
let provider = ImCredentialProvider::new(auth_origin)?;
let credentials = provider
    .exchange(device_session, app_access_token, &noise_private_key, sign_device)
    .await?;
let wire = credentials.wire_client_config(wire_app_ref);
```

`sign_device` 接收待签名字节并返回 64 字节签名。用回执的 `endpoint` 建立 WSS，`wire` 以 Auth 返回的服务端公钥固定 Noise XK，并协商 `im.envelope.v2`。宿主配置的 `wire_app_ref` 必须与该 IM App ID 在网关的绑定一致。关闭 P2P 时设备证书可省略。`refresh_after()` 给出从发起交换算起的续期时间，900 秒的凭据在第 780 秒进入续期窗口。

已认证的 `ProtocolClientRuntime` 开始接收消息后，可以在原连接应用换取的新凭据。

```rust
let refreshed = provider
    .exchange(device_session, app_access_token, &noise_private_key, sign_device)
    .await?;
let expires_at_us = refreshed.reauthenticate(&runtime).await?;
```

SDK 核对协议 App、账号、设备号和 Noise 公钥。连接内的 `wire.Authenticate` 由现有接收循环处理，收到同一身份和有效期的 `SESSION` 后返回确认的到期时间，并保存新凭据和恢复令牌。拒绝刷新时沿用当前连接和凭据。

首连提交凭据时，网关的 `SESSION(PENDING_AUTH)` 会使启动返回认证错误。调用方可以读取 Noise 握手派生的设备号用于诊断。只有通道进入 `Authenticated` 状态后，`authenticated_session()` 才能返回会话标识。账号与设备引用需由网关确认。

`ProtocolClientRuntime::disconnect()` 停止读取并将该运行时置为 `Disconnected`，同时释放已确认的会话、恢复令牌与缓存授权。运行时仍可报告此前派生的设备号。宿主要再次连接时，以同一设备密钥新建运行时，重新取得网关确认的账号和设备引用。

宿主也可以在首个握手成功后，用 `start_renewal` 同时启动接收与续期任务。此时由运行时持有授权和实现了 `ImDeviceSigner` 的宿主签名器。

```rust
let renewals = provider.start_renewal(
    &runtime, credentials, device_session, app_access_token, device_signer,
)?;
```

`renewals` 在每次重认证确认后发布到期时间。普通凭据提前 120 秒续期，寿命不足一个续期窗口的凭据在半程尝试。临时错误从 1 秒开始退避，最长 15 秒，且重试限定在已有凭据有效期内。断开连接时结束续期任务。

浏览器宿主通过同源入口转发 `/oauth2/im:credentials`，遵循 OAuth 面的 CORS 约束。SDK 拒绝跟随重定向。F6 继续跟踪预发的应用会话验收。

## 9. 错误类型与 error-codes.md 映射

`SdkError` 是平台和 IM SDK 共用的 Rust 错误结构体。调用方可直接读取 `code`、`error_key`、`message`、`request_id`、`retryable`、`details` 和 `retry_class`，也可以调用 `record()` 借用同一份 `SdkErrorRecord`。本地故障在构造时按目录生成记录，服务端拒绝沿用收到的记录。

```rust
use mp_sdk_core::SdkError;

fn launch_failure(error: &SdkError) -> (i32, &str, Option<&str>) {
    (error.code, &error.message, error.request_id.as_deref())
}
```

| 来源 | 映射 |
|---|---|
| HTTP 信封 `{code,error_key,message,details,request_id}` | 原样；`retry_class` 按词典 |
| OAuth 端点 RFC 6749 体 | 取 `code` 字段；无 `code` 时按 `error` 反查（invalid_grant→3411 等） |
| 开发者服务器 401 + `WWW-Authenticate: Bearer error="invalid_token"`（`mp.request`） | 视同 1101：刷新 `.sdk` token 后重放一次 |
| 能力未声明（本地预检） | `3004 CapabilityNotDeclared`（与服务端同码） |
| 白名单外域名（本地拦截） | `3416 OAuthDomainNotAllowed` |
| 启动票据不符 | `1302 TenantAccessDenied`（`details.reason=ticket_mismatch`） |
| 参数 | `1001 InvalidParams`（与服务端同码，`details.fields[]`） |

Rust 宿主可通过 `SdkError::as_platform_error()` 读取宿主签名请求、Auth 或 IM 凭据交换的服务端拒绝记录。`retry_class` 来自错误码词典，调用方应用类别时仍须遵守请求自身的重放条件。日志使用 `Display` 或 `Debug`，显示服务端文案时读取 `message`。

```rust
fn platform_retry_class(error: &mp_sdk_core::SdkError) -> Option<mp_sdk_core::RetryClass> {
    error.as_platform_error().map(|failure| failure.retry_class)
}
```

Rust 可以调用 `SdkErrorRecord::from(error)` 取得结构体中的记录。C ABI、WASM Host 和通用 UniFFI 错误共同采用该记录。旧 IM JSON 和 WASM 接口使用 `legacy_im_error_code()` 保留约定的诊断编号。Rust 新调用方使用 `error.code` 读取目录编号。

IM 本地参数校验、撤回超时和助理应答解析可在 Rust `Debug` 中附带源码定义的固定原因。宿主适配保留该原因，公共错误记录沿用目录字段。助理应答解析错误的 `Display` 同样使用固定描述，原始回复字段留在协议层。

Rust 的 `codes.rs` 和 `docs/contracts/error-codes.json` 由 `node scripts/gen-sdk.mjs` 生成。OAuth 错误名对应多个码时，无数字字段的响应使用词典同一行的首个码，例如 `invalid_client` 对应 `3410`，`invalid_grant` 对应 `3411`。有数字字段时保留具体的服务端码。未知数字码保留原值，恢复类别为 R0。

**SDK 本地错误码（`error-codes.md` 保留段 9000–9099 的唯一定义处）**；均不经服务端，i18n key 前缀 `sdk.`，三语言词条随 SDK 发布：

| 码 | 名 | error_key | 可重试 / 类别 | 触发 |
|---|---|---|---|---|
| 9001 | NetworkUnreachable | `sdk.network_unreachable` | 是 / R2 | 传输失败、DNS、TLS |
| 9002 | Timeout | `sdk.timeout` | 是 / R2 | 超时（受信请求不重试，直接抛） |
| 9003 | Cancelled | `sdk.cancelled` | 否 / R0 | 用户取消（同意页拒绝、选择器取消、`abort`） |
| 9010 | NotInitialized | `sdk.not_initialized` | 否 | `build()` 未完成或已 `shutdown` |
| 9011 | AccountNotBound | `sdk.account_not_bound` | 否 | 未绑定用户且用户关闭登录页 |
| 9012 | SurfaceDisabled | `sdk.surface_disabled` | 否 | feature 未编译 / 面未启用 / `ReadinessVector` 轴为 Disabled |
| 9013 | BridgeEventUnknown | `sdk.bridge_event_unknown` | 否 | 宿主 `bridge_version` 无此事件 |
| 9014 | BridgeTooOld | `sdk.bridge_too_old` | 否 | JS 壳 `v` < 宿主 `min_bridge_version` |
| 9015 | EventOverflow | `sdk.event_overflow` | 否 | 订阅队列溢出（桥协议 §5） |
| 9016 | MediaUnsupported | `sdk.media_unsupported` | 否 | 无编码器 / Web 视频处理 |
| 9017 | OfflineQueueFull | `sdk.offline_queue_full` | 否 | 文件上传持久队列每 appId 超 50 个未完成任务 |
| 9018 | LaunchRefused | `sdk.launch_refused` | 否 | `dist.launch.check` 返回 `allowed=false`（`details.reason`、`details.action`）；仅回给宿主，不进桥 |
| 9020 | StorageError | `sdk.storage_error` | 否 | 本地库 IO / 损坏 |
| 9021 | StoreLeaseConflict | `sdk.store_lease_conflict` | 是 / R2 | 同一 Store 被另一实例持有 |
| 9022 | StoreEpochFenced | `sdk.store_epoch_fenced` | 否 | 旧 epoch 写入被栅栏拒绝 |
| 9030 | BindingThreadViolation | `sdk.binding_thread` | 否 | 绑定层在禁止线程同步等待（debug 构建断言，release 记录后返回） |

`gen-sdk.mjs` 读取此表及 `sdk/locales/error-messages.json`，生成 Rust 和 TypeScript 的本地错误目录。三语词条在生成时校验，并随 Rust SDK 与 Web 词条一同分发。Rust 调用方通过 `SdkError::local_error()` 读取本地错误目录项。

```rust
fn localized_sdk_error(error: &mp_sdk_core::SdkError, locale: &str) -> Option<&'static str> {
    error.local_error().map(|info| info.message(locale))
}
```

同一应用建立新绑定后，前一代的 Store 句柄执行 `set`、`delete` 或 `clear` 时返回 `9022`。Store 在进入写入前于设备绑定门闩下复核代次。应用已解绑且尚无新代次时，旧句柄按生命周期返回 `9010`。

查询失败的媒体任务时，如果当前 SDK 或设备缺少所需处理能力，任务快照的 `error_code` 为 `9016`，并保留 `error` 文案。旧任务在反序列化时将缺少的 `error_code` 视为无目录码。

[搬: acp/crates/uakweb-sdk-core/src/error.rs] 的变体 `NetworkError/AuthenticationError/FileOperationError/...` 全部折叠进上述码；绑定层用 `SdkError` 单一错误类型（UDL `[Error] interface SdkError`）。

Rust 宿主在 `prepare_launch` 取得计划后调用 `LaunchPlan::require_allowed()`。拒绝由 `LaunchRefused` 携带已知的规范 `app_id` 和平台的 `details.reason`、`details.action`。宿主按 `action` 处理本地包，并向自己的调用方返回 `LaunchRefused::CODE` 和 `LaunchRefused::ERROR_KEY`。

## 10. 离线队列

| 队列 | 存储 | 规则 |
|---|---|---|
| 事件上报（`dist.events.batch`） | Store 侧表 `evq::v1::{app_id}`，上限 5000 条 / 2 MB，FIFO 淘汰 | 前台每 30 s 或满 100 条 flush；后台切换时 flush；1005 按 `Retry-After` |
| 文件上传 | [搬: file_transfer.rs `FileTransferQueue` + `SdkStorageFileTransferTaskStore`] | 杀进程后按 part 续传；签名 URL 过期重新 presign 不换 `file_id` |
| 受信请求 | **不排队**（开发者服务器语义未知） | 直接抛 `9001` |

使用持久任务存储时，`FileTransferQueue::enqueue_upload` 在任务可见前将原始字节按 1 MiB 写入独立记录。宿主重开同一应用的队列后，可用原任务 ID 调用 `resume_task`。现有分片会话继续保存已提交的位置。完成或删除任务时会回收原始字节。旧版只有快照的上传仍可查看，继续上传需要可用的数据源。

`SdkClient::shutdown` 停止本实例的文件调度，将待执行任务写为暂停，并向活动任务发出暂停信号。SDK 在 5 秒内返回。达到截止时间时返回 `Timeout`，重开后从已提交的任务和分片记录恢复。磁盘缓存保留给重开的 SDK，宿主可用 `clear_cache` 单独清理。

### Open API 文件上传

已有 OAuth `file.write` 凭据的 Rust 调用方可使用 `OpenFileClient`。已绑定应用可通过 `AppSession::upload_file` 取得 SDK 自用授权。该入口检查当前启动的 `file` 能力与 `file.write` 权限，关闭启动票据或解绑会取消在途上传。

需要在 SDK 重开后续传时使用 `AppSession::open_file_queue`。队列在任务可见前按 1 MiB 保存源字节，并保存 MIME 类型、分片检查点和任务状态。原生使用 SQLite，浏览器使用 IndexedDB。同一 SDK 中，同应用、同账号和设备的授权句柄共用并发调度及 50 个未完成任务额度。其他应用和账号的任务各自隔离。SDK 关闭时暂停上传并提交状态，重开后用任务 ID 恢复。完成或移除任务会回收源字节和检查点。`unbind_app(app_id, false)` 清理该应用的上传队列数据。

```rust,ignore
let queue = app.open_file_queue().await?;
let task = queue.enqueue_upload("notes.txt", "text/plain", original_bytes).await?;
let task_id = task.task_id;

// SDK 重开并为同一应用、设备和账号取得新的 AppSession 后
let queue = reopened_app.open_file_queue().await?;
queue.resume_task(&task_id).await?;
let status = queue.get_task(&task_id).await?;
```

```rust,ignore
use bytes::Bytes;
use mp_sdk_core::open_files::OpenFileClient;

let client = OpenFileClient::new(platform_origin)?;
let file_ref = client.upload(
    file_write_bearer,
    "notes.txt",
    "text/plain",
    Bytes::from_static(b"file contents"),
).await?;
```

两种入口按 8 MiB 分片，先向平台请求签名，再直接向对象存储逐片发送字节。Bearer 只用于平台的 presign 和 complete 请求。每个请求的 UUID v7 在凭据刷新重试时保持不变。上传齐全后按编号提交 ETag 并返回 `mp_file_…` 引用。浏览器跨域上传时，对象存储须允许宿主 origin 并向浏览器公开 `ETag`。原生 HTTPS 使用 `native-tls` 或 `rustls-tls`。

`OpenFileClient::upload_checkpointed` 和 `AppSession::upload_file_checkpointed` 接受同一个可序列化的 `OpenFileUploadCheckpoint`。首次上传使用默认检查点，保存回调应在返回前提交快照。恢复时加载最后一次已提交的快照和原始文件。检查点保存签发方、文件声明与 SHA-256、首次和完成请求的 UUID v7、原会话与完成地址、已确认分片。签名 PUT 链接和 Bearer 只驻留在当次传输内存中。`AppSession` 使用应用、设备与账号核对检查点归属，并为每次请求取得当前 `file.write` 授权。直接使用 OAuth Bearer 的宿主按签发方与 OAuth 主体隔离检查点，每个任务同时执行一次尝试。

```rust,ignore
use mp_sdk_core::open_files::OpenFileUploadCheckpoint;

let mut checkpoint = read_task_checkpoint(&task_id).await?
    .unwrap_or_else(OpenFileUploadCheckpoint::default);
let file_ref = app.upload_file_checkpointed(
    "notes.txt", "text/plain", original_bytes, &mut checkpoint,
    async |state| save_task_checkpoint(&task_id, state).await,
).await?;
```

首次预签名响应丢失时使用已保存的请求 ID 重放，再续签同一个会话。收到过会话引用时直接调用续签，使用存储确认的 `uploaded_parts` 和补传链接。检查点已保存全部 ETag 时直接重放原完成请求。`AppSession` 持久上传队列通过同一套检查点流程处理每次尝试。

### Open API 文件读取

绑定应用使用 `AppSession::file_metadata` 读取已发布文件的引用、原始名称、字节数、MIME 类型和创建时间。当前启动票据需要 `file` 能力及 `file.read` 权限，读取以应用及当前账号为范围。

原生宿主可以调用 `AppSession::download_file_to_path`。SDK 先读取元数据，再向签发方获取单次 302 跳转提供的短期对象地址。签发方使用当前应用 Bearer，对象请求只携带签名链接。对象地址支持 HTTPS 与本机回环 HTTP。SDK 要求对象返回 200，并在流式写入时验证实际字节数。宿主选择的目标路径必须有现存父目录。SDK 先写入同目录的私有临时文件，校验通过后原子替换目标。网络失败、长度不符或绑定失效时保留原文件。

```rust,ignore
let metadata = app.file_metadata(&file_ref).await?;
let downloaded = app.download_file_to_path(&file_ref, destination).await?;
assert_eq!(downloaded.file_ref, metadata.file_ref);
```

### Rust 宿主事件入队

`MpSdk::event_queue` 使用已配置设备和规范应用 ID 打开 `evq::v1::{app_id}`。存储按平台 origin、宿主、设备和应用隔离。原生使用 SQLite，浏览器使用 IndexedDB。队列以序列化后的事件数组计量，超过 5,000 条或 2 MiB 时淘汰最早的记录。每批入队使用一个事务。未提供的 `event_id` 在入队时生成，重开后保留供服务端去重。

```rust,ignore
use mp_sdk_core::mini_updates::events::DistEvent;

let queue = sdk.event_queue(app_id)?;
let pending = queue.enqueue(vec![DistEvent {
    app_id: app_id.into(),
    event_id: None,
    locale: "zh-CN".into(),
    reason: None,
    scene: "1001".into(),
    ts: chrono::Utc::now().to_rfc3339(),
    r#type: "launch".into(),
    version_code: 1,
}]).await?;
```

`sdk.flush_events(app_id, dimina_version, os_version).await` 发送一批带宿主签名的 `dist.events.batch`，每批至多 500 条及 1 MiB。发送租约在同一队列的各个句柄间协调。服务器确认覆盖所有已提交条目后才删除这些事件，新入队的事件继续保留。1005 将 `Retry-After` 的截止时间写入队列，在截止时间前调用得到 `EventFlush::Deferred`。HTTP 请求超时或回执不完整时保留原事件 ID。

原生应用会话的 `TrackClient` 使用同一队列和发送租约。每次操作检查绑定和票据的生命周期。记录事件时从票据读取应用和版本号，调用方只能提供事件类型、时间、可选场景及失败原因。 [平台调用示例](bindings.md#swift-和-kotlin-的启动与更新事件)

宿主需要自动上报时，通过 `sdk.event_reporter(app_id, dimina_version, os_version)` 取得报告器，并在宿主执行器上运行 `EventReporter::run`。由宿主通过 `tokio::sync::watch` 提供前台状态。使用同一个报告器的 `enqueue` 记录事件，前台达到 100 条或到 30 秒间隔时刷新，切后台时刷新当前积压。1005 到期后重试，丢弃生命周期发送端会结束报告器循环。

### Rust 宿主受信请求

已绑定的 Rust 宿主可用 `AppSession::trusted_request` 读取当前启动票据的 `request` 能力及域名白名单。主机名和 HTTPS 端口须匹配，通配符只匹配一层子域名。指定 OAuth scope 时由 SDK 下发自用 Bearer。仅开发者的 401 Bearer `invalid_token` 挑战触发一次刷新与重发。开发者请求返回实际 HTTP 状态，传输失败返回 9001，超过截止时间返回 9002，响应上限 10 MiB。

```rust,ignore
use mp_sdk_core::trusted_request::TrustedRequest;
use std::time::Duration;

let response = app.trusted_request(
    TrustedRequest {
        url: "https://api.example.test/v1/status".into(),
        method: reqwest::Method::GET,
        headers: reqwest::header::HeaderMap::new(),
        body: None,
        timeout: Duration::from_secs(5),
    },
    Some(&["openid"]),
).await?;
assert_eq!(response.status_code, 200);
```

匿名调用将第二个参数设为 `None`。关闭启动票据或解除应用绑定会取消在途请求。WASM 内核通过浏览器 Fetch 流式读取响应。跨域服务需允许宿主 origin，并向浏览器公开 `WWW-Authenticate` 以支持 Bearer 刷新。浏览器隐藏的重定向按 3416 返回。小程序桥接验收由 F6 6.3 继续跟踪。
| IM 发送 | im/outbox（`P-MSG-SEND`） | `client_message_id` 幂等 |
| Store 云同步（可选） | `store/sync.rs` 变更日志 | `open.store.sync.push` 带 `since` 游标 |

Rust `FileManager` 以应用作用域打开传输任务存储。单队列最多保留 50 个未完成上传，计入排队、运行、暂停及正在暂停或取消的任务。终态任务可保留在历史中。新入队或重试遇到上限返回 `9017`。入队、重试与取消待执行任务先保存状态，再发布队列变更。重开存储时，恢复为暂停的未完成任务继续占用名额。

高层 `file::FileManager` 的原生 SQLite 和 redb 缓存索引在阻塞线程执行。`probe_cached_file`、`get_cache_stats_report`、`reconcile_cache_index` 及 `clear_cache` 可在同一异步运行时调度。一个管理器及其克隆共享缓存操作锁。导入时磁盘内容和索引按顺序发布，临时明文句柄会在文件写好后登记。

原生 `crop_cached_image(file_id, width, height).await` 和 `compress_cached_image(file_id, quality).await` 在阻塞线程读取源图、编解码并计算摘要。派生文件和索引共用已存在的缓存写入路径。调用完成时返回派生文件的本地路径。

原生 `decode_cached_webm_first_frame_png`、`decode_cached_webm_frame_sequence_json` 和 `decode_cached_webm_rgba_frame_sequence_json` 在阻塞线程使用同一个缓存访问锁检查和生成派生内容。首帧返回 PNG 文件路径，序列接口返回现有清单 JSON。启用 `ffmpeg-linked` 时，缓存未命中会在该线程解码、写入并登记派生记录。

启用原生 `ffmpeg-linked` 后，媒体任务 `probe` 和 `extract_thumbnail` 在线程池使用本地或缓存源。缩略图支持 PNG 和 JPEG，成功时返回派生文件 ID、路径及尺寸。`cancel_media_task` 在图片发布开始前取消时保留原目标，任务保留 `Cancelled` 状态。

原生视频编辑任务在阻塞线程读取、重封装或转码，编码进度回到等待任务的执行器。`transmux`、`trim`、`scale`、`transcode`、`export_mp4` 和 `export_webm` 在生成完成后发布目标文件，结果中的 `output.local_path` 为最终路径。发布前取消保留原目标，并清理临时文件。

原生 `prepare_and_upload_video_extracting_cover` 先选择实际上传的视频。SDK 在缓存工作线程读取视频并准备 PNG/JPEG 封面。封面完成登记后先上传封面，再把返回的封面 ID 写入视频上传关系。同一视频与封面参数可复用已登记的封面。

原生 `enqueue_media_task_json` 和 `enqueue_media_task_json_with_progress` 的 `compose` 任务在 FFmpeg 工作线程完成音轨替换、混音与图层叠加。进度回调在等待任务的执行器运行。每个任务独立维护中间文件，导出结果中的 `output.local_path` 是已发布路径。发布前取消通过 `cancel_media_task` 保留原目标，缓存写入失败也会保留原文件。

`RusqliteSdkStorage::new_with_app_id` 在阻塞线程打开数据库并迁移，SDK 存储的异步方法先等待同一连接的访问权，再执行 SQL。传输任务、分片会话、资源任务和文件发送记录分别在各自的存储实例内串行更新索引，恢复时清理尚未写入对应记录的索引条目。

原生 `SdkClient::initialize` 和 `IntegratedSdkService::initialize` 在阻塞线程打开并迁移兼容存储。兼容层的键值、消息、设备和会话读写也在阻塞线程执行，多个删除操作组成的清理用事务提交。可选 IM 协议 SQLite 后端在异步取得连接访问权后执行 SQL。

```rust
let storage = std::sync::Arc::new(
    mp_sdk_core::storage::rusqlite_impl::RusqliteSdkStorage::new_with_app_id(path, app_id).await?,
);
let store = mp_sdk_core::SdkStorageFileMultipartTransferStateStore::new(storage);
let sessions = mp_sdk_core::FileMultipartTransferStateStore::load_sessions(&store).await?;
```

#### 原生文件配置刷新

`FileManager::refresh_fs_config().await` 使用异步 HTTP。取消调用会结束这次请求，失败时保留已有配置。原生 `FileClient::get_fs_config` 同样需要 `.await`，发送原有的 Bearer 与 `X-App-Id`。HTTP 重定向时返回 3xx，由宿主配置最终服务地址。

```rust
let mut client = mp_sdk_core::file_client::FileClient::with_auth(base_url, access_token);
client.set_app_id(app_id);
let file_config = client.get_fs_config().await?;
```

#### 原生分片下载

原生 `FileClient::get_file_info`、`download_range`、`download_raw_range` 和 `download_range_from_bucket` 需要 `.await`。Range 接口要求服务返回 206 和有效的 `Content-Range`，`DownloadResult::range` 包含实际的起止位置和总长度。

```rust
let info = client.get_file_info(file_id).await?;
let bytes = manager.download_file(file_id.to_owned(), encryption_key, None).await?;
```

取消 `FileManager::download_file` 后，可以用同一文件 ID 再次调用，从已登记的缓存偏移继续。同一 `FileManager` 的克隆共享每文件的下载锁，后续调用可读取已完成的缓存。加密文件在明文写入并登记后完成，本地缓存路径随登记更新。解密失败可以用正确密钥重试。

原生 `file_manager::FileManager::init().await` 会创建应用缓存与 Redb 目录。缓存读写和 Redb 检查点经阻塞线程执行，已启动的分片写入可以在取消后完成，恢复调用会等待该文件的检查点。`clean_cache_by_ids` 会在磁盘移除失败时返回 I/O 错误并保留本地元数据，以便宿主重试。

高层 `file::FileManager` 的 `enqueue_download_file_to_path` 将已确认的字节写入临时文件，并用 JSON 记录偏移。暂停后用 `resume_transfer` 继续同一个任务。下载用 HTTP 或 Wire2 的范围信息核对总长，完成后才发布目标路径。已存在的旧检查点按连续分片迁移，本地文件和日志操作由阻塞线程处理。

```rust
let task = manager.enqueue_download_file_to_path(file_id, output_path).await?;
let status = manager.get_transfer_task(&task.task_id).await?;
```

仅需要在内存里管理分片时，可使用 `ResumableDownloader::download_next_chunk().await` 或 `download_all().await`。这两个方法会核对服务端总长度，`get_raw_data` 组装缓存字节。

#### 原生整文件与上传

原生 `FileClient` 的网络方法均为异步，包括普通或预签名下载、表单上传及删除。`MultipartUploader` 和 `DirectS3MultipartUploader` 的创建会话、传输分片和提交回执均需等待。`MultipartUploader::resume` 读取调用方已有的会话和回执，是本地操作。

```rust
let uploaded = client
    .upload(bytes, "photo.jpg", "public", mp_sdk_core::file_models::EncryptType::None, None)
    .await?;
let downloaded = client.download(&uploaded.file_id, None).await?;
```

Bearer 和 `X-App-Id` 用于文件 API。对象存储请求使用服务返回的预签名地址，并将实际分片 ETag 用于确认。异步客户端返回重定向状态，由宿主配置最终地址。取消 `FileManager` 的分片上传会关闭在途 HTTP，请求重试时沿用已有会话和已经登记的 ETag。

原生宿主使用 `resume_file_resource_task` 恢复缓存文件上传。SDK 检查本地缓存内容和记录长度，通过原有的子任务 ID 找回已存的分片会话。已有 ETag 的分片继续复用，恢复沿用原任务名额。旧实例观察到的相同暂停快照不会覆盖新进度。

原生宿主可以按 `SdkError::error_code()` 识别 `FileManager::enqueue_upload_file` 的限额错误。

```rust
match manager.enqueue_upload_file(bytes, "photo.jpg").await {
    Ok(task) => show_upload(task.task_id),
    Err(error) if error.error_code() == 9017 => show_upload_limit(),
    Err(error) => show_error(error),
}
```

Web 宿主先为 `FileClient` 配置应用 ID，并等待 `attach_transfer_storage` 完成。队列任务操作和 IndexedDB 恢复按应用隔离。旧快照没有应用字段时归到默认应用 0。直接上传、缓存文件上传和带封面的视频上传共用 50 条额度。一个视频及封面资源任务占一条。暂停保留额度，取消终止当前尝试并释放额度。终态上传重新入队需要额度。达到上限时 Promise 拒绝，错误对象的 `code` 为 9017。

Web 分片上传的 MD5 和 IndexedDB 文件缓存校验以 1 MiB 为一批，计算下一批前让浏览器处理待运行回调。每次队列传输尝试有自己的中断信号，`pause_task` 与 `cancel_task` 可唤醒等待中的 HTTP 或 RPC。浏览器任务经 `spawn_local` 执行，订阅中断可直接从 `TransferExecutionContext::interruption_token()` 获得子令牌。

SQLite WASM 文件缓存按 1 MiB 读取和写入载荷，分块之间可运行浏览器回调。同一数据库的缓存连接按顺序处理载荷操作。下载队列和 `FileManager` 在完整载荷写入后发布缓存，旧版单行 BLOB 仍可读取。

连接同一个 IndexedDB 的页面共享额度。上传 Promise 返回前，SDK 在同一读写事务读入直接上传和资源上传的快照，计算余量并提交任务及请求。取消在提交终态后释放额度，重试通过相同事务重新申请。上传重试更新持久化代次，使旧页面对上一代的迟到更新无法修改当前保留状态。

浏览器持久化直接上传通过 `GET /api/v1/files/fs-config` 读取分片阈值、桶和部署的 `file_id_namespace`。超过阈值时，SDK 用同一文件 ID 初始化 HTTP 分片。IndexedDB 保存源文件摘要、会话 ID 和每片 ETag。页面重开并挂接原数据库后，调用 `resume_transfer(taskId)` 补传检查点中缺少 ETag 的分片。完成请求的响应不确定时，SDK 核对原文件 ID、字节数和 `completed` 状态。

缓存文件和视频资源队列在接收任务时一起保存缓存源。主资源和封面各自记录 HTTP 分片会话，或者已完成的小文件回执。提取出的网络上传封面在发送前保存。重新挂接 IndexedDB 后用 `resume_file_resource_task(taskId)` 恢复资源请求，沿用已提取的封面与已确认的服务端文件，任务结束后释放专用缓存与检查点。

`direct_s3` 模式的分片通过对象存储的预签名 URL 发送。重开页面时，SDK 用原文件 ID 和会话 ID 刷新未确认分片。发送前检查过期时间，PUT 返回 401 或 403 时对该分片刷新一次。对象存储的浏览器响应须暴露 `ETag`。签名 URL 只在本次运行的内存中保留，PUT 使用不附带宿主令牌、Cookie 和 Referrer 的请求。

```js
fileClient.set_app_id(42n)
const manager = new FileManager(fileClient)
await manager.attach_transfer_storage(storage)
try {
  const taskId = await manager.enqueue_upload_file(bytes, 'photo.jpg')
  observeUpload(taskId)
} catch (error) {
  if (error?.code === 9017) showUploadLimit()
  else throw error
}
```

### 10.1 IM 设备推送令牌

在已认证的 Wire2 Rust SDK 运行时，可用 `SdkApi` 登记系统通知令牌。`PushTokenProvider` 支持 `Apns`、`ApnsSandbox`、`Fcm` 和 `Harmony`。

```rust
use mp_sdk_core::{errors::SdkError, PushTokenProvider, SdkApi};

async fn bind_fcm(api: &SdkApi, token: String) -> Result<(), SdkError> {
    api.register_push_token(PushTokenProvider::Fcm, token).await
}

async fn sign_out(api: &SdkApi) -> Result<(), SdkError> {
    api.logout().await
}
```

登记成功后，SDK 在当前运行时按宿主、账号、设备、通道和环境记录最近一次成功绑定的令牌与版本。登出先按版本解绑当前账号的令牌，再撤销会话。解绑失败时保留对应记录，可在同一账号下重试。调用方在运行时重建后再次提供系统当前令牌。

宿主版 `ImClient` 为每个活跃账号持有独立 Wire2 连接，并在同一设备上复用设备身份。宿主登记调用 Rust 的 `register_host_push_token`，由服务端验证同设备账号。退出调用 Rust 的 `logout_host_account`，先移除当前账号的设备绑定，再撤销该连接的授权。另一个账号已换绑，或当前账号未在本运行时主动登记时，服务端也会按当前端点版本解绑。

```rust
use mp_sdk_core::{errors::SdkError, PushTokenProvider, SdkApi};

async fn register_host_fcm(api: &SdkApi, token: String) -> Result<(), SdkError> {
    api.register_host_push_token(PushTokenProvider::Fcm, token).await
}

async fn exit_host_account(api: &SdkApi) -> Result<(), SdkError> {
    api.logout_host_account().await
}
```

平台 Rust 宿主可从已绑定的应用会话登记推送令牌，并由 SDK 实例统一处理账号退出。

```rust,ignore
let im = app_session.im().await?;
im.register_push_token(PushTokenProvider::Fcm, system_token).await?;
sdk.on_host_logout().await?;
```

Kotlin、Swift 和 Web 宿主在启用 IM 后，可在已绑定的 `AppSession` 调用异步 `registerPushToken`。入口复用当前绑定的 IM 通道，或在首次调用时建连。退出调用宿主 SDK 的 `onHostLogout`。

```ts
await appSession.registerPushToken(ImPushTokenProvider.Fcm, systemToken)
await sdk.onHostLogout()
```

SDK 将令牌登记与宿主账号切换串行化。退出会使全部应用绑定、OAuth 缓存、设备会话缓存和启动票据失效，并终止绑定的 IM 连接。设备登记、清单令牌和持久化应用数据保留。如果配置了平台 IM，SDK 使用退出账号的设备会话和已登记的签名端口建立临时 Wire2 通道，按当前设备解绑其推送端点。这个流程适用于原应用通道已经断开的场景。远端解绑失败时，SDK 返回错误，本地账号仍然退出。

普通私聊通知的 `session_ref` 使用不透明的 `conv_…` 引用。宿主恢复同一个 `AppSession.im()` 并等待 `im=CaughtUp` 后，可调用绑定会话的 `resolve_private_push_peer`。SDK 通过当前已认证的 Wire2 通道查询会话。确认当前账号可访问时返回对端账号 ID，找不到会话时返回 `None`。无效引用返回网关参数错误，已经退出的应用句柄返回 9010。 [Swift 和 Kotlin 示例](bindings.md#普通私聊通知跳转)

使用 UniFFI `ImClient.fromPlatform` 打开的活跃会话可等待 `registerPushToken` 和 `onHostLogout()`。SDK 先按当前认证账号和设备解绑，再关闭 IM 句柄。宿主结束等待后，已接收的登记或退出继续执行。平台账号凭据由提供它们的宿主执行服务端退出。

Dart 和 Flutter 宿主可异步调用 `ImClient.fromPlatform`，把设备证明交给宿主密钥库。签名回调接收待签名的完整字节，在首次交换和续期时返回 64 字节 Ed25519 签名。

持有 Wire2 凭据的 Dart 宿主使用 `await ImClient.create(appId: appId, serverUrl: url, credentialsJson: credentialsJson)`。连接、推送登记和退出均以回调唤醒 Dart isolate。Dart 包应与同版本的原生库配套。

`encryption` 默认为 `ImEncryption.plain`。传入 `ImEncryption.e2ee` 时，入口会在加载原生库、调用宿主签名和交换凭据前抛出 `ApiError`，错误码为 9012。

```dart
final im = await ImClient.fromPlatform(
  authOrigin: authOrigin,
  wireAppRef: wireAppRef,
  deviceSession: deviceSession,
  appAccessToken: appAccessToken,
  noisePrivateKey: noisePrivateKey,
  signDeviceProof: hostKeystore.signEd25519,
  encryption: ImEncryption.plain,
);
try {
  await im.registerPushToken(ImPushTokenProvider.fcm, systemToken);
  await im.onHostLogout();
} finally {
  im.dispose();
}
```

`onHostLogout()` 和 `dispose()` 关闭该句柄的签名监听器。签名回调抛出错误或返回无效长度时，当前证明失败。

映射宿主的服务端会话吊销由宿主调用 `dist.host_sessions.revoke` 完成。Native 模式的 `MpSdk` 调用 `oauth.session.logout` 解绑当前设备并撤销其会话族。

## 11. 日志与脱敏

- 原生 `MpSdkBuilder` 可配置 `LoggingConfig.level`、`SdkLogSink` 和可选文件。拥有的执行器使用实例订阅器，借用的执行器在应用启动、绑定和异步桥调用期间进入应用日志作用域。文件包含时间戳、实例标识、级别、来源和脱敏消息。
- `logging/scrub.rs` 处理访问令牌、刷新令牌、设备会话、`Bearer` 凭据、PKCE verifier、签名、联系方式、请求 URL 与私有文件路径。本地路径替换为 `difile://…`。订阅器在格式化前筛选允许字段中的数据，ERROR 事件使用通用描述并保留受支持的 `code`、`error_key`、`request_id`。
- 回调与文件由独立日志线程消费容量为 256 条的队列。队列满时丢弃新事件。文件限定于 SDK 根目录下的单个文件名，追加写入，在 SDK 关闭后异步交付已接收的事件。既有进程级日志另由兼容初始化入口管理。 [原生宿主配置](bindings.md#swift-和-kotlin-的实例日志)
- `E-LOG` 验收覆盖两种输出渠道，检查凭据、联系方式和本地路径是否泄露。签名请求回归额外核对应用 ID 和请求 ID。 [日志脱敏门槛](../testing/strategy.md#2-覆盖与质量门禁)

## 12. Harmony 绑定（D10）

路径：`mp-sdk-core` → `bindings-harmony/src/c_abi.rs`（[参: acp/sdk/bindings-ffi/src/dart_c_abi.rs] 同一套 `extern "C"`，JSON 入 JSON 出 + 回调 port）→ `napi/mp_sdk_napi.cpp`（`napi_create_threadsafe_function` 把 runtime 线程回调投递到 ArkTS 线程）→ `ets/MpSdk.ets` 包装 → 注册到 `DMPApp.registerExtModule`。细节见 `bindings.md` §6。

## 13. 测试点

| 编号 | 项 | 判据 |
|---|---|---|
| SC-01 | Foundation 幂等 | `P-INIT`：相同配置返回同 Arc；不同配置 `AlreadyInitialized` |
| SC-02 | 命名空间 | 两个 appId 的 Store / 文件 / token 互不可见（`P-ENV-ISO` 变体） |
| SC-03 | 刷新单飞 | 并发 10 个 1101 只触发一次 `oauth.token` refresh（`P-AUTH-REFRESH`） |
| SC-04 | 面隔离 | native 构建 `cargo tree -e features` 不含 `management*`；APK/IPA 字符串扫描无 `/api/v1/admin` |
| SC-05 | 线程 | `E-PERF`：主线程无 >16 ms SDK 阻塞；bindings 源码无 `block_on` |
| SC-06 | 体积 | 每个 feature 组合 `E-SZ` 报告与 §3 对比，偏差 >20% 阻断 |
| SC-07 | 错误映射 | 契约测试：服务端每个码 → `SdkError{code, retry_class}` 一致；9xxx 表每码一个触发用例 |
| SC-08 | 设备会话 | register → challenge → session 得 `mpdv_`；过期前 1h 静默续期；1206 → `account=Unbound` |
| SC-09 | 双 token 族 | JS 拿到的 code 属 `client_id=<app_id>`，SDK token 属 `<app_id>.sdk`；撤销 consent 后两族均失效 |
| SC-10 | 启动前置 | `prepare_launch`：`allowed=false` 不签票据；`action=uninstall` 透传；离线缓存 24h，delisted 不过期 |
| SC-11 | 清单令牌 | URL 只含 `mt`、`lang`；到期前 7 天轮换；旧令牌并存期内两者都可拉清单 |
| SC-12 | 受信请求 | 白名单外 3416；白名单缺失时失败关闭；开发者服务器 `invalid_token` → 刷新重放一次 |

## 14. 决定（原"假设与待确认"已全部裁定）

1. **SDK 用户 token**（R8）：SDK 不复用交给 JS 的 code。需要 token 时以 `client_id=<app_id>.sdk`、`prompt=none`、scope = 已同意集合静默 `oauth.authorize`，再 `oauth.token.device`（`Authorization: Device mpdv_…`，无 client secret）换 `mpat_`/`mprt_`；refresh 绑定 `device_key`。若静默授权返回 3413，`mp.request` reject 3413。
2. **本地错误码**（R19）：9000–9099 唯一定义在本文件 §9。
3. **`store` feature**：以 `ids-time-config.md` §4 为准，`store` 是默认开的 feature，不是核心。
4. **animation / e2ee**：`animation` 首版只做 Lottie(JSON) / APNG，`rlottie_backend.rs` 不编译（加 `cfg(feature = "animation-rlottie")`，该 feature 不对外提供）；`e2ee` 按 D15 于 P7 取回或 MLS 重写，P7 前 feature 存在但 `compile_error!` 拒绝开启。
5. **appId 类型**：`SdkConfig.app_id: i64` 改为字符串 `mp_app_…`；`app_kv::scoped_key` 的 `app_id.max(0)` 删除。
6. **Host Key secret 进宿主**：与 `services/mp-identity.md` §3 一致，宿主 SDK 持 `host_key` + `secret` 派生 `sign_key`；清单 GET 只用 `mpmt_` 令牌（R26）。
7. **`allowed_domains` 来源**：`dist.launch.check` 响应的 `allowed_domains{request[],upload[],download[],socket[]}`（production 配置；已入 catalog §6）。未拿到时失败关闭（白名单为空 → 一律 3416）。
