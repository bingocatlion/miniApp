# Design

## Context

- 动机与范围见 `proposal.md`；行为契约见 `specs/sdk/core-runtime` 与 `specs/sdk/platform-bindings`。
- 上游现状（`/Users/mac/Documents/agent-code-platform`）：
  - `crates/uakweb-sdk-core`（约 15 万行，57 个集成测试文件）：`block_on` 29 处（`file_transfer.rs`、`im_protocol_adapter.rs`、`updates/{factory,qts_confirmer,redb_storage}.rs`、`group_channel_session_impl/account_session.rs` 等）；`Cargo.toml` 依赖 `ureq = "2.10"`；feature 只有 `p2p`、`p2p-iroh`、`ffmpeg-linked`、存储与 TLS；约 140 处 `im_protocol` 引用（`migration/sdk-fork-plan.md` 头部）。
  - `sdk/bindings-ffi/src`：`runtime.rs` 为全局 `RUNTIME: Lazy<Arc<Runtime>>` 并导出 `block_on`；绑定源码 `block_on` 403 处（`auth.rs`、`file.rs`、`helpers.rs`、`messaging/*`、`p2p*.rs`）；`udl_filter.rs` 只认 `// @feature(p2p)`；`dart_c_abi.rs` 131 个 `extern "C"` 导出；`api.udl` 2555 行。
  - `sdk/bindings-wasm/src`：无 `block_on`，但导出名为 UakWeb 风格，含 `messaging_impl/`、`p2p.rs`、`animation.rs`。
- DD 约束：`sdk/mp-sdk-core.md`（布局 §2、feature §3、ports §4、两阶段 §5、就绪 §6、线程 §7、凭据 §8、错误 §9、队列 §10、测试 SC-01–SC-12、决定 §14）、`sdk/bindings.md`（UDL §2、各端 §3–§7、CI §10、BD-01–BD-04）、`migration/sdk-fork-plan.md`（逐模块处置 §2、编译矩阵 §5、体积 §6）、`sdk/console-sdk.md` §9、`sdk/ext-bridge-protocol.md`、`_conventions/ids-time-config.md` §4、`_conventions/error-codes.md`。
- 边界：f7 在本 change 的导出签名之上实现 `bridge/` 路由与 `updates/{manifest,launch}.rs`、Harmony 绑定与四端 demo；f8 消费 `console-*` wasm 构建；f5 提供 IM / P2P 服务端。

## Goals / Non-Goals

**Goals:**
- 第 6 周四目标（`aarch64-linux-android`、`aarch64-apple-ios`、`wasm32-unknown-unknown`、主机）按 `sdk-fork-plan.md` §5 矩阵编译通过（G2）。
- 第 10 周 Kotlin、Swift、Dart 三套绑定可生成并通过各自单测，wasm `host` 与三个 `console-*` 构建可加载（G3）。
- 第 14 周 SDK 源码与绑定零 `block_on`、体积在预算内、IM / P2P 客户端与 f5 端到端打通、性能基线入库（G4）。

**Non-Goals:**
- 桥路由、启动票据与清单组装的实现（f7）；本 change 只交付 `bridge_invoke`、`bridge_subscribe`、`prepare_launch`、`verify_launch_ticket` 的签名与返回 9012 的占位。
- 文件、媒体、Store 同步、受信请求的服务端对接与业务完整性（MVP3）；F 只保证模块编译、上游测试绿、接口按 DD 定型。
- E2EE 实现（`e2ee` feature 以 `compile_error!` 占位）、rlottie、`im-group` 运行态。
- Flutter 宿主验证（`bindings-dart` 只保证 C ABI 可生成并有单测）。

## Decisions

### D1. 分叉方式：整仓复制后从叶子到根逐步门控
- 按 `sdk-fork-plan.md` §2 与 §4 迁移到 `sdk/core`，移除 `bin/`、`src/bin/`、上游 harness 示例及 `sdk-difference-harness` feature。`file_protocol_client`、`storage_legacy`、`sdk_api` 与 `integrated_sdk` 留在 `im` feature，供原生和 Web IM 绑定复用。按从叶子到根的顺序完成门控，并在无默认、默认和启用 IM 的配置下分别验证编译。
- 备选：从空 crate 逐模块“拉入”——拒绝，丢失上游测试与提交历史，且无法证明“全部模块迁移”。

### D2. 更新模块命名：IM 增量同步与小程序更新分离
- 上游 `updates/`（pts / qts / channel_poller / hole_manager，约 3.3 万行）是 IM 增量同步，移入 `im/sync/`（feature `im`）；小程序侧新建 `mini_updates/`（feature `updates`，`events.rs`、`manifest.rs`、`launch.rs` 骨架，后两者由 f7 填实现）。
- 说明：`mp-sdk-core.md` §2 布局图把小程序侧写作 `updates/`，`sdk-fork-plan.md` §2 与 proposal 写作 `mini_updates/`；目录名取 `mini_updates/` 以免与上游同名目录在合并历史时混淆，feature 名仍为 `updates`，对外 API 不受影响。

### D3. 每实例 runtime 与纯异步
- `MpSdk` 持有 `RuntimeHolder::{Owned(Runtime), Borrowed(Handle)}`。自有运行时由 builder 以 `min(4, cores)` 个线程和 `mp-sdk-{instance}` 线程名前缀创建。关闭先写回上传队列、回收应用绑定和票据。从外部关闭自有运行时时，剩余的 5 秒预算用于退出执行器。若有调用正在自有执行器上等待关闭结果，先发布共享结果，再由最后一个等待者触发后台退出。借用的执行器只取消本实例任务。
- 绑定改造：UniFFI 0.28 的 `[Async]` 导出直接 `await` 内核 future（UniFFI 自带 foreign executor），不再经 `runtime::block_on`；需要在 SDK runtime 上执行的 future 用 `handle.spawn(...)` 后 `await` JoinHandle。Dart C ABI 改为“立即返回 + 回调 `req_id`”。
- 删除 `runtime.rs` 的 `block_on`、`block_on_with_timeout`；`api_client.rs` 删 `SimpleHttpClient` 的 `ureq` 路径并从 `Cargo.toml` 移除 `ureq`。
- CI：`grep -R "block_on" sdk/core/src sdk/bindings-*/src` 零命中；`cargo tree -i ureq` 为空；debug 构建在 `tokio::runtime::Handle::try_current()` 为平台主线程标记时断言（9030）。
- 备选：保留全局 runtime 但禁止 `block_on`——拒绝，多实例隔离（`P-ENV-ISO`）与宿主卸载 SDK 时资源回收都需要实例所有权。

### D4. feature 依赖图
- 采用 `sdk-fork-plan.md` §1 的 Cargo 定义：`p2p = ["im"]`（P2P 信令与邮箱走 IM 协议连接，见 f5 design D2）、`p2p-iroh = ["p2p", "dep:iroh"]`、`e2ee = ["im"]`、`im = ["dep:mp-im-protocol", "store"]`。`mp-sdk-core.md` §3 表中 `p2p` 依赖写作 `store`，以 Cargo 定义为准：`im` 已依赖 `store`，二者传递闭包一致，只是 `p2p` 多带 `im`。
- `e2ee`：`#[cfg(feature = "e2ee")] compile_error!("e2ee is reserved until MVP5 (D15)")`；`animation-rlottie` 为内部 feature，不出现在任何发布构建与 UDL。
- `management-dev/tenant/ops`：`#[cfg(all(any(feature = "management-dev", …), not(target_arch = "wasm32")))]` 时 `compile_error!`，CI `cargo tree -e features` 再断言（SC-04）；`management` 汇总 feature 只在 CI `cargo check --features management --target wasm32-unknown-unknown` 使用。
- 管理面方法与 DTO 由 f1 生成器写入 `src/management/generated/`，本 change 只接线 `pipeline.rs`（request_id、expected_revision、单飞刷新、`X-Tenant-Id`）。

### D5. 两阶段初始化与凭据
- 阶段一 `build()`：配置校验 → HKDF 派生 `sign_key` 并 `zeroize` `host_secret` → HTTP 客户端 → 存储工厂 → 能力表；用 `(host_key, base_url, storage_root)` 为键的进程内注册表实现幂等，返回 `Arc<MpSdk>`。
- 阶段二 `bind_app()`：`DashMap<AppId, Shared<Future>>` 单飞；`AppSession{ns, sdk: Weak<MpSdk>, epoch}`，`epoch` 在 `unbind_app` / `on_host_logout` 时递增，旧会话调用返回 9010。
- `CredentialProvider` 统一接口 `current() / refresh(reason)`，刷新用 `tokio::sync::OnceCell` 风格的单飞槽；各提供者实现见 `mp-sdk-core.md` §8。设备会话与宿主会话依赖 f3 接口。
- 应用刷新记录由宿主注入的受保护存储管理。Swift 和 Kotlin 使用相同的 UniFFI `SecureStorage` 端口，分别支持 Keychain 和 Android Keystore。端口和共享 C ABI 通过同一命名空间及 `grants` 键访问记录，旧凭据接口可继续访问原地址。SDK 在阻塞工作线程序列化回调，宿主提交替换或删除后再返回。刷新前移除旧令牌，退出和解绑清理对应凭据，普通关闭保留记录。
- 备选：单阶段 `init(config, user)`——拒绝，宿主冷启动时用户未知，且多 appId 需要独立会话。

### D6. 错误类型
- 合并 `error.rs` / `errors.rs` 为 `SdkError` 结构体；`error-codes.md` 的服务端码与 R0–R4 重试类别由脚本生成 `codes.rs`（输入为 f1 产出的 `catalog.json` 附带的错误码表），9000–9099 手写并以表驱动测试逐码覆盖；i18n 词条 `sdk.*` 三语随 SDK 发布。
- UDL 由 `[Error] enum SdkError` 改为 `[Error] interface SdkError`。

### D7. 绑定导出与共享 C ABI
- `api.udl` 按 `bindings.md` §2.1 重写，IM 段移入 `api_im.udl`，`udl_filter` 改为 `filter_udl(udl, enabled: &BTreeSet<&str>)`，`build.rs` 从 `CARGO_FEATURE_*` 读取集合。
- 抽出 `sdk/c-abi-core/`：`mp_sdk_create / free / bridge_invoke / bridge_subscribe / unsubscribe / prepare_launch / verify_launch_ticket / readiness_json / shutdown / free_string`，由 Dart（`mp_sdk_ffi_*`）与 f7 的 Harmony 绑定共用；上游 131 个导出中 E2EE、raw messaging、feed 兼容等 UakWeb 专用导出删除。
- wasm：`host` 为默认 feature，`client-storage-indexeddb` 启用 IM 与持久发件箱。平台通过 `AppSession.im()` 使用已绑定会话，独立集成使用 `MessagingClient.forWire2()`。旧顶层 SDK 与认证、文件接口由显式 `legacy-client` 构建保留。标准包使用同次生成的 JS 和 TypeScript 声明。`console-dev/tenant/ops` 各自 `[features]`，产物名 `mp_console_{dev,tenant,ops}`，体积门禁沿用 `check-bundle-size.js`。

### D8. IM 客户端运行态
- 模块：`im/{client.rs, sync/, adapter.rs, transport/, dialog.rs, session.rs, outbox.rs, credentials.rs}`；`credentials.rs` 实现 `ImCredentialProvider`：调用 `oauth.im.credentials`（设备会话头），在 `expires_in - 120s` 时后台续期，并通过 wire2 `wire.Authenticate` 在连接内重认证；`server_static_key` 用于 Noise_XK。
- 发件箱：`imq::v1::{app_id}` 按应用隔离，`client_message_id` 为 UUIDv7，重试复用（`P-MSG-SEND`）。原生 Rust 使用应用目录中的 SQLite 队列，WASM 使用 IndexedDB。两者按已验证的 Wire2 账号与设备隔离，复用 UUIDv7 到 `random_id` 的映射和回执校验。断线期间可从已授权的句柄提交请求，同一个账号的连接恢复时按入队顺序发送。
- 同步：Rust `AppSession.im()` 装配既有 `UpdatesSyncManager`。本地库以应用目录、容器票据及 Wire2 的账号与设备为隔离域，每个票据有独立的同步游标。同票据重连从已提交游标请求差量。只有当前连接提交首轮差量后，应用快照才报告 `im=CaughtUp`。Rust 宿主可订阅既有 `SdkUpdate` 事件。
- 推送 token：`ImClient::register_push_token(provider, token)`，认证后调用协议 `account.registerDevice`；`on_host_logout` 调 `account.unregisterDevice`。
- `encryption=e2ee` 在 F 返回 9012（`e2ee` 未编译即 SurfaceDisabled 语义）。

### D9. P2P 客户端运行态
- 只在 native 编译 `p2p-iroh`；wasm 不编译 `p2p` 传输，`P2pClient` 在 wasm 下返回 9012。
- 证书：bind 后向 f3 申请设备证书（过期前续签），`peerRegister` 附 `device_cert` 与设备私钥对 `endpoint_id` 的签名（私钥经 `SecureStorage` 端口签名，不出安全存储）。
- 直连握手：iroh 连接建立后在 ALPN `mp-p2p/1` 首帧交换证书与挑战签名，按 f3 离线校验规则校验，失败关闭连接。
- 邮箱：复用上游 `p2p/mailbox_sync.rs`，未确认条目下次重拉。

### D10. 体积与性能测量
- 体积：`sdk-fork-plan.md` §6 脚本；`size-report.json` 记录每个产物与 feature 增量；超出预算 10% 失败，增量偏离 §3 估值 20% 阻断。
- 性能：Android 示例用 `FrameMetrics` / Perfetto 采集主线程阻塞（`E-PERF`），iOS 用 `os_signpost`；基线写 `sdk/perf-baseline.json`。

## Risks / Trade-offs

- [403 处绑定 `block_on` 改异步工作量大、易漏] → 按模块拆任务（auth / file / helpers / messaging / p2p），每个模块完成即在 CI grep 中加入该目录的零命中断言，最后全局断言。
- [UniFFI 0.28 async 在 Kotlin / Swift 的取消语义与 runtime 归属] → 以 `bindings.md` §3 的 Kotlin / Swift 片段为准写平台单测，覆盖取消与 `shutdown` 后调用返回 9010。
- [`platform_adapter.rs` 6502 行中 30 处 IM 注入拆分困难] → 放在门控顺序最后（D1），先保证 `--no-default-features` 编译，再拆 `platform_adapter_im.rs`。
- [iroh 依赖使 `p2p-iroh` 体积 +3 MB 并拉长编译] → `p2p-iroh` 不进默认与非 im 预算产物，单独 CI job。
- [f3 / f5 接口在第 9–10 周前不可用] → 用 `sdk/tests/fixtures` 的录制响应与 mock 服务开发；IM 用 f5 G3 的 staging 实例。
- [体积预算以估值为基准，首版实测可能偏离] → 第 12 周首次实测后若偏离 >20%，提交估值更新评审而非放宽门禁。

## Migration Plan

1. 第 1–2 周完成复制、删除与改名，`rg -i 'uakweb|vben|agent-base' sdk/` 为空（第三方 license 除外）。
2. 绑定产物以 `0.x` 预发布：Android JitPack、SwiftPM 二进制 target、npm 私有 registry；f7 / f8 固定依赖版本。
3. 回滚：各产物保留上一个预发布版本，消费者回退版本号即可；无服务端数据迁移。

## Open Questions

- `bindings-dart` 的 Flutter 宿主端到端验证时间（MVP 阶段决定）：F 只要求 C ABI 生成与单测，不影响本 change 任务。
