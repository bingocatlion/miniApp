# Tasks

> 跨 change 依赖写作 `依赖：fX 任务 N.M`（2026-10-30 已全部编号）；`交付给：` 表示本任务产物由对方任务使用。

## 1. 分叉、改名与删除（第 1–2 周，C1）

- [x] 1.1 复制 `crates/uakweb-sdk-core` 到 `sdk/core`（crate `mp-sdk-core`，版本 `0.1.0`），`im-protocol` 依赖改为 optional 的 `crates/mp-im-protocol`；验证 `cargo check -p mp-sdk-core` 主机默认通过。依赖：f2 任务 2.1（`crates/mp-im-protocol` 随 backend 复制）
- [ ] 1.2 按 `mp-sdk-core.md` §2 删除清单移除 `integrated_sdk.rs`、`sdk_api/`、`file_protocol_client.rs`（IM 文件 RPC 改门控）、`storage_legacy.rs`、`bin/`、`examples/*_harness`、`sdk-difference-harness` feature；验证 `cargo check` 通过且被删文件不存在
  - 进展（2026-11-02）：已删 `bin/`、`examples/*_harness` 与 `sdk-difference-harness` feature。`integrated_sdk.rs`、`sdk_api/`、`storage_legacy.rs`、`file_protocol_client.rs` 是 IM 客户端代码，bindings-ffi 仍引用，第 9 组 IM 运行态也要用，所以按 `sdk-fork-plan.md` §2 改为 gate(im)，不删除；在第 2 组门控时完成本任务。
- [x] 1.3 复制 `sdk/bindings-ffi`（crate `mp-sdk-ffi`）、`sdk/bindings-wasm`（`mp-sdk-wasm` / `@mp/sdk-wasm`）、`sdk/bindings-dart`、`sdk/platforms/{android,ios,desktop,flutter}`，改 `uniffi.toml`（`co.mp.sdk`、`mp_sdk_ffi`、`MpSdk`、`MpSdkFFI`），删除 `plugin_package_crypto.rs` 与提交入库的 `*.db` / `*.sqlite` 并加 `.gitignore`；验证 `cargo check -p mp-sdk-ffi -p mp-sdk-wasm` 通过
- [ ] 1.4 品牌清零：`rg -i 'uakweb|vben|agent-base' sdk/` 为空（第三方 license 除外），环境变量 `UAKWEB_SDK_*` 改 `MP_SDK_*`；验证 CI 品牌扫描 job 绿
  - 进展（2026-11-02）：已实现，`rg -i 'uakweb|vben|agent-base' sdk/` 为 0，`UAKWEB_SDK_*` 改为 `MP_SDK_*`，包名改为 `co.mp.sdk` / `@mp/sdk-wasm`，本地 `brand-check: clean`；CI 品牌扫描 job 恢复后勾选。
  - 进展（2026-12-04）：共享门禁在 `sdk/` 增加 Vben 检查，SDK 跟踪文件无三种旧品牌命中。全仓品牌扫描与六项本机回归通过，远程 `rust.yml` 处于手动停用状态。 [修复回执](../../../docs/bugfix/BugFix-20261204-wire2-brand-gate.md)
- [ ] 1.5 建立 SDK CI 骨架（主机单测、四目标 `cargo check`、clippy `-D warnings`）；验证 PR 上 SDK job 运行。依赖：f1 任务 2.9（`sdk.yml`）
  - 决定（2026-11-02）：建 SDK CI 时一并清理 clippy：`--features im` 下上游 `group_channel_session_impl/common.rs:1125` 的拒绝级 `never_loop` 与 116 个警告、默认构建 52 个上游警告，清理后开 `-D warnings`。

## 2. feature 矩阵与模块门控（第 2–6 周，C1）

- [x] 2.1 落地 `sdk-fork-plan.md` §1 的 `[features]`（design D4：`im = ["dep:mp-im-protocol","store"]`、`p2p = ["im"]`、`p2p-iroh`、`e2ee`、`management-{dev,tenant,ops}`、`management` 汇总）；验证 `cargo check -p mp-sdk-core --no-default-features --features native-tls` 通过
  - 进展（2026-11-02）：`[features]` 按 §1 / D4 落地（另加内部 `animation-rlottie`，`management-*` 挂 `dep:mp-contract`）。本地 `cargo check -p mp-sdk-core --no-default-features --features native-tls` 通过。`file`/`media`/`store`/`request` 目前只是标记 feature：`file` 与 `media` 互相引用（media 任务在 `file/manager_media_*`），按 feature 切模块留给后续重构，非 IM 构建仍编译这些模块。
- [ ] 2.2 门控 `file_protocol_client` 与 `file/*` 中 5 处 `im_protocol` 调用，非 IM 路径改走 HTTP `open.files.presign/complete`；验证 `--no-default-features --features file` 编译且 `file_*` 上游测试绿
  - 进展（2026-11-02）：`file_protocol_client` gate(im)；`file.rs` 与 `file/*` 的 IM 文件 RPC（`protocol_client` 字段、`set_protocol_*`、`resolve_protocol_client_for_file_ops`、`try_execute_protocol_multipart_upload`、`try_resume_queue_{presigned,protocol}_multipart_upload`、`resume_multipart_upload` 的协议分支等）全部 gate(im)；非 IM 构建用新的 `ensure_http_file_transport`，行为等同上游“未接协议客户端”（`Rpc` 模式报同样的错）。媒体元数据类型改从 `file/media_wire.rs` 取（im 下 re-export im-protocol，非 im 下为同字段镜像）。`--no-default-features --features file,native-tls` 编译通过，默认构建 `file_*` 集成测试与 `file::tests` 绿（IM RPC 用例 78 个随 `im` 跑）。**未做**：非 IM 路径仍是上游 HTTP `/api/v1/files/upload`，改走 `open.files.presign/complete` 需服务端契约，留待文件任务。
- [x] 2.3 门控 `storage_layout`、`migrations/v001–v004`（im），拆 `storage_manager.rs` 与 `storage_manager_im.rs`；验证默认与 `--features im` 均编译、`rusqlite_storage_tests` 绿
  - 进展（2026-11-02）：`storage_manager.rs` 拆为通用部分（`StorageConfig`、`StorageStats`、`StorageManager` trait——消息 / IM 设备 / 会话密钥方法 gate(im)、`InMemoryStorageManager`、非 im 的 `SdkStorageManager` + `create_storage_manager` 映射到 `storage/` 后端）与 `storage_manager_im.rs`（gate im，上游代码原样搬入）；`storage/*` 的消息与设备方法 gate(im)。`migrations/` 随 IM 同步移到 `im/sync/migrations/`（gate im）。偏离：`storage_layout` 不 gate——它只有路径常量与目录布局，非 IM 的文件管理器也用（`IN_MEMORY_STORAGE_PATH`、`sidecar_path`、`FILE_CACHE_DIR_NAME`），没有 im-protocol 依赖。验证：默认与 `--features im` 均编译，`cargo test -p mp-sdk-core --features im` 中 `rusqlite_storage_tests` 绿。
- [x] 2.4 把上游 IM 增量同步 `updates/`、`update_state.rs`、`sync_manager.rs` 移入 `im/sync/`；新建 `mini_updates/` 骨架（`events.rs`、`manifest.rs`、`launch.rs`）挂 feature `updates`（design D2）；验证 `--no-default-features --features updates` 编译且不含 IM 符号
  - 进展（2026-11-02）：`updates/`、`update_state.rs`、`sync_manager.rs`、`migrations/` 移到 `src/im/sync/`（`im/mod.rs`、`im/sync/mod.rs`，gate im），crate 根保留 `pub use im::sync::{updates, update_state, sync_manager}` 旧路径别名，IM 调用方与绑定不改。新建 `src/mini_updates/{mod,events,manifest,launch}.rs`（feature `updates`）：`TrackEvent` 与 500 条分批、`ManifestToken` 7 天轮换窗口与 `manifest_url`、`LaunchPlan` 与离线缓存规则，均为纯函数 + 单测，HTTP 调用留给 4.10 / 第 6 组 / f7。验证：`--no-default-features --features updates,native-tls` 编译，`cargo tree -i mp-im-protocol` 在非 im 组合为空。
- [x] 2.5 门控 `messaging_client`、`im_protocol_adapter`、`transport/*`、`dialog_id`、`wire2_config`、`group_channel_session*`（`im-group`）、`conversations` 与 `p2p/*`（`p2p`）；验证 `--features im,im-group,p2p,animation` 编译
  - 群组、频道和对等会话由 `im-group` 编译。账号会话和共享 RPC 仍由 `im` 提供。旧原生与 Web `MessagingClient` 的 feature 接线启用群组与频道。
  - 直接 Rust API 导出探针覆盖两种构建。原生仅 IM 的库测试 902 项通过。启用 `im-group,p2p,animation` 的库测试 1,121 项通过。原生 FFI 和 WASM Host 通过编译。
- [x] 2.6 拆 `platform_adapter.rs`：IM 存储与协议注入约 30 处移入 `platform_adapter_im.rs`（gate im），删除 Rpc callback 桥；验证非 im 构建 `cargo tree -i mp-im-protocol` 为空
  - `platform_adapter.rs` 保留平台检测和传输、存储选择。IM 适配器和 DC 发现由 `im` feature 编译。DC 发现复用 `im/session_rpc.rs` 的回执等待和超时处理，按顺序尝试 `help.getDcOptions` 与回退 `help.getConfig`。
  - 原生 IM 库测试 1,109 项通过，原生 FFI 与 WASM Host 编译通过。Host 和 WASM 非 IM 依赖树均无 `mp-im-protocol`。
- [x] 2.7 接入 f1 生成器产出的 `management/generated/`，实现 `management/{mod,pipeline}.rs`，非 wasm 目标启用任一 `management-*` 时 `compile_error!`；验证 wasm 三子 feature 各自编译、native 启用时编译失败。依赖：f1 任务 4.3（SDK 方法生成）
  - 进展（2026-11-02）：`management/mod.rs` 接线 `generated/`（f1 产物）并在非 wasm32 目标 `compile_error!`；`management/pipeline.rs` 为最小可编译管线：URL 组装、路径参数、GET/DELETE 走 query、其余 JSON body、mutation 带 UUID v7 `X-Request-Id`、Bearer、ops 面 `X-Tenant-Id`、信封解析（`pagination` 折成 `{items, pagination}`）；`expected_revision`、单飞刷新与 R1–R4 重试留给 4.8。验证：wasm32 `management-dev,js` / `management-tenant,js` / `management-ops,js` / `management,js` 均编译，native `--features management-dev` 以预留说明失败，native 默认 `cargo tree -e features` 无 `management`。
- [x] 2.8 `e2ee` 以 `compile_error!` 占位，`animation-rlottie` 设为内部 feature；验证 `cargo check --features e2ee` 以预留说明失败
  - 进展（2026-11-02）：lib.rs `#[cfg(feature = "e2ee")] compile_error!`（“feature `e2ee` is reserved until MVP5 (D15)…”）；`animation-rlottie = ["animation"]` 为内部 feature，只门控上游已清空的 `animation/rlottie_backend.rs`，不进 UDL。`cargo check -p mp-sdk-core --features e2ee` 以预留说明失败。
- [ ] 2.9 迁移并修订 `sdk/scripts/verify-feature-matrix.sh`，覆盖 `sdk-fork-plan.md` §5 全部组合与反向断言；验证脚本退出码 0
  - 进展（2026-11-02）：脚本已重写（新 crate 名 / feature；REQUIRED 编译行、`management-*` native 与 `e2ee` 的必败行、非 im 的 `cargo tree -i mp-im-protocol` 反向断言（host / android / ios / ohos / wasm）与 im 对照、SC-04 `-e features` 无 management；缺目标或 NDK / iphoneos SDK / OHOS NDK 时 SKIP）。本机结果：31 passed、0 failed、5 skipped（core 与 ffi 的 android / ios、core ohos：无 NDK / Xcode）、4 pending（`mp-sdk-wasm` 的 console-* 与非 im 的 ffi，归第 7 组），退出码 0。fork-plan §5 wasm host 行含 `client-storage-indexeddb`，按 §1 它隐含 `im`，所以脚本另加非 im 的 `host-non-im` 行（`indexeddb` 代替）；host 行定义待定。移动端行与 pending 行需 CI 补齐后勾选。
  - 进展（2026-11-29）：原生 FFI 无 IM 的编译与 `mp-im-protocol` 依赖树反向断言均通过。本条继续跟踪移动端与 console 构建矩阵。
  - 进展（2026-12-04）：完成基础 Web 宿主及选配 IM 的实际 WASM 编译与依赖核对，原生三个管理 feature 均通过禁用反向编译。SC-04 现在对 Cargo 依赖图读取失败报错。完整移动端和控制台矩阵仍待验收。 [矩阵回归](../../../docs/bugfix/BugFix-20261204-sdk-feature-matrix.md)
- [ ] 2.10 G2 闸口（第 6 周）：`aarch64-linux-android`、`aarch64-apple-ios`、`wasm32-unknown-unknown`（host 与 console-dev/tenant/ops）、主机四目标矩阵在 CI 全绿；验证 G2 检查表 f6 项勾选并附 CI 链接

## 3. 每实例 runtime 与纯异步（第 3–8 周，C1）

- [x] 3.1 实现 `RuntimeHolder::{Owned, Borrowed}`（design D3），线程数 `min(4, cores)`、线程名 `mp-sdk-{instance}`，删除 `bindings-ffi/src/runtime.rs` 的全局 `RUNTIME`；验证 `should_not_affect_other_instance_when_one_shutdown` 与注入 `Handle` 用例通过
  - Foundation 与原生 Wire2 `ImClient` 已共用生命周期模型。原生 IM 连接、队列及 Dart 完成回调使用各自实例的执行器。 [原生 IM 回归](../../../docs/bugfix/BugFix-20261129-native-im-runtime-isolation.md)
  - 旧版 `SdkClient` 持有实例运行时，认证、文件和消息对象继承相应执行器。P2P 聊天及发现各自持有执行器。兼容本地消息路径使用调用线程，绑定源码已无全局 `RUNTIME`。 [旧版实例回归](../../../docs/bugfix/BugFix-20261129-legacy-sdk-runtime-ownership.md) [消息和 P2P 回归](../../../docs/bugfix/BugFix-20261129-message-p2p-runtime-ownership.md)
- [x] 3.2 消除内核 29 处 `block_on`（`file_transfer.rs`、`file/manager_transfers.rs`、`im_protocol_adapter.rs`、`im/sync/{factory,qts_confirmer,redb_storage}.rs`、`group_channel_session_impl/account_session.rs`）；验证 `grep -R block_on sdk/core/src` 零命中且相关测试绿
  - 文件传输和资源任务共享队列执行器。IM 接收循环及 QTS 确认采用跟随各自生命周期的异步执行器。Redb 存储和 CDN 校验测试直接异步等待。原生默认、IM/P2P 与 SQLite、Chrome WASM 均通过，UniFFI 的 IM 构建通过。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-async-local-workers.md)
- [x] 3.3 绑定 `auth.rs`、`file.rs`、`helpers.rs`、`platform.rs` 的异步操作改为 UniFFI `[Async]` 导出；验证四个模块 `block_on` 零命中、`auth_property_tests` / `file_property_tests` 绿
  - 认证初始化及状态操作已接入 UniFFI 异步路径，Swift 和 Kotlin 均提供 `AuthManager.create`。同步构造只装配本地配置。认证源码中无 `block_on`，文件、SDK 辅助方法及平台入口继续迁移。 [认证回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-auth.md)
  - `FileClient` 本地元数据、分片登记、暂停和恢复等控制方法已改异步。 [本地文件回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-file-state.md)
  - `FileClient` 普通与元数据上传、完整下载和 Range 下载通过所属实例的线程绑定执行器运行。 [文件传输回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-file-rpc.md)
  - `FileClient` 分片提交、SHA-256 计算及完整性校验完成异步迁移。分片拼接和摘要通过阻塞线程执行。 [文件提交回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-file-completion.md)
  - `FileManager` 的传输入队、任务及队列控制、查询和筛选已异步化。接受的队列变更会完成其持久化步骤。 [队列回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-transfer-queue.md)
  - 高层文件资源的入队、状态与请求快照、任务控制及释放临时句柄已异步化。继续迁移立即执行的文件和媒体操作、缓存、SDK 辅助方法及平台入口。 [资源回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-file-resources.md)
  - 文件发送记录、传输并发配置和可续传操作查询已异步化。记录的写入及删除使用实例执行器。 [发送记录回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-file-send-records.md)
  - 从本地路径准备并上传及直接上传缓存文件已使用异步协议执行器。 [本地路径回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-path-uploads.md)
  - 文件字节与本地路径的缓存准备已异步，Swift 与 Kotlin 资源 facade 和示例同步更新。 [文件准备回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-local-file-prepare.md)
  - 字节导入并上传、打开可用文件已异步化，Swift 和 Kotlin 示例等待文件句柄。 [可用文件回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-usable-file.md)
  - 获取可用媒体、视频与封面上传及提取封面后上传都提供异步入口，移动资源 facade 和示例同步接入。 [媒体接口回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-media-access.md)
  - 普通下载、落盘、重试、分片续传和批量下载已异步化。保留原有缓存、错误详情和统计行为。 [兼容下载回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-compat-download.md)
  - 普通上传、带本地元数据的上传、会话进度刷新和批量上传已异步化。直接上传共用操作登记及计数逻辑。 [兼容上传回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-compat-upload.md)
  - 缓存和统计查询、派生图片、索引对账与清理已异步化。Swift 的清理按钮等待持久化缓存清理完成后刷新用量。 [缓存管理回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-file-cache.md)
  - 媒体和合成任务的执行、查询及取消已异步化。宿主停止等待时，已接收的任务继续记录终态。 [媒体任务回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-media-tasks.md)
  - 本地媒体导入、探测、WebM 首帧和帧序列已异步化。Swift 和 Kotlin 播放器等待解码并沿用 RGBA 优先及 PNG 回退。 [媒体解码回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-media-decoding.md)
  - `FileManager.create` 和 `SdkClient.getFileManager` 异步初始化文件管理器，沿用所属实例运行时。 [文件初始化回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-file-create.md)
  - Swift 和 Kotlin 文件资源 facade 等待原生处理器注册。 `file.rs` 已无同步运行时等待，SDK 辅助方法继续迁移。 [处理器注册回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-media-registration.md)
  - `SdkClient` 初始化、关闭、重启、配置更新及前后台状态操作已异步。已接收的切换依次执行。Swift、Kotlin、Flutter 适配同步更新，默认绑定按 Cargo 功能过滤生成。 [生命周期回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-sdk-lifecycle.md)
  - SDK 配置、诊断统计、功能开关、订阅、备份与缓存路径维护已异步。I/O 使用阻塞线程，备份以一致的实例配置生成。 [SDK 数据管理回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-sdk-data.md)
  - 更新监听、请求队列、更新同步、文件诊断及 KV 全部异步。平台入口在线程中登记 JVM/Context，四个指定模块同步等待零命中。认证与文件属性测试模块共 9 项通过。 [请求与 KV 回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-sdk-requests.md)
- [x] 3.4 绑定 `messaging/*`、`messaging.rs`、`p2p.rs`、`p2p_discovery.rs` 改异步；验证 `sdk/bindings-ffi/src` 全目录 `block_on` 零命中、`messaging_property_tests` / `p2p_property_tests` 绿
  - 原生 Wire2 `ImClient` 的创建、平台凭据交换、推送登记和退出使用异步入口。验证外部执行器调用、错误详情和 9012。后续迁移旧版 `MessagingClient`、P2P 及 Dart C ABI 中的同步等待。 [IM 宿主回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-im-host.md)
  - P2P LAN 发现的生命周期、设备列表和事件提取已异步。原生示例按顺序等待同一实例的操作，验证 SDK 本地事件在并发提取时只交付一次。 [发现回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-p2p-discovery.md)
  - P2P 聊天的启停、登记、发送和收件箱已异步。验证连接启停顺序、登记后发送和并发读取只提取一次。Android 收件箱由随宿主生命周期结束的协程轮询。 [聊天回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-p2p-chat.md)
  - 旧版 `MessagingClient` 的连接生命周期、状态查询及消息与连接监听登记已异步。宿主执行器回归覆盖锁等待让出、认证拒绝和断开后的状态。 [连接回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-connection.md)
  - 旧版消息的默认和自定义存储工厂使用异步初始化。覆盖宿主直接创建、创建存储目录和错误详情。Swift/Kotlin 恢复验收工具等待构造和轮询。 [创建回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-create.md)
  - 旧版消息的更新存储查询、诊断快照、会话分页与查找、显式差量同步使用异步入口。会话的原生结构和 Dart JSON 共用读取路径。 [更新查询回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-updates.md)
  - 旧版协议配置及更新监听使用异步入口。账号、API 和传输一起发布，切换时迁移监听。验证失败后保留上一次配置及并发摘除监听。 [协议配置回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-protocol.md)
  - 旧版直接发送、文件消息、回复、读写历史与编辑操作已异步，导入导出移至阻塞线程。验证写入持久化发送队列及本地元数据和回复恢复。 [消息收发回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-message-flow.md)
  - 旧版本地会话、输入状态、反应、在线状态、设置、统计及缓存清理可异步调用。回归覆盖并发成员更新及消息句柄之间的状态隔离。 [本地状态回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-local-state.md)
  - 已配置协议上的频道举报和原始 protobuf 调用使用异步入口。验证格式、未初始化和网络错误边界，消息客户端实现文件的同步等待零命中。 [原始 RPC 回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-rpc.md)
  - 115 个旧版兼容导出完成异步迁移。群组、频道及其他本地会话沿用认证实例的执行器。从非 Tokio 异步宿主验证本地请求 ID 和跨执行器错误详情，整个消息模块同步等待零命中。 [兼容接口回归](../../../docs/bugfix/BugFix-20261129-uniffi-async-legacy-compat.md)
  - 认证和文件属性用例直接等待 SDK 操作。Proptest 保留每项 100 个随机输入及反例缩减。原生绑定源码剩余同步等待集中在 Dart C ABI。 [属性用例回归](../../../docs/bugfix/BugFix-20261129-async-ffi-properties.md)
  - Dart Wire2 凭据构造、推送令牌登记及宿主退出改用完成回调。平台和原始凭据构造复用宿主回调协议。真实 Dart、PostgreSQL 17 和 WebSocket 验证续期、离线出站重放、推送令牌轮换及退出解绑。 [Dart IM 回归](../../../docs/bugfix/BugFix-20261129-dart-async-wire2.md)
  - Dart 认证的登录、令牌恢复、续期、读取状态和退出改用实例执行器及完成回调。真实原生库与 Dart 回环 HTTP 验证同一 isolate 可处理网络请求、会话操作有序、失败后可重试及释放时在途调用完成。 [Dart 认证回归](../../../docs/bugfix/BugFix-20261129-dart-async-auth.md)
  - Dart SDK 实例初始化、前后台切换、状态读取和关闭改用实例执行器及完成回调。保留 `isReady` 的即时读取，验证并发初始化、按序切换、共享关闭结果及定时硬暂停。 [Dart SDK 生命周期回归](../../../docs/bugfix/BugFix-20261129-dart-async-sdk-lifecycle.md)
  - Dart SDK 及产品门面的应用 KV、待处理请求与重试接口改为异步。原生完成回调支持二进制值，SQLite 用例验证写入快照、关闭时排队操作、应用隔离和重启后读取。 [Dart KV 与待处理请求回归](../../../docs/bugfix/BugFix-20261129-dart-async-sdk-kv.md)
  - Dart SDK 协议运行时配置、更新同步、E2EE 指标、文件诊断及可选 P2P 邮箱使用异步完成回调。回环 HTTP 服务验证同步时 Dart 能处理 WebSocket 升级请求及接收失败详情。 [Dart 协议与诊断回归](../../../docs/bugfix/BugFix-20261129-dart-async-sdk-protocol.md)
  - Dart SDK 更新监听器异步注册、替换与清理。原生解除注册后释放旧 Dart 回调，硬暂停或更换协议运行时时保留仍有效的订阅。 [Dart SDK 更新监听回归](../../../docs/bugfix/BugFix-20261129-dart-async-sdk-listener.md)
  - Dart `FileClient` 直接上传、下载与取消改用异步回调。真实 Dart 回环服务验证认证、二进制数据、SDK 错误详情和释放时在途下载。 [Dart FileClient 回归](../../../docs/bugfix/BugFix-20261129-dart-async-file-client.md)
  - Dart `FileManager` 缓存和传输任务初始化改用原生句柄完成回调。首次调用等待同一个初始化结果，文件客户端与管理器各自保留句柄。 [Dart FileManager 初始化回归](../../../docs/bugfix/BugFix-20261129-dart-async-file-manager-open.md)
  - Dart `FileManager` 直接上传、下载及三个队列入口改用完成回调。回环 HTTP 验证应用范围、上传输入快照及释放时在途下载，队列用例验证任务找回。 [Dart 管理器传输回归](../../../docs/bugfix/BugFix-20261129-dart-async-file-manager-transfers.md)
  - Dart 文件队列的任务控制、过滤、并发上限与缓存管理改用完成回调。清理缓存持有原生句柄并等待清理结束后通知 Dart。 [Dart 队列控制回归](../../../docs/bugfix/BugFix-20261129-dart-async-file-manager-controls.md)
  - Dart 的本地文件准备、缓存上传、查询、变体、文件租约与索引修复改用完成回调。Dart 包入口导出已有缓存与变体类型。 [Dart 文件缓存回归](../../../docs/bugfix/BugFix-20261129-dart-async-file-manager-cache.md)
  - Dart 文件发送记录的写入、按文件及状态查询、单项和批量删除通过完成回调；从 Dart 包入口导出记录类型。 [Dart 文件发送记录回归](../../../docs/bugfix/BugFix-20261129-dart-async-file-manager-records.md)
  - Dart 组合文件上传、视频封面、WebM 解码与媒体任务改用完成回调。复用原生任务结果与失败详情，文件管理器 C ABI 清除同步等待。 [Dart 文件媒体回归](../../../docs/bugfix/BugFix-20261129-dart-async-file-manager-media.md)
  - Dart 旧版消息创建、存储和指标读取、监听注册与清理改用完成回调。首次操作等待初始化，旧回调在原生解除注册后释放。 [Dart 旧版消息初始化回归](../../../docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-open.md)
  - Dart 旧版消息协议配置、连接、断开和同步通过实例完成回调。按提交顺序执行，验证真实回环 WebSocket 升级和失败后的连接状态。 [Dart 旧版协议回归](../../../docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-protocol.md)
  - Dart 三个旧版 protobuf 调用、频道举报及误报回执通过实例完成回调，验证真实回环升级与原生错误详情。 [Dart protobuf 和举报回归](../../../docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-raw.md)
  - Dart 文本发送、历史、会话、已读、删除及 Feed 发布通过实例完成回调。原生绑定目录同步等待清零，消息和 Iroh P2P 属性用例全部通过。 [Dart 消息数据回归](../../../docs/bugfix/BugFix-20261129-dart-async-legacy-messaging-data.md)
- [x] 3.5 删除 `api_client.rs` 同步 `ureq` 路径与 `ureq` 依赖；验证 `cargo tree -i ureq` 在默认与 `im,p2p` 组合均为空
  - 已将原生文件配置接到异步 Reqwest，实现原生 `HttpClient`。回环验证取消关闭连接、成功配置保留、错误映射与拒绝重定向。 [回归记录](../../../docs/bugfix/BugFix-20261129-file-config-request-cancellation.md)
  - 原生文件详情和 Range 已复用异步传输。回环验证取消和重开续传、异常范围、同文件并发、解密重试。 [回归记录](../../../docs/bugfix/BugFix-20261129-async-file-range-resume.md)
  - 整文件下载、普通与预签名上传、分片会话和删除已异步化。回环验证整文件取消、代理上传续传、对象存储认证边界和 ETag 确认。`mp-sdk-core` 两种依赖组合均无 `ureq`。 [回归记录](../../../docs/bugfix/BugFix-20261129-async-file-http-migration.md)
- [x] 3.6 文件、sqlite 访问改 `spawn_blocking`，wasm 用 `spawn_local` 与分块 yield；验证 `file_transfer_queue_test`、`rusqlite_storage_tests` 绿
  - `RusqliteSdkStorage` 的打开、迁移和查询已使用阻塞线程。四类文件记录索引在各自实例内串行更新，真实 SQLite 验证锁等待让出与并发后重开。磁盘文件和 IM 专用 SQLite 调用及 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-sqlite-async-transfer-index.md)
  - 原生 `file_manager::FileManager` 的缓存和 Redb 路径已移出异步执行线程。分片写入与检查点一起完成，验收覆盖磁盘等待、失败清理和复用续传。同名的高层 `file::FileManager`、IM 专用 SQLite 及 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-file-cache-workers.md)
  - 高层 `file::FileManager` 原生缓存索引、导入、对账、清理及临时明文使用阻塞线程，真实 SQLite 独占锁验证等待时让出执行器。下载到路径和媒体编解码调用、IM 专用 SQLite 及 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-file-cache-index-workers.md)
  - 高层 SDK 下载到路径的写入、检查点及取消清理已使用阻塞线程。回环验证多分片、旧版检查点、范围校验和暂停续传。原生媒体编解码、IM 专用 SQLite 及 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-path-download-resume.md)
  - IM SQLite 连接初始化、迁移及独立消息、状态、游标与维护操作已移到阻塞线程。真实 SQLite 写锁验证单线程等待让出和 64 位游标恢复。原生 IM 批量事务、媒体编解码和 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-im-sqlite-workers.md)
  - SQLite 的自有批次在阻塞线程执行完整事务。Wire2 历史页和会话快照已采用，真实锁回归覆盖等待、提交和取消回滚。差分、实时推送和游标恢复、原生媒体及 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-im-sqlite-batch-workers.md)
  - 账户差分和实时推送的原子批次已在阻塞线程提交。持久提交后先更新内存游标再归还账户锁，真实写锁回归验证调用方取消后可从已提交 PTS 继续。收件箱页游标写入、位点回退、缓存重建、原生媒体及 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-im-account-commit-workers.md)
  - Wire2 收件箱页、QTS 回退、缓存失效和基线替换已使用自有批次。真实写锁回归验证取消等待后持久游标和恢复状态一致。原生媒体及 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-wire2-recovery-workers.md)
  - 原生 PNG/JPEG 缓存裁剪和压缩的读取、编解码及写入已移到阻塞线程。真实管道回归验证等待期间可调度其他任务，并核对派生尺寸和缓存索引。原生视频与 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-image-workers.md)
  - 原生 WebM 首帧、PNG 与 RGBA 序列的缓存读取、解码、清单和索引写入使用阻塞线程。真实管道覆盖两种缓存清单，链接 FFmpeg 的验收覆盖 VP9 派生。媒体任务和 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-webm-cache-workers.md)
  - 原生视频探测和 PNG/JPEG 缩略图迁移到阻塞线程。真实 VP9 管道验证等待让出、缩略图尺寸和缓存索引、取消时保留原目标。视频编辑、上传预处理、合成与 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-video-preview-workers.md)
  - 原生视频编辑、重封装与转码使用阻塞线程。真实 VP9 管道验证等待让出、WebM/MP4 输出、编码进度及取消前保留原目标。上传预处理、合成与 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-video-editor-workers.md)
  - 原生上传预处理的封面读取、编码、发布和索引迁移到阻塞线程，SDK 转码复用原生编辑入口。真实 VP9 和协议替身验证原始与重封装视频、封面缓存复用和先封面后视频的上传顺序。媒体合成与 WASM 分块继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-video-upload-workers.md)
  - 原生合成的音轨替换、混音、图片与 WebM 叠加及多图层合成在阻塞线程执行，完成后发布文件及索引。真实 H.264/AAC 验收覆盖取消保留原目标、SQLite 写入失败和暂存清理。WASM 分块让出继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-media-composition-workers.md)
  - 浏览器上传 MD5 和 IndexedDB 缓存校验按 1 MiB 让出事件循环。队列中断令牌支持浏览器的 `spawn_local` 调度。Chrome 实测上传摘要、暂停、取消与两种缓存重开。WASM SQLite 的大 payload 分块读取和写入继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-browser-file-transfer-cooperation.md)
  - WASM SQLite 文件缓存新增原子发布的分块载荷，旧 BLOB 增量读取。Chrome 复核读写期间让出、取消清理与同库并发。原生兼容层 `storage_legacy` 的异步 SQLite 访问仍待迁移。 [回归记录](../../../docs/bugfix/BugFix-20261129-browser-sqlite-file-cache-chunks.md)
  - 原生兼容消息库、键值库与可选协议 SQLite 会话库的异步读写移到阻塞线程。锁等待测试覆盖 SDK 及协议后端，兼容非 Tokio 执行器。自定义存储仍可直接调用的借用 IM 批次接口 `try_commit_batch` 继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-native-legacy-sqlite-workers.md)
  - 借用的 IM SQLite 批次也在阻塞线程执行事务和 SQL。回归覆盖真实写锁、事务隔离、取消回滚和连接复用。 [回归记录](../../../docs/bugfix/BugFix-20261129-borrowed-sqlite-batch-worker.md)
  - 最终验证包含默认 SDK 360 项、原生 IM/P2P 与 SQLite 1,487 项和 Chrome WASM 18 项。文件队列与 SQLite 两项指定测试目标共 56 项通过，保留 1 项既有忽略。
- [x] 3.7 `shutdown` 5 秒有界等待并把未完成上传写回持久队列；验证 `should_persist_pending_uploads_when_shutdown` 通过
  - 已持久化上传源，真实 SQLite 重开后可用同一任务 ID 恢复原始字节；尾块写入失败时回收未发布数据。关闭入口、5 秒截止时间及传输恢复验收继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-durable-upload-queue-payloads.md)
  - `SdkClient::shutdown` 的文件队列等待上限为 5 秒。SQLite 与实际 HTTP PUT 验证关停前写回、重开后只发送未完成分片并沿用原会话和 ETag。`MpSdk` Foundation 的实例关闭及注入 runtime 验收继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-upload-shutdown.md)
  - `MpSdk::shutdown` 支持关闭自建运行时和保留注入的宿主运行时。实际 HTTP 验证共享运行时上另一个实例仍可设备登记，关闭实例的连接被取消。 [回归记录](../../../docs/bugfix/BugFix-20261129-foundation-instance-shutdown.md)
  - `should_persist_pending_uploads_when_shutdown`、无响应上传 5 秒截止以及 Foundation 实例隔离均通过。默认 SDK 365 项、原生 IM/P2P 与 SQLite 1,493 项、Chrome WASM 19 项通过。
- [ ] 3.8 CI 门禁：`grep -R "block_on" sdk/core/src sdk/bindings-*/src` 零命中，命中即失败；验证故意引入 `block_on` 的测试 PR 被拦截
  - 全 SDK 本地门禁零命中。SDK 工作流执行正反进程用例，违规样本的命令以 1 退出并定位到文件行。远端 `sdk.yml` 状态为 `disabled_manually`，测试 PR 运行验收待完成。 [验收记录](../../../docs/bugfix/BugFix-20261129-sdk-static-async-properties.md)
- [x] 3.9 debug 构建禁止线程同步等待断言、release 返回 9030；验证 `should_return_9030_when_sync_wait_on_main_thread`（release）通过
  - C ABI 端口使用当前构建的线程策略。两种构建均在调用宿主回调前拒绝等待。debug 触发 BD-04，release 返回不可重试的 `9030 sdk.binding_thread`，包含端口名。

## 4. 两阶段初始化、命名空间与凭据提供者（第 5–9 周，C1）

- [ ] 4.1 实现 `MpConfig`、`MpSdkBuilder`、`build()` 幂等注册表与 `AlreadyInitialized`；验证 SC-01 与“Foundation 不发起 `/oauth2`、`/v1/dist` 请求”用例通过
  - 进展（2026-11-28）：Rust Foundation 通过五路并发复用、同存储根冲突、跨环境根目录隔离、零 HTTP 请求和零存储写入合同。支持原生独立或宿主注入执行器，构建时配置签名 HTTP 客户端及 Dist/Auth origin，WASM 核心编译通过。存储工厂、模块配置和其余宿主端口还需接入。
- [x] 4.2 `host_secret` 经 HKDF 派生 `sign_key` 后 `zeroize`；验证内存快照测试中 `host_secret` 原值不可见
  - 证据（2026-11-28）：`should_clear_the_original_host_secret_buffer_after_hkdf` 使用共享签名密钥向量，在释放分配前检查实际原始口令缓冲区的 43 个字节全部为零。解码暂存、派生密钥与错误路径的原始口令均由 `Zeroizing` 持有。
- [x] 4.3 实现 `ReadinessVector` 与 `EventKind::Readiness` 推送，`im=Disabled` 返回 9012、`ReauthRequired` 只放行 auth；验证 3 个就绪用例通过
  - Rust 已提供就绪快照和账户状态订阅。签名 HTTP 契约验证从 Unbound 到 Binding、成功后的 Authenticated，以及 1206 后回到 Unbound。模块门控与 `EventKind::Readiness` 仍待接入。
  - Rust `AppSession::subscribe_readiness` 输出 `kind=readiness` 的票据级事件。签名 HTTP 验证 IM 未配置返回 9012，同一绑定的不同票据独立终止。
  - 共享宿主桥已验证就绪事件、禁用 IM 及重新认证门控。设备会话返回 3414 时，调用与订阅只放行 `MPAuth`，已有授权流收到 `reauth_required`。重新绑定成功恢复其他模块。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-bridge-reauth-readiness.md)
- [x] 4.4 实现 `bind_app` 单飞、`AppSession{ns, epoch}`、`unbind_app`，1206 → `account=Unbound`；验证并发 5 次只发一次 `oauth.device.session` 与 1206 用例通过（mock 服务端）
  - 五路相同绑定共享签发结果或 1206 拒绝。解绑作废旧句柄和票据。重新启动并绑定后得到新代数。已绑定设备可复用平台账户，交互式登录及用户令牌续期由 4.7 跟踪。
- [x] 4.5 实现 `AppNamespace`（kv 前缀、文件目录、IM 域、token 键）与跨实例隔离；验证 SC-02 与 `P-ENV-ISO` 双实例用例通过
  - 原生 `unbind_app` 已验证保留或清除当前应用目录，两种模式均保护相邻应用的文件。应用级 KV、令牌与 IM 持久化仍待装配。
  - 进展（2026-11-28）：`AppNamespace` 使用共享 Crockford UUID 校验并派生 KV、目录、IM 和 token 范围。Rust `AppKv` 复用原有序列化和 TTL，通过同存储跨应用、不同存储同应用、旧数字 ID 兼容及定向删除用例。仍需用实际 `AppSession`、凭据和 IM 持久化完成 SC-02 全链路。
  - `AppSession::store()` 接入原生 SQLite 与浏览器 IndexedDB。实际绑定合同覆盖同键跨应用及跨实例、票据能力约束、解绑后旧句柄失效、保留与清理。 [存储回归](../../../docs/bugfix/BugFix-20261129-sdk-bound-store.md)
  - 同 scope 的三次签名 HTTP 授权核对不同 app 子客户端及不同环境的设备凭据。解绑清除目标 app 缓存，宿主退出清除其余缓存，另一实例继续复用原凭据。实际 PG17/WSS 验证两套宿主实例的 IM 存储、解绑与断线差量落盘。
- [x] 4.6 实现 `DeviceSessionProvider` 与 `ManifestTokenProvider`（过期前 1h 或 3414 重做挑战；`mpmt_` 到期前 7 天轮换）；验证 SC-08 续期用例（可推进时钟）通过。依赖：f3 任务 7.5、7.6、7.7（设备挑战与设备会话）
  - 证据（2026-11-28）：SDK 通过签名 HTTP 合同验证登记、独立 Auth origin 的 Ed25519 证明、五路并发复用、时钟推进至 23 小时和 3414 触发的续期，以及清单令牌进入 7 天窗口后的单次轮换。实际清单轮换路由见 F3 11.7。应用绑定及 1206 就绪状态由 4.4 跟踪。
- [x] 4.7 实现 `HostMappedProvider` / `NativeAccountProvider` 接口与 `AppTokenProvider` 单飞刷新；验证 SC-03（10 并发 1101 只刷新一次）通过
  - 认证服务已挂载 `oauth.authorize` 的 SDK 静默授权与 `oauth.token.device` 兑换及刷新。受限 PG17 验证 S256、设备和应用约束、首次签发、并发消费、scope 只减、刷新重用吊销及授权撤销 webhook。OAuth 客户端额度按租户与应用累计。
  - Rust `AppTokenProvider` 按绑定代数和 scope 集合共享凭据。SC-03 的 HTTP 合同验证十路 1101 只发一次刷新、各请求各重试一次和不确定结果后退役旧刷新凭据。安全存储、交互式账户端口以及应用 IM 接线继续跟踪。
  - 2026-12-02 Rust 映射宿主接入缓存凭据和 3414 刷新通知。签名 HTTP 验证无效票据不会读取宿主缓存、并发拒绝只通知一次、设备续期失败后提交同账号新令牌可继续使用原应用会话。原生交互登录和各语言宿主适配继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-02-f6-mapped-host-token.md)
  - Web/WASM 接入可选 `hostUserTokenProvider`。Chromium 中验证无效票据和缓存缺失、Ed25519 设备证明、Auth 3414 只通知一次、异步回调拒绝的处理，以及同账号设备会话替换后原应用可继续完成 OAuth 授权。常规宿主与 IM 浏览器合同共六项通过。另用本地 Docker PostgreSQL 17 和 Redis 验证真实 Auth 的开发者授权链。 [端口与用法](../../../docs/detailed-design/sdk/bindings.md#web-映射账号)
  - Swift/Kotlin UniFFI 增加 `forMappedAccount` 与 `PlatformHostUserTokenProvider`。两端实际加载同次编译的原生库，经回环 HTTP 验证缓存为空、设备证明、3414 通知和原会话继续授权。Android 已同步生成源代码，设备包实测和其他宿主端口继续跟踪。 [原生用法](../../../docs/detailed-design/sdk/bindings.md#swift-和-kotlin-映射账号)
  - 原生账号验证成功后的设备绑定事务已通过本地 Docker PostgreSQL 合同。两个请求竞绑同一匿名设备时仅一方提交，旧匿名会话失效，换发凭据保留原宿主密钥环境。OTP、注册、登录路由及 SDK 交互待接入。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-account-device-binding.md)
  - 原生验证码采用带租户 RLS 的专用记录，接入 HMAC 摘要、按联系地址限流、失败次数和一次性消费。Auth worker 批量清理已过期满 24 小时的记录，保留滚动限流数据。迁移 0060、0061 正向、回滚和重新执行均通过。本地 PG17 验证设备会话、验证码、清理及 worker 调度。通知投递、认证路由及 SDK 流程继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-otp.md)
  - `oauth.native.login` 已挂载，支持匿名设备的 Argon2id 口令及验证码登录。PG17 路由合同验证跨设备共用限流、OTP 门槛、15 分钟锁定、重置、设备换发及旧凭据失效。六项登录、验证码和设备会话回归通过。注册、发码路由、邮件短信及 SDK 流程继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-login.md)
  - `oauth.native.register` 已挂载。PG17 验证注册验证码作用域、Argon2id 密码验证器、账号唯一性、旧匿名凭据失效及签发失败时的事务回滚。七项注册、登录、验证码与设备会话合同通过。发码路由、邮件短信及 SDK 流程继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-registration.md)
  - `oauth.native.otp` 已挂载，挑战与加密邮件或短信任务原子提交。PG17 验证返包不暴露验证码、Auth 只能入队、两通道密文可正确解开、跨设备限流与队列写入失败回滚。发码、注册、登录和 TTL 合同共六项通过。通知消费、实际发送及 SDK 流程继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-otp-delivery.md)
  - `native_otp_sender` 已接入邮件和短信网关配置。本地 PG17 与回环接收端验证两通道投递、失效租约拒绝、过期剔除、进程重启后持续重试和幂等请求标识。迁移 0064 核对存量回填与旧入队进程兼容。共 14 项路由、验证码和 worker 合同通过。供应商实际投递与 SDK 原生交互继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-otp-delivery.md)
  - Rust 宿主 `MpSdk::native_account()` 已接入发码、注册、口令和验证码登录。回环 HTTP 合同核对匿名设备签名、登录 1104 后复用设备、换发凭据与启动绑定。Swift、Kotlin、Web 等宿主绑定、原生账号 UI 和本地真实 Auth 的 SDK 链路继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-sdk-native-account.md)
  - Swift 和 Kotlin 已导出三个异步原生账号操作，Android 生成源已更新并编译。两种绑定实际加载相同原生库，各完成 14 个回环请求，覆盖设备签名、1005、1104、注册后的应用绑定和退出。移动端设备制品、Web 等其他宿主导出及本地真实 Auth 联调继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-ffi-native-account.md)
  - Web/WASM 已导出三个原生账号操作，Chrome 和 WebKit 核对发码、注册、1104 后凭验证码登录、应用绑定及退出。五类非法输入在发起网络请求前拒绝。真实本地 Auth、宿主登录界面及其余平台适配继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-web-native-account.md)
  - Rust SDK 已通过真实本地 `mp-server`、Docker PostgreSQL 17 和 Redis 完成原生账号联调。真实通知 worker 通过回环邮件网关实投验证码，SDK 完成注册、口令与验证码登录、应用票据绑定及退出。PG 回读核对一条原生账号、两条已消费验证码、六条已撤销设备会话。其他 SDK 运行时的真实 Auth、宿主登录界面和其余平台适配继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-account-live.md)
  - WASM 在实际 Chrome 和 WebKit 中完成真实 Auth 与分发联调。浏览器使用 WebCrypto 签署设备挑战，完成注册、真实应用票据绑定、口令登录、1104 后的验证码登录和退出。每个浏览器的隔离 PG 数据库均核对两条已消费验证码和六条已撤销设备会话。Swift/Kotlin 的真实 Auth、宿主登录界面及其余平台适配继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-web-native-live.md)
  - 生成的 Swift 与 Kotlin/JVM 绑定加载同一原生库，接入真实本地 `mp-server`、Docker PG17 和 Redis。两端独立验证实投验证码、注册、口令登录、1104 后的验证码登录、真实票据绑定与退出。分发凭据合同含四种 SDK 运行时共 20 项通过。宿主登录界面、其余语言与移动端设备验收继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-ffi-native-live.md)
  - Web 受信宿主通过 `createNativeAppBinder` 在有效票据绑定返回 9011 后打开原生账号弹窗。Chrome 和 WebKit 通过本地 Auth、分发和真实通知 worker 验证注册、口令登录、1104 后的验证码登录及原票据重试。浏览器合同另外覆盖无效票据和取消后迟到的认证成功结果。其他原生宿主界面、语言绑定和移动端设备验收继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-web-native-login-ui.md)
  - Swift 和 Kotlin 原生宿主新增 `bindNativeApp`，保留 9011 登录需要与 1302 票据拒绝。两种绑定通过本地真实 Auth 和分发验证注册后重试原票据、退出后票据失效。原生登录界面和移动端设备验收继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-bind-codes.md)
  - Android `MpNativeAccountBinder` 接入宿主 IM 演示的可选原生账号模式。API 34 ARM64 模拟器通过本地真实 Auth、分发和通知 worker 验证取消、注册、口令、1104 后的验证码登录与原票据绑定。JVM 回归覆盖 Activity 取消后等待在途认证撤销。iOS 宿主界面、其他语言绑定和物理设备验收继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-android-native-login.md)
  - iOS 宿主 IM 演示接入原生登录表单，新增从受信 Wire2 会话读取 `ImClient.userId()`。ARM64 模拟器的真实 Auth 界面合同覆盖取消、注册、口令、1104 后的验证码登录与原票据绑定。真实 WSS 独立复验覆盖双宿主账号、两条在线消息、五条断线补齐及退出后拒绝旧句柄。原生账号到 Wire2 的连续链路、物理设备和其他语言绑定继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-ios-native-login.md)
  - Rust SDK 的两套实例分别使用本地真实 Auth、分发和通知 worker 注册，原生口令登录后沿用同一应用票据绑定。用户同意 `im.session` 后，独立 Wire2 网关完成双向私聊、发送回显及提交回执。PostgreSQL 回读确认消息已提交、退出逐个撤销 Wire2 权限，且另一账号的权限保留至其退出。移动端同链路及其他平台绑定继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-account-wire2.md)
  - Swift 和 Kotlin 绑定新增受信宿主的授权回调与 `AppSession.imWithConsent()`。iOS ARM64 模拟器使用演示同款登录和授权界面，以同一 SDK 完成真实注册、口令登录、拒绝后再次同意 `im.session`、双向私聊和退出。独立 Wire2 网关与 Docker PostgreSQL 核对两条提交回执及设备授权撤销。Android 界面接线及端到端、物理设备与其他平台绑定继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-ios-native-wire2.md)
  - Android 宿主演示接入 `MpNativeConsentUi`。API 34 ARM64 模拟器用真实注册和口令登录，验证拒绝、返回键取消、重试同意及 Wire2 双向私聊。宿主使用经 Wire2 验证的数字账号，退出后清除界面和服务端授权。独立对端保留权限至其退出。物理设备与其余平台绑定继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-android-native-wire2.md)
  - Harmony 宿主接入共享 C ABI 和 N-API 的原生发码、注册、口令或验证码登录与授权回调。macOS Node 加载真实 N-API 与宿主包装，联调实际 Auth、匿名票据复用、拒绝后同意、独立 Wire2 双向私聊及退出。HarmonyOS NEXT 系统 UI、设备和 Dart 绑定继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-harmony-native-wire2.md)
  - Dart 宿主通过共享 C ABI 接入原生发码、注册、登录及异步授权。macOS 实际 Dart VM 验证本地 Auth 实投验证码注册、原票据绑定、口令与验证码登录、拒绝后同意及双向 Wire2 私聊。首轮差量与会话快照均提交后才报告 `caught_up`，其后读取对端消息和提交回执。Flutter 宿主、映射账号缓存端口和设备产物继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-dart-native-wire2.md)
  - Harmony 与 Dart 共用映射账号缓存读取和刷新回调。本机实际 N-API、Dart VM 与验证 Ed25519 的回环 Auth 合同确认空缓存返回 9011、无效票据在读取缓存前拒绝、3414 只发一次通知、同账号换新可继续授权、换账号吊销旧句柄和票据。Flutter 宿主及移动设备验收继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-mapped-harmony-dart.md)
  - Rust 应用 OAuth 增加受保护存储端口。签名回环 Auth 合同验证同一设备和账号重启后恢复刷新、十路并发只兑换一次、退役旧令牌失败时不发请求、交换结果不确定时下一次重新授权，以及单应用解绑和宿主退出清理。Flutter 端到端按设计在 MVP 跟踪，移动宿主安全存储适配和设备验收仍待验证。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-app-refresh-storage.md)
  - Harmony 与 Dart 平台宿主已接通共享安全存储端口。实际 N-API 与 Dart VM 通过签名回环合同验证有效账号读取、解绑或退出时按范围清理、普通关闭保留记录。C ABI 通过原始字节往返、无效内容拒绝与删除合同。Android/iOS 适配和系统凭据库的真机验收继续跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-credential-ports.md)
  - Swift/Kotlin UniFFI 接入 `PlatformSecureCredentialStore`。Android API 34 模拟器验证 Keystore，iOS ARM64 模拟器验证 Keychain，包括原始字节读写、覆盖、命名空间隔离及幂等删除。Swift 加载实际 Rust 动态库验证退出删除。Rust 设备会话与 SC-03 合同共 35 项通过。跨平台发行和真机矩阵分别由 F6 SDK 发行及 F7 13.1 跟踪。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-mobile-credential-storage.md)
- [x] 4.8 实现 `ManagementCredentialProvider`（Bearer JWT、`auth.refresh` 单飞，wasm）；验证 wasm 单测 `should_refresh_once_when_concurrent_401` 通过
  - Chrome 验证 20 次并发 1101 只刷新一次，逐个重放保留原正文和请求 ID。刷新拒绝只调用一次，换账号后的旧回执作废。开发、租户、运营及汇总 WASM feature 组合均编译。
- [x] 4.9 实现 `update_host_user_token`、`on_host_logout`（清全部 appId 的 `.sdk` token 与 `mpdv_`）；验证登出后各 namespace token 为空
  - Rust `MpSdk::on_host_logout()` 已关闭应用绑定和票据并清除本地设备会话与应用 OAuth 缓存。本地 WSS 合同验证退出后旧句柄失效，重新绑定必须签署设备挑战。
  - 映射宿主通过异步 `update_host_user_token` 续期，Swift、Kotlin 及 Web 提供相同入口。签名 HTTP 验证并发同令牌只签一次、保留同账号绑定、拒绝跨账号续期、退出后拒绝重新激活。Chrome 宿主验证并发续期及登出后 `account=unbound`。
  - Native 模式接入 `oauth.session.logout`。受限 PG17 Auth 合同验证同设备的会话及 OAuth 族已吊销，另一设备、设备公钥与清单令牌保留。SDK HTTP 合同验证本地退出先于 Auth 请求，远程拒绝后仍保持本地退出。Swift 和 Kotlin JVM 生成入口通过编译，Web Host 通过编译。 [Native 登出合同](../../../docs/bugfix/BugFix-20261129-native-device-logout.md)
- [x] 4.10 导出 `prepare_launch`、`verify_launch_ticket`、`bridge_invoke`、`bridge_subscribe`；验证四个入口在 Kotlin / Swift / wasm 生成代码中可调用。交付给：f7 任务 5.1–5.6、6.2
  - 2026-11-28 Rust `MpSdk` 已接通 `prepare_launch` 和 `verify_launch_ticket`，由实例级设备签名端口提供注册与清单令牌。桥接口和跨语言导出继续跟踪。
  - 原生 `host` UDL 接入现有实现，Swift 与 Kotlin JVM 调用样例编译通过。新生成的 WASM 包在 Chrome 调用四个入口，并经真实本地 Auth、PG17 和 WSS 验证五个桥回调、两次设备签名及票据关闭。 [生成回归](../../../docs/bugfix/BugFix-20261129-sdk-uniffi-filtered-udl.md)

## 5. 错误映射（第 6–8 周，C1）

- [ ] 5.1 合并 `error.rs` / `errors.rs` 为 `SdkError` 结构体，UDL 改 `[Error] interface SdkError`；验证上游变体全部折叠、编译通过
- [ ] 5.2 由错误码表生成 `codes.rs`，实现信封与 OAuth 错误体映射（`invalid_grant`→3411 等）及 R0–R4；验证 SC-07 契约测试遍历全部服务端码通过
- [ ] 5.3 9000–9099 表逐码触发测试与 `sdk.*` 三语 i18n 词条；验证表驱动测试每码一例、三语 key 校验通过

## 6. 离线队列（第 8–9 周，C1）

- [x] 6.1 事件队列 `evq::v1::{app_id}`：上限 5000 条 / 2 MB FIFO 淘汰，前台 30s 或满 100 条刷新，1005 按 `Retry-After`；验证淘汰与刷新用例通过（可推进时钟）
  - `MpSdk::event_queue` 已接入 SQLite 与 IndexedDB。应用、宿主及设备隔离，入队时生成缺失的 `event_id`，原生测试验证重开、5,000 条与 2 MiB FIFO，真实 Chrome 验证独立句柄并发入队及持久化。
  - `MpSdk::flush_events` 发送已签名的队列前缀，并校验完整回执。隔离 HTTP 服务验证 1005 后持久化 `Retry-After`、到期前无额外请求、保留未确认的事件和并发入队。
  - `EventReporter::run` 接入宿主前台状态。推进时钟验证 29 秒无请求、第 30 秒发送，隔离签名服务验证第 100 条、切后台、后台继续离线入队，以及 1005 到期后使用原事件 ID 重试。生产 `dist.events.batch` 挂载与小程序桥接分别由服务端和宿主任务跟踪。
- [x] 6.2 上传持久队列：每 appId 未完成超过 50 返回 9017，杀进程后按分片续传；验证 `file_manager_backend_queue_integration_test` 与 9017 用例通过
  - Rust `FileManager` 的应用隔离队列已实现 50 条上限，新入队和重试均返回 9017。并发、SQLite 重开、跨 appId、取消释放与写入故障回归通过。
  - 满额重开后，原生缓存上传恢复复用原有的子任务与分片会话。SQLite 合约预存首片 ETag，只续传余下两片，并验证缓存内容改变时拒绝恢复。旧观察线程的暂停快照无法反复覆盖新进度。
  - 原生独立进程合约通过。首片通过本地 HTTP 写入并确认 ETag，第二片在途时终止上传进程。重开同一应用的 SQLite 自动恢复原任务与同一分片会话，仅 PUT 第 2、3 片。该进程中断合同使用文件 RPC 夹具。
  - Web 直接传输按应用隔离调度与 IndexedDB 恢复。Chrome 合约验证 50 条恢复后第 51 条返回 9017、取消释放名额、重试重新占位、其他应用可继续上传。
  - Web 高层资源上传与直接上传共用同一应用的 50 条限额，暂停保留额度，取消中止当前尝试并释放额度。
  - 共享同一 IndexedDB 的页面在读写事务内一起检查额度并写入状态和请求。取消提交后释放名额，失败及取消任务的重试重新竞争名额。同源 Chrome 双页面合同确认每轮只有一项取得最后名额，另一项返回 9017。
  - Web 持久化直接上传按服务端阈值切换 HTTP 分片。Chrome 关闭页面后继续同一会话，跳过已存 ETag；完成响应丢失时按原文件 ID 核对状态及大小。
  - Web 高层资源上传在接收任务时持久化缓存源，按主资源和封面分别保存检查点。Chrome 关闭页面后恢复缓存文件、字节准备上传、已有封面和自动提取封面的会话。已完成的小封面使用原回执，视频只补缺片。
  - Web `direct_s3` 按原文件和会话刷新未确认分片。过期时间到达时刷新该片，401/403 后刷新一次。Chrome 合同核对首片只传一次、IndexedDB 仅保存会话和收据以及直传省略应用凭据。
  - Web 在独立 PG17、真实 `mp-server` 登录及本地文件存储通过端到端续传。Chrome 首次上传第二片的确认被保留，重开后沿用原会话，服务端返回序列 1、2、2、3，最后鉴权下载核对完整字节。
  - 浏览器跨源直传真实 MinIO 验收通过。原第二片 URL 到期返回 403，Chrome 重开只刷新第 2、3 片。原会话完成后鉴权下载 10,485,762 字节，SHA-256 一致。
  - 原生 `file_manager_backend_queue_integration_test` 在真实 `mp-server`、PG17、Redis 和本地存储通过。设备绑定 Wire2 登录、并发文件 RPC 角色隔离、下载对账及 HTTP 队列暂停、恢复和取消均经过验收。
- [x] 6.3 受信请求不排队，网络不可达直接 9001；验证 `should_return_9001_without_queue_when_offline` 通过
  - 原生 Rust 宿主 `AppSession::trusted_request` 走当前启动票据的 HTTPS 白名单。回环实测验证离线立即返回 9001、重新监听期间无补发、显式新请求正常到达。已绑定会话在真实 TCP/TLS 失败时返回相同错误，拒绝越权 scope 和端口。
  - WASM 内核复用同一启动票据策略及 OAuth。Chrome 确认 Fetch 失败返回 9001，正常 Fetch 可读取真实响应，响应大小上限为 10 MiB，取消信号随请求释放。
  - 原生和 Web 宿主已接入异步 `MPRequest`。原生回环合同验证 3416、9001、9003 和无补发。Chrome 通过生成的 WASM 宿主绑定、已授权票据和实际 TLS 对端断开，返回带原请求 ID 的 9001。 [桥接回归](../../../docs/bugfix/BugFix-20261129-sdk-trusted-request-bridge.md)

## 7. 平台绑定（第 6–10 周，C1）

- [x] 7.1 `udl_filter` 改为通用 `@feature(<name>)`，可过滤 `im`、`im-group`、`p2p`、`animation`、`e2ee`，保留不成对拒绝，并为每个名生成 `real_udl_without_<f>_has_no_<f>_api`；验证 BD-01 全部用例通过且全组合 UDL 不含 `management`
  - 进展（2026-12-02）：格式错误的标记现在带行号拒绝生成，已验证 Cargo 连字符键、组和加密标记的独立过滤，以及当前 UDL 的 64 种组合。宿主精简版和 IM/P2P 版均可生成 Swift、Kotlin。组与加密的生产声明拆分继续由本项跟踪。 [验收记录](../../../docs/bugfix/BugFix-20261202-sdk-udl-feature-markers.md)
  - 2026-12-03 仅启用 `host,im` 时过滤显式群聊和频道命令。默认 Android、Apple 发行包与旧客户端兼容包显式启用 `im-group`，过滤后的发行接口与改动前逐字节一致。生产加密声明继续由本项跟踪。 [群聊绑定验收](../../../docs/bugfix/BugFix-20261203-uniffi-im-group.md)
  - 2026-12-03 E2EE 操作声明已按预留特性过滤。五个独立反向用例和 128 种组合检查通过，`e2ee` 构建以 D15 预留错误退出。Swift 实际原生绑定核对签名前返回 9012，ARM64 AAR 验证 E2EE 操作与管理面路径缺席。 [BD-01 验收](../../../docs/bugfix/BugFix-20261203-uniffi-reserved-e2ee.md)
- [ ] 7.2 按 `bindings.md` §2.1 重写 `api.udl`（`MpConfig`、`MpSdkBuilder`、`MpSdk`、`AppSession`、`AuthClient`、`StoreClient`、`Subscription`、各 `[Trait, WithForeign]` 端口），IM 段移入 `api_im.udl`，保留 `PlatformMediaProcessor` 签名；验证生成成功且不含 `SdkClient`、`create_client`
  - 进展（2026-11-29）：原生无 IM 构建可独立生成 Swift 与 Kotlin 并启动、停止宿主。生成产物排除 `SdkClient`、`createClient`、`ImClient` 和 Wire2 配置，保留媒体端口。强类型应用门面、独立 IM UDL 和启用 IM 时的旧接口迁移仍由本项跟踪。 [构建与验收记录](../../../docs/bugfix/BugFix-20261129-sdk-native-host-without-im.md)
  - 2026-12-03 IM 独有声明迁入 `api_im.udl`，两份源文件的特性标记分别校验，保留共享宿主接口引用。四种配置的 Swift、C 头及 Kotlin 生成物逐字节一致，纯宿主及带 IM/P2P 的原生绑定合同通过。Apple 脚本使用同次 Cargo 构建输出的接口。IM 构建中 `SdkClient`、`create_client` 的迁移仍由本项跟踪。 [阶段回执](../../../docs/gates/evidence/f6-local-im-udl-split/receipt.json)
  - 2026-12-03 原生平台构建的 Swift、Kotlin 和 Android 符号表均已移除 `SdkClient`、`create_client`。旧版 Dart 与上游示例通过显式 `legacy-client` 构建获取兼容入口。应用级 `AuthClient`、`StoreClient` 的强类型绑定及旧 `AuthManager` 的调用迁移仍由本项跟踪。 [阶段回执](../../../docs/gates/evidence/f6-local-native-platform-client/receipt.json)
  - 2026-12-03 Swift 和 Kotlin 的 `AppSession.store()` 已提供带票据校验的异步读、写、删除。纯宿主也可生成这些接口。两个 Swift 宿主经本机 Auth 与隔离 PostgreSQL 验证二进制值、TTL、删除和退出拒绝。分页查询、批量清理、云同步以及 `AuthClient` 和 `AuthManager` 迁移继续由本项跟踪。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-store.md)
  - 2026-12-03 应用 Store 新增字面前缀分页和原子批量清理，同时接入 Swift 与 Kotlin 绑定。SQLite 和 Chrome 实际 IndexedDB 合同核对过期跳过、续页、删除计数和作用域隔离。云同步、应用级 `AuthClient` 与现有 `AuthManager` 迁移继续由本项跟踪。 [阶段回执](../../../docs/gates/evidence/f6-local-native-store-pages/receipt.json)
  - 2026-12-03 Swift 和 Kotlin 的 `AppSession.auth()` 已提供应用级 `authorize()` 和静默 `login()`，保留票据限制、平台错误码和受信同意端口。两端实际绑定在本机 Auth 与 PostgreSQL 分别通过两账号四份授权码的 S256 核对及退出失效。资料读取、授权列表和撤销的服务端接口与原生接入、Store 云同步以及旧 `AuthManager` 迁移继续由本项跟踪。 [阶段回执](../../../docs/gates/evidence/f6-local-native-auth-client/receipt.json)
  - 2026-12-03 `GET /oauth2/userinfo` 已按签发域和用户 Bearer 确认租户及生效作用域，手机号与邮箱披露在同一事务写审计。Rust 内核与 Swift、Kotlin 绑定新增 `getUserInfo`，SDK 使用内部应用令牌并在 1101 时重试一次。授权列表、撤销、Store 云同步与旧 `AuthManager` 迁移继续跟踪。 [阶段回执](../../../docs/gates/evidence/f6-local-userinfo/receipt.json)
  - 2026-12-03 `GET /v1/open/authorizations` 已接通 SDK 用户 Bearer。按应用或宿主账号视图读取活跃授权，续页游标绑定租户、账号及视图。实际设备凭据经 S256 兑换后通过 PG17 合同。授权列表的原生绑定、R1 撤销、Store 云同步与旧 `AuthManager` 迁移继续跟踪。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-authorization-list.md)
  - 2026-12-03 Rust `AppSession` 与原生 `AuthClient.getAuthorizations()` 已接通应用视图。两个 Swift 宿主和两个 Kotlin/JVM 宿主经本机真实 Auth、隔离 PostgreSQL 各读到当前应用的 `im.session` 授权。接口保留票据生命周期检查，拒绝其他应用的记录和意外分页。R1 撤销、Store 云同步与旧 `AuthManager` 迁移继续跟踪。 [原生验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-authorization-list.md)
  - 2026-12-03 R1 应用级撤销接口已接通。PostgreSQL 合同覆盖真实 SDK 令牌、跨应用拒绝、并发撤销、旧授权码拒绝及 webhook 入队失败时回滚。原生撤销方法及本地凭据清理继续跟踪。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-r1-revocation.md)
  - 2026-12-03 Rust `AppSession::revoke_authorization` 与 Swift、Kotlin `AuthClient.revokeAuthorization()` 已接通应用级 R1。两个 Swift 和两个 Kotlin/JVM 宿主经本机 Auth、Wire2 和 PG17 分别完成撤销及退出。SDK 合同覆盖并发续期、受保护存储的删除重试及其他应用隔离。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f6-native-r1-revocation.md)
  - 2026-12-03 已建立的 Wire2 连接通过 R1 专项验收。撤销后收到加密终态和策略关闭，旧协议凭据和恢复票据均失效。 [服务端验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f5-r1-online-revocation.md)
- [ ] 7.3 Kotlin 绑定生成与 `co.mp:mp-sdk` 打包（三个 ABI、`KeystoreSecureStorage` 骨架）；验证 `./gradlew :mp-sdk:test` 通过且 `build`、`bindApp` 为 `suspend`
  - 决定（2026-11-02）：本机只构建 arm64-v8a；armeabi-v7a 与 x86_64 进入任务 7.9 的发布流水线。
  - 进展（2026-11-02）：arm64-v8a `.so` 由 cargo ndk 构建（`android,im,animation`）；Kotlin 绑定从过滤后的 UDL 生成（`co.mp.sdk`）；`./gradlew assembleRelease` 产出 `mp-sdk-android-release.aar`，`testReleaseUnitTest` 53 个用例 52 通过、1 个忽略（`demos/demos_video.mov` 夹具缺失，上游同样缺失）。未完成：armeabi-v7a / x86_64 两个 ABI、`KeystoreSecureStorage` 骨架、`build` / `bindApp` 为 `suspend`（依赖第 4 组 MpSdk 门面）。
  - 进展（2026-11-29）：Android ARM64 AAR 从同次目标构建的过滤 UDL 生成 Kotlin，包含平台 IM。Gradle 53 项通过，1 项因缺少演示视频跳过。已验证 `build`、`bindApp`、`im` 的 suspend 签名、1,097 个 UniFFI 导出和 `co.mp:mp-sdk:0.1.0` 的 POM。Keystore 骨架与另外两个 ABI 的发布验收仍待完成。 [验收记录](../../../docs/bugfix/BugFix-20261129-android-platform-im-aar.md)
  - 进展（2026-11-29）：`KeystoreSecureStorage` 已打入 ARM64 发布 AAR。API 34 模拟器验证命名空间隔离、密文认证、中断写入恢复和从存储加载 Wire2 密钥后原生 SDK 启停。Gradle 的 Debug 和 Release 单测各通过 53 项。其他 ABI 的发布验收仍待完成。 [Keystore 验收](../../../docs/bugfix/BugFix-20261129-android-keystore.md)
  - 进展（2026-12-02）：从同一次 ARM64 Rust 构建输出的 UDL 生成 Kotlin，发布 AAR 确认 1,181 个 UniFFI 导出及 `co.mp:mp-sdk:0.1.0` POM。Gradle Release 单测 53 项通过，1 项缺少视频夹具跳过。 [Android 产物回执](../../../docs/gates/evidence/f6-local-android-native-surface/receipt.json)
- [x] 7.4 Swift 绑定与 xcframework（`ios-arm64`、`ios-arm64_x86_64-simulator`、`macos-arm64`）、SwiftPM 产品 `MpSdk`；验证 `build-xcframework.sh` 后 `swift test` 通过
  - 完成（2026-11-02）：`sdk/scripts/build-xcframework.sh` 重写为四个 target、从按 feature 过滤后的 UDL 生成 Swift、lipo 合并模拟器切片；产物为 `macos-arm64`、`ios-arm64`、`ios-arm64_x86_64-simulator` 三个切片；`swift build` 通过，`swift test` 39 个用例 0 失败（4 个为上游即跳过）。features 为 `native-tls,im,animation`（MpSdk 门面前 ffi 的 SdkClient 仍包 IM 客户端）。
- [ ] 7.5 把 Dart 绑定迁到 f7 任务 4.1 建立的 `sdk/c-abi-core`（design D7），删除 UakWeb 专用导出；验证符号检查只含 `mp_sdk_ffi_` 前缀、`bindings-dart` 单测通过。依赖：f7 任务 4.1
  - 决定（2026-11-02）：迁到 `sdk/c-abi-core` 时删除 `sdk/bindings-ffi/src/dart_c_abi.rs` 的旧 C ABI，统一依赖 c-abi-core，避免 `mp_sdk_ffi_free_string` 等符号重名链接失败。
- [x] 7.6 wasm `host` 构建导出 `MpSdk.create / bridgeInvoke / bridgeSubscribe / prepareLaunch / verifyLaunchTicket / readiness / shutdown`；验证 `wasm-pack test --headless --chrome` 通过
  - 决定（2026-11-02）：Web 宿主带不带 IM 由 feature 控制：正式产物不含 IM（`indexeddb` 存储），带 IM 的构建只在 MVP5 显式开启；`sdk-fork-plan.md` §5 已改为两行。
  - 完成（2026-11-28）：无 IM 的 `host` 产物通过 `wasm-pack test --headless --chrome` 的初始化、非法配置和关停合同。`host,client-storage-indexeddb` 产物在 Chrome、真实 OAuth 和 PG17/WSS 验证应用账号绑定、appId 不一致返回 1302、首连同步及票据结束事件。生成的 TypeScript 声明覆盖宿主端口、启动计划、就绪和回调。F7 9.1 继续跟踪 dimina 容器注册。
- [x] 7.7 wasm `console-dev/tenant/ops` 构建与字符串扫描（dev 不含 `/api/v1/admin`、`/api/v1/tenant`，tenant 不含 `/api/v1/admin`、`/api/v1/dev`）；验证 CS-10 / SC-04 扫描通过。交付给：f8 任务 10.1、10.4（消费方）
  - 2026-12-02 本机三套独立制品均通过实际字符串扫描、目录漂移检查及 Chrome 回环验证。三种构建的依赖图均排除 IM，原生默认依赖图排除管理面。SDK CI 已配置构建扫描，发布体积和 F8 的 TS 接入各自继续验收。 [任务快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-02-f6-console-wasm.md)
- [ ] 7.8 native 产物（APK、xcframework、Dart 库）`strings` 扫描三个管理面路径零命中；验证 CI 扫描 job 绿
  - 进展（2026-11-02）：Android `libmp_sdk_ffi.so`、iOS 三个切片的 `libmp_sdk_ffi.a`、wasm 包的 `strings` 扫描三个管理面路径均为 0 命中（删除了上游 feed 兼容统计上报 `/api/v1/admin/metrics/feed-compat/report`）；Dart 库待第 7.5 后扫描；CI 扫描 job 待 CI 恢复。
  - 进展（2026-12-02）：产物扫描在最近的 Android APK、AAR 和 iOS 模拟器 xcframework 中复现三个管理面前缀。宿主签名与清单路径现于编译期选定分发和 OAuth 路由。Android 发布 AAR、Swift xcframework 和 Dart Linux 库已接入扫描步骤，目标 CI 结果继续跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261202-native-sdk-management-paths.md)
  - 进展（2026-12-02）：新编译的 macOS ARM64 Dart 动态库扫描三个管理面路径均为零，真实 Dart 加载后通过原生生命周期和 KV 等五项测试。
  - 进展（2026-12-02）：启用 IM 和 Iroh 的 Swift ARM64 模拟器 xcframework 三个管理面路径均为零，配套 Swift 绑定通过类型检查。设备、macOS 与通用模拟器组合的发布包继续验收。 [Swift 产物回执](../../../docs/gates/evidence/f6-local-swift-native-surface/receipt.json)
  - 进展（2026-12-02）：重新打包的 ARM64 Android 发布 AAR、签名演示 APK 和原生库三个管理面路径均为零。AAR 与 APK 的 SDK 库字节一致。 [Android 产物回执](../../../docs/gates/evidence/f6-local-android-native-surface/receipt.json)
  - 进展（2026-12-02）：标准脚本构建完整 Swift Release xcframework。macOS ARM64、iOS 设备 ARM64 与双架构模拟器均经 lipo 核对和路径扫描，SwiftPM 本机 35 项通过、4 项跳过。macOS Cargo Release 动态库复现 LINKEDIT 加载失败，本机从同一静态归档重链后通过三项 Dart 测试。标准动态库打包、Dart Linux 与 CI 回执仍待验收。 [Apple Release 回执](../../../docs/gates/evidence/f6-local-swift-release-d163615f/receipt.json)
  - 进展（2026-12-02）：标准 Dart macOS ARM64 Release 打包已通过。包内库与修复前的 1,175 个外部定义符号一致，三个管理面路径均零命中。Dart 原生加载、认证、生命周期和 SQLite KV 共七项通过。Dart Linux 与 CI 回执仍待验收。 [Dart Release 回执](../../../docs/gates/evidence/f6-local-dart-macos-release-4ce9301e/receipt.json)
  - 进展（2026-12-02）：本机离线 Docker 按 CI 构建命令生成 Dart Linux x86-64 Release 库。C ABI 加载、三个管理面路径零命中、七项 Dart 原生测试均通过。GitHub SDK 工作流仍为手动停用，CI 门禁待验收。 [Linux Release 回执](../../../docs/gates/evidence/f6-local-dart-linux-x64-3f76a6d9/receipt.json)
- [ ] 7.9 预发布流水线：`0.x` 版本与 `mp-sdk-core` 同号发布到 JitPack、SwiftPM、npm 私有 registry，`X-SDK-Version` 一致；验证版本一致性检查脚本通过
  - 进展（2026-11-29）：Android CI 配置三 ABI AAR、Kotlin 单测、Maven POM、JNI 导出和版本检查。GitHub 的 `sdk.yml` 处于手动停用状态。远程三 ABI 验收与各平台预发布仍待完成。 [Android 发布检查](../../../docs/bugfix/BugFix-20261129-android-release-aar-gate.md)
  - 进展（2026-12-04）：版本预检已覆盖 Kotlin、Swift 和 Dart 所用的 Rust 组件、Android Maven 配置、Dart/Flutter、WASM 和 Web 宿主清单。本机通过 `0.1.0` 检查和版本漂移回归。SwiftPM 本地证实纯语义化标签可满足精确依赖。待验收实际渠道产物和真实请求版本头。 [回归记录](../../../docs/bugfix/BugFix-20261204-sdk-release-preflight.md)
  - 进展（2026-12-04）：从当前源码编译并离线打包 `@mp/host-web@0.1.0`，在独立目录安装并成功导入公共入口。现有本机 Maven POM 也为 `co.mp:mp-sdk:0.1.0`。Web 清单仍启用 `private`，私有 registry 发布配置待验收。 [本机包回执](../../../docs/gates/evidence/f6-local-sdk-version-6f51d1bc/receipt.json)
  - 进展（2026-12-04）：补齐平台 GET 与 DELETE 的运行时版本头，原生回环核对签名 POST、资料读取、授权撤销与 IM 凭据兑换。新编译的 Web 宿主在 Chrome、WebKit 分别发出 14 个 `0.1.0` 请求，匹配 WASM 导出的版本与 npm 清单。发布渠道实物仍待验收。 [请求头回归](../../../docs/bugfix/BugFix-20261204-sdk-platform-version-header.md)
  - 进展（2026-12-04）：新增 SwiftPM 制品打包和 CI 产物步骤。历史三切片 xcframework 与同版 Swift 绑定在本机打包，实际 SwiftPM 解析产品、URL 与 SHA-256 通过。拒绝当前工作区中头文件不匹配的旧本地二进制。SwiftPM 远程下载和其余渠道发布继续验收。 [本机回执](../../../docs/gates/evidence/f6-local-swiftpm-stage-20261204/receipt.json)
  - 进展（2026-12-04）：新增 Web 宿主 npm 打包与 CI 产物步骤。从当前源码编译 `@mp/host-web@0.1.0`，经本机带鉴权的 registry fixture 以 `restricted` 和 `next` 发布，消费者下载并导入公共入口，匿名读取返回 403。目标私有 registry 的实物验收仍待完成。 [本机回执](../../../docs/gates/evidence/f6-local-npm-stage-20261204/receipt.json)
  - 进展（2026-12-04）：Android CI 在三 ABI、JNI 导出、管理路径和版本通过后生成 JitPack 发布目录。JitPack 按同名语义化标签校验摘要并安装 AAR 与 POM。本机 Gradle 8.7 使用合成 AAR 和实际 POM 验证 Maven 消费及 JNA AAR 依赖。三 ABI 实物和远程 JitPack 待验收。 [本机回执](../../../docs/gates/evidence/f6-local-jitpack-stage-20261204/receipt.json)
- [ ] 7.10 G3 闸口（第 10 周）：Kotlin、Swift、Dart 三套绑定可生成并单测通过，wasm host 与三个 console 构建可加载；验证 G3 检查表 f6 项勾选并附 CI 链接
  - 决定（2026-11-02）：过渡期 ffi / wasm 绑定默认含 `im`；第 4 组 MpSdk 门面完成后默认改为不含 IM，在本闸口前完成，并按不含 IM 的构建对照 `sdk-fork-plan.md` §6 体积预算。

## 8. animation 迁移（第 8–9 周，C1）

- [x] 8.1 `animation/*` 门控到 feature `animation`，`rlottie_backend.rs` 只在内部 `animation-rlottie` 下编译；验证 `cargo check --features animation` 通过且产物无 rlottie 符号
  - 默认动画、无默认 feature 和内部 `animation-rlottie` 均通过编译。公开动画测试产物的播放器符号可见，无 rlottie 命中。 [验收记录](../../../docs/bugfix/BugFix-20261129-animation-clock-and-cache.md)
- [x] 8.2 迁移上游动画单测（`animation/{backend,cache,source,manager,player}.rs` 内 `#[cfg(test)]`）；验证 `cargo test -p mp-sdk-core --features animation` 全绿
  - 五个模块的动画单测通过，共 14 项。SDK 完整套件通过 391 项，51 项沿用原有忽略配置。回归覆盖长间隔时钟、循环边界和有播放引用时的缓存清理。 [验收记录](../../../docs/bugfix/BugFix-20261129-animation-clock-and-cache.md)
- [ ] 8.3 UDL `@feature(animation)` 只导出 Lottie / APNG 接口，挂到 `MediaClient.animation()`；验证关闭 animation 时生成代码无 `AnimationManager`
  - Kotlin 生成结果已验证随 feature 开关出现和移除 `AnimationManager`。APNG 与媒体入口继续跟踪。

## 9. IM 客户端运行态（第 9–13 周，C1）

- [x] 9.1 按 design D8 组织 `im/` 模块并迁移上游 IM 测试（`messaging_client_property_tests`、`message_callback_property_tests`、`connection_*_property_tests`、`cross_device_sync_property_tests`）；验证 `cargo test -p mp-sdk-core --features im` 全绿
  - D8 的消息客户端、协议适配、传输、对话、账号与群组会话及应用会话已迁入 `im/`，保留既有导入路径。五套迁入的属性测试使用新模块路径，连接状态属性在隔离的 TCP 和 WebSocket 夹具恢复执行。
  - 传输重试属性已恢复。虚拟时钟验证指数退避与最大尝试次数，回环 WebSocket 验证 503 后按预算重试及恢复收发。Chrome 验证停滞握手按单次超时关闭后重试。
  - 消息交付连续性属性恢复。回环 Wire2 夹具提交消息后断开且丢失回执，验证 SQLite 重开时用同一信封重试，收件方通过独立授权连接读取无重复的完整有序历史。
  - 连接韧性属性恢复。回环验证首选 WebSocket 耗尽预算、按配置回退 TCP、同一管理器再次连接及远端关闭后的状态。Wire2 重连期间拒绝多次升级，恢复后继续验证原发送 ID 和 FIFO 交付。
  - 平台传输选择属性恢复。原生通用传输经 TCP 回环实际收发，Wire2 从默认配置使用 WebSocket 认证和交付，升级收到 503 时返回原网络错误。Chrome 验证浏览器平台仅开放 WebSocket 载体。
  - 身份认证属性恢复。真实 Noise 首连校验拒绝凭据时的公开状态与会话查询，同设备有效凭据取得账号及设备引用，续期拒绝保留当前会话，续期确认更新恢复令牌。
  - 设备管理属性恢复。回环 Wire2 验证同一设备重建连接的设备号一致、更换密钥时设备号变化、显式关闭后协议和传输层同步显示断开。
  - API 可用性属性恢复。两个回环 Wire2 客户端分别认证，建立真实的同步基线。属性覆盖发送回执、收件方实时回调、SQLite 持久化、历史页的内容和顺序，以及关闭后的历史授权失效。
  - `cargo test --locked -p mp-sdk-core --features im` 共 1,316 项通过。迁移的五个测试目标共 35 项通过，全部执行。真实 PG17 网关的消息发送与同步合同 19 项通过，包含 Chrome Web SDK。
- [x] 9.2 实现 `ImCredentialProvider`：设备会话调用 `oauth.im.credentials`，过期前 120s 续期；验证本机 F5 契约测试拿到含 `im_user_id`、`server_static_key` 的凭据。依赖：f5 任务 3.4
  - 2026-11-28 Rust SDK 已通过实际 HTTP 调用 Auth。Device 与 Bearer 配对路径复用共享设备签名契约，回执提供固定服务端公钥、协议身份和提前 120 秒的续期时间。两个 CLI 种子账号分别通过真实 PG17 OAuth 和 Wire2 认证，并在同一连接上使用 SDK 再次取得的凭据成功重认证。WASM IM 构建通过。后台自动续期、宿主运行态接入及预发验收继续跟踪。
  - 2026-11-28 SDK 接收运行时自动在 120 秒续期窗口换取凭据。两个真实种子账号用 121 秒 TTL 验证定时触发、同连接确认与断开终止，Bearer 账号额外验证签名器短暂失败后退避重试。宿主 `AppSession.im()` 装配和 staging 验收继续跟踪。
  - 2026-11-28 Rust 宿主入口 `ImCredentialProvider::connect` 直接走 Auth → WSS → Noise XK → 自动续期。受限 PG17、实际 OAuth 与可信本地证书的 WSS 夹具验证 Bearer 账号首连、信封 v2 与同通道续期。预发和统一宿主 API 继续跟踪。
  - 2026-11-28 UniFFI `ImClient.fromPlatform` 接入上述运行时。实际 WSS 夹具验证原生入口首次调用宿主签名，并在自动续期时再次调用。Kotlin 与 Swift 生成产物均包含构造器和签名接口。
  - Rust `AppSession.im()` 已接入当前设备和应用的真实 OAuth 凭据。受限 PG17 与 WSS 合同覆盖 v2 首连、同票据复用、替换 `mpat_` 后的同通道重认证、其他客户端拒绝及解绑关连接。预发和各宿主绑定入口继续验收。
  - Web `MessagingClient.configureProtocolRuntimeFromPlatform` 已接入异步 Ed25519 签名、平台 Auth、WSS 与后台续期。生成的 WASM 在 Chrome 通过同源真实 Auth 与受限 PG17 网关验证首连、续期、推送登记和断开取消。网关的恢复快照核对新凭据的有效期。F5 预发合同仍待验收。
  - F5 G3 脚本使用生产 SDK 接口复验两个种子设备的凭据、公钥固定及 Wire2 认证。受限 PG17 与本地 Auth/WSS 通过首连收发，预发待同脚本运行并留存回执。
  - 2026-12-02 复验四种凭据入口，并核对本机 Docker G3 的真实 Wire2 认证与收发回执。提前续期由 9.3 的长连合同验证。 [凭据回执](../../../docs/gates/evidence/f6-local-wire2-credentials-catchup/receipt.json)
- [x] 9.3 wire2 连接：Noise_XK 握手、`ClientAuth`、连接内重认证与 resume；验证 20 分钟长连测试中 `connection` 轴保持 `Online`。依赖：f5 任务 6.2
  - 2026-11-28 SDK 接收循环处理 `wire.Authenticate` 控制响应，并等待对应身份和到期时间的 `SESSION`。PG17 和实际网关验证两个种子账号经 SDK 刷新后仍持有同一 Noise 会话；无效令牌被拒绝后正常刷新成功。协议测试覆盖并发刷新、等待 `SESSION` 和更新恢复令牌。20 分钟长连与自动续期验收继续跟踪。
  - 2026-11-28 本地真实 OAuth、PG17 与 Wire2 长连用例耗时 1,202.98 秒并通过。900 秒凭据自动续期一次，其间每 5 秒检查会话对象、认证状态与心跳。
  - 应用会话的 `readiness().connection` 已通过实际 WSS 首连验证为 `Online`。宿主事件桥、消息追平及以应用会话为入口的预发长连继续跟踪。
  - Wire2 客户端处理服务端排空、底层读取失败及显式协议重连时，在释放旧通道前保存 PUSH 接收位置。真实 Noise 记录测试确认 32 个 PUSH 后重连在 msg3 使用位置 32 并接受轮换的恢复令牌。
  - `AppSession` 本地 OAuth、PG17 与 WSS 合同完整观察 1,200 秒，240 次检查和就绪事件均保持 `Online/CaughtUp`。900 秒 IM 凭据在同一 Noise 通道续期一次，小程序访问令牌按期轮换，解绑关闭连接。短周期版本已加入 IM PostgreSQL CI。
  - 同一票据在 WSS 断链后可重新取得 `AppSession.im()`。本地真实网关验收确认 PG17 恢复令牌被兑换、新 Noise 通道保留相同账号和设备，恢复会话仅剩 70 秒时立即进入续期，随后报告 `Online/CaughtUp`。F5 6.2 预发回执继续跟踪。
  - 2026-12-02 核对通过的 1,200 秒应用长连和恢复合同，并核对 F5 6.2 在本机 Docker 网关成功完成 Wire2 认证与收发。 [长连及恢复记录](../../../docs/handoff/TASK-SNAPSHOT-2026-11-28-f6-sdk-foundation.md#2026-11-28--应用公开-im-就绪态长连) · [Docker G3 回执](../../../docs/gates/evidence/f5-local-docker-20261201/receipt.json)
- [x] 9.4 `ImClient.send` 持久发件箱 `imq::v1::{app_id}` 与 `client_message_id` 复用；验证断网发送 3 条恢复后各送达一次
  - 原生 Rust 应用会话支持在线发送和 SQLite 发件箱。本地 WSS 合同覆盖断线入队三条、重连后的持久回执、收件方按顺序收到一次及 UUIDv7 重复提交。
  - WASM 应用会话和 Web `MessagingClient` 接入 IndexedDB 发件箱。Chrome 与正式 Wire2 网关、PG17 验证断线入队三条、整页刷新后恢复、每条只提交一次、重复回执及账号隔离。
  - 原生宿主 `ImClient.send` 已接入同一 SQLite 发件箱。Swift、Kotlin 生成异步接口，Dart 通过 C ABI 回调调用。Rust 平台凭据 WSS 合同和实际 Dart 客户端均经过断线入队、销毁句柄、重建并重放三条，PG17 校验每条只出现一次及重复回执。正式宿主联调由 12.1 跟踪。
- [x] 9.5 `pts` 缺口检测与差量补齐、`im` / `connection` 就绪轴与事件；验证本机 F5 网关离线 5 条重连补齐用例通过
  - 原生 Rust SDK 的本地 WSS 和 PG17 合同验证首轮差量提交后报告 `CaughtUp`、在线收发事件及同票据重连后补齐 5 条离线消息。校验在历史接口调用前读取 SQLite 中提交的 PTS 和消息记录。预发和宿主就绪事件桥继续验收。
  - 本地 WSS 用例改由应用事件订阅确认连接、断开及重连状态。收件方在收到 `CaughtUp` 事件后核对 SQLite 已写入 5 条离线消息，另一账号仍在线。预发验收和宿主桥接继续跟踪。
  - Wire2 快照提交使用同一认证连接已收到的 PTS 和 SEQ。真实 WebSocket 测试让 WAKEUP 持有首屏同步，同时在快照响应前排入 PUSH，验证首个会话事件即包含最新消息、未读数和置顶。
  - 本地端到端合同切断收件端实际 WSS，发件端留在线上发送五条消息。收件端用同一票据完成 Wire2 恢复并收到 `CaughtUp`，随即从 SQLite 读到五个连续位置，PTS 恰增加五，历史按序且每条只出现一次。预发合同与宿主事件桥继续跟踪。
  - Rust `MPUpdate.watch` 和 `bridge_subscribe` 已从同一真实断链夹具收到在线、断线、追平和结束事件。平台绑定与预发验收继续跟踪。
  - 原生绑定可分页读取 PLAIN 历史。实际断链后仍能读取已覆盖的 SQLite 范围。恢复后核对五条顺序消息与 PTS 增量，退出使活跃和暂停句柄同时失效。F5 预发仍待验收。 [历史读取合同](../../../docs/bugfix/BugFix-20261129-native-im-history.md)
  - 原生 `AppSession.subscribeImMessages` 跨同一票据重连。双宿主在本地 Auth、PG17 与 WSS 核对在线通知和五条离线消息的顺序回调，取消或退出会结束订阅。 [原生订阅合同](../../../docs/bugfix/BugFix-20261129-native-im-message-subscription.md)
  - 两个生成绑定的 Swift 进程通过本地实库合同。网关切断收件端 TCP，Swift 经 `MPUpdate.watch` 观察离线。原订阅在重连后按序收到五条私聊，历史页的位置一致。 [Swift 合同](../../../docs/detailed-design/sdk/bindings.md#swift-私聊实库合同)
  - API 34 Android 模拟器内两个生成绑定实例通过同一合同。已核对离线状态、五条回调的顺序与历史位置。预发仍待验收。 [Android 合同](../../../docs/detailed-design/sdk/bindings.md#android-私聊实库合同)
  - 2026-12-02 Chrome 生成绑定通过本机 Auth、PostgreSQL 和 Wire2 合同。同一启动票据重连后按序收到位置 3–7，历史页按 7–3 返回。关闭 IM 的 Web 宿主通过编译检查。 [Web 合同](../../../docs/gates/evidence/f7-local-web-bound-im-ba09feea/receipt.json)
  - 2026-12-02 原生就绪、断链恢复与 SQLite 入库合同复验通过。真实 WSS 在线互发两条，同票据重连补齐五条，PTS 增量五。本机 Docker G4 记录相同数量及消息位置。 [恢复回执](../../../docs/gates/evidence/f6-local-wire2-credentials-catchup/receipt.json)

- [x] 9.6 `encryption=e2ee` 返回 9012；验证单测通过
  - Rust `AppSession::im_with_encryption` 对 `E2ee` 返回 9012。真实 WSS 合同覆盖首次连接前、已有 PLAIN 会话时的拒绝，以及显式 `Plain` 与原 `im()` 的同票据复用。发送阶段仍拒绝 sealed 批次。
  - Dart `ImClient.fromPlatform` 支持显式选择。`e2ee` 在加载原生库和请求签名前返回 9012。实际 Dart 与 PG17/WSS 合同验证 `plain` 首次认证、续期、推送登记和退出解绑。
  - UniFFI 的异步 `fromPlatformWithEncryption` 和浏览器 `configureProtocolRuntimeWithEncryption` 复用核心门禁。生成的 Kotlin 和 Swift 绑定在本机调用实际库得到结构化 9012。生成的 Web 绑定在 Chrome 验证在线拒绝 E2EE 后可继续登记和注销令牌。PG17 与 WSS 验证原生显式 PLAIN 建连及重连发送。
- [x] 9.7 `ImClient.register_push_token(provider, token)` 与 `on_host_logout` 注销，Kotlin / Swift / Dart 暴露该接口；验证登记后服务端设备 token 存在、登出后删除。依赖：f5 任务 5.4
  - Rust `SdkApi` 已实现标准推送通道登记、按当前 Wire2 身份和端点版本解绑，覆盖受限 PostgreSQL 的单账号换绑与登出回归。Swift、Kotlin 和 Dart 已导出 `ImClient` 的设备令牌登记与宿主退出方法。原生 `ImClient` 和实际 Dart FFI 在受限 PostgreSQL 与 Wire2 验证单账号登记、换绑及退出后解绑。宿主多账号、平台 `AppSession.im()` 和公开 RPC 继续按本项验收。
  - 原生两个账号与 Dart 搭配原生账号均完成顺序登记、换绑和逐账号退出。退出时按服务端当前设备状态解绑，即使本账号缺少登记记录。继续验证并发登记与退出，接入平台 `AppSession.im()` 和公开 RPC。
  - 已覆盖旧授权快照先读、退出后落库的并发顺序。宿主解绑与授权撤销之间的收敛、平台 `AppSession.im()` 和公开 RPC 继续跟踪。
  - Wire2 增加授权撤销后的当前设备清理，覆盖另一个账号在宿主解绑与授权撤销之间换绑。接口继续使用现有退出协议。进程中断恢复、平台 `AppSession.im()` 和公开 RPC 继续跟踪。
  - 退出授权已提交时，服务端派发器可从持久化意图恢复当前设备的解绑，并保留已重新登录账号的端点。登记侧中断恢复、平台 `AppSession.im()` 和公开 RPC 继续跟踪。
  - 登记后中断恢复在平台支持的两种数据库均通过。F5 设备令牌原生 SDK 门禁通过。平台 `AppSession.im()`、WASM 运行时和公开 RPC 继续跟踪。
  - Web `MessagingClient` 已导出登记和退出方法，并通过真实 Chrome 与 Wire2 v2 的双账号合同。平台 `AppSession.im()` 和公开 RPC 继续验收。
  - 2026-11-27 正式 Wire2 网关已接入两个设备令牌 RPC，原生 SDK、Dart FFI 与 Chrome WASM 已复验。平台 `AppSession.im()` 继续按本项验收。
  - 平台 `AppSession.im()` 获取和续期的 Wire2 授权可调用正式设备令牌 RPC。本地真实 WSS 验证 OAuth 续期后登记、按当前设备注销及受限 PG17 行归属。平台 ScyllaDB 运行时验收继续跟踪。
  - Rust 平台 `AppImSession::register_push_token` 和 `MpSdk::on_host_logout` 已接入。真实 WSS 验证通知令牌登记、应用连接先断开再退出、限定设备解绑、隔离另一个宿主账号及远端不可达时本地退出。平台 ScyllaDB 和预发仍需验收。
  - UniFFI `ImClient.fromPlatform` 的在线平台退出已在真实 WSS 验证。原生宿主登记后调用 `on_host_logout`，端点行被解绑且旧句柄不再接受登记。Dart 可通过异步 `ImClient.fromPlatform` 使用宿主签名端口。实际 Dart 与真实 WSS 验证签名失败后重新连接、首次及续期签名、FCM 登记、宿主退出和端点解绑。移动设备宿主、平台 ScyllaDB 和预发继续验收。
  - 平台网关的端点登记 outbox 使用当前平台设备绑定进行核对。真实 WSS 覆盖活跃端点通过后台确认，以及已撤销宿主的待处理端点清理。平台 ScyllaDB 仍待运行时验收。
  - 平台 Wire2 网关选择 ScyllaDB 仓储时，可从现有 `DATABASE_URL` 打开 PostgreSQL 授权池，并复用该池完成宿主推送凭据、审计和数据库探针。生产启动选择通过真实 PG17 合同，ScyllaDB 端点的双库运行时仍待验收。
  - 修复本地 `scylla-init` 挂载路径及空迁移目录的错误退出。Compose 配置与脚本合同通过，实际双库运行待复验。 [修复记录](../../../docs/bugfix/BugFix-20261128-scylla-compose-migrations.md)
  - Kotlin、Swift 和 Web 宿主的绑定 `AppSession` 提供 `registerPushToken`。生成的 Swift 和 Kotlin JVM 调用样例通过编译。Chrome 经本地 Auth、PG17 和 WSS 验证登记后产生 1 条端点归属，退出后归属清除，旧会话再次登记返回 9010。平台 ScyllaDB 与真机送达待验收。
  - Kotlin 与 Swift 的 `AppSession.im()` 可通过共享 IM 会话登记推送令牌。原生绑定在真实本地 WSS、Auth 和 PG17 验证端点登记与宿主退出清理。 [原生宿主合同](../../../docs/bugfix/BugFix-20261129-native-bound-im-client.md)
  - 新增 PostgreSQL 与 ScyllaDB 端点仓储共用的真实 WSS 合同，覆盖两宿主、换绑幂等、断线退出和隔离清理。Scylla 运行时仍待真实服务验收。 [双库合同](../../../docs/bugfix/BugFix-20261129-platform-push-lifecycle.md)
  - 2026-12-02 双库合同在本机 PostgreSQL 17.12 和隔离 ScyllaDB 5.4.9 通过。两种仓储均确认两个宿主登记、换绑只保留新端点、重复提交沿用版本、断线退出删除当前设备端点。Swift 与 Kotlin 绑定调用通过编译，Dart 经真实 WSS 验证登记、续期及退出后拒绝旧句柄。三通道通知送达按 F5 8.2 和 F6 12.2 验收。 [本机回执](../../../docs/gates/evidence/f6-local-push-6185a3a8/receipt.json)

## 10. P2P 客户端运行态（第 10–13 周，C1）

- [x] 10.1 平台 P2P 传输只在 native 目标编译，wasm 下 `P2pClient` 返回 9012
  - `tree/p2p-carrier` 矩阵断言确认 Iroh 仅出现在 native 依赖图。`p2p_feature_gate_test` 两项通过。实际 Chrome 验证启用 `p2p-iroh` 后，有 P2P 票据的 `AppSession.p2p()` 和 `MPP2P.discover` 均返回 9012。Web 旧版邮箱兼容接口继续使用原有事件循环。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-wasm-mailbox-affinity.md)
- [x] 10.2 设备证书获取与续签，`peerRegister` 附证书与经 `SecureStorage` 签名的 `endpoint_sig`；验证本机 F5 网关注册成功、篡改签名被拒。依赖：f3 任务 10.1、10.2（设备证书）；f5 任务 7.2
  - 原生 `AppSession::register_p2p_endpoint` 要求票据批准 P2P，使用当前 IM 通道、平台设备证书及登记的签名端口。再次登记会签发并登记新证书。真实本地 Auth、PG17 与 WSS 合同验证成功登记、篡改拒绝和策略停用。预发回执待验收。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-certified-peer-registration.md)
  - 2026-12-02 隔离 PostgreSQL 17.12、真实 Auth 与 Wire2 WSS 复验通过。篡改签名被拒且保留旧端点，重登写入新证书，对端只发现续签后的端点。关闭租户 P2P 后普通 IM 保持在线。 [证书登记回执](../../../docs/gates/evidence/f6-local-certified-p2p/receipt.json)
- [x] 10.3 iroh 连接 ALPN `mp-p2p/1` 首帧证书交换与校验（签名、有效期、同租户同宿主、挑战签名）；验证跨宿主与重放证书两用例被拒
  - 原生证书传输在首个双向流核对平台证书与双向持钥证明。真实 Iroh 回环验证 1 KiB 载荷、跨宿主拒绝、端点 ID 与票据一致性及上一连接的证明重放拒绝。应用客户端装配继续由 10.4 跟踪。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-iroh-device-handshake.md)
- [x] 10.4 `discover`、`connect`、`send`（`delivery=sent|queued`）、`onPeer` 接口与 UDL `@feature(p2p)` 导出；验证两进程本地直连收发用例通过
  - 原生绑定应用使用已配置 Auth origin 的 JWKS 生成直连身份。真实本地 Auth、PG17 与 WSS 验证当前设备可生成身份，JWKS 缺少签发公钥或租户停用 P2P 时拒绝。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-p2p-issuer-identity.md)
  - 原生 `P2pClient::discover` 接入实际 WSS 在线目录。两实例验证在线登记与续期同步、排除当前设备、启动能力与租户权限拒绝，以及解绑后句柄失效。
  - 原生 `P2pClient::listen` 在所属 SDK 执行器上启动认证 Iroh，并用同一设备证书登记端点。独立进程经实际 Auth、PG17 和 WSS 验证并发复用、目录发现及解绑失效。
  - 原生 `P2pClient::connect` 核对在线登记后打开认证连接，`P2pConnection::send` 接受加密字节并等待传输回执，`receive` 返回证书认证的发送者标识。两独立进程经实际 Auth、PG17、WSS 和 Iroh 验证 1 KiB 载荷及同一 trace ID。 [回归记录](../../../docs/bugfix/BugFix-20261129-sdk-p2p-stream-receipt.md)
  - 原生 `P2pClient::on_peer` 监听在线目录变更。双进程合同验证已登记设备的 Found、目录项到期后的 Lost，以及解绑结束等待。宿主 UDL 导出继续跟踪。
  - UniFFI 在 `@feature(p2p)` 导出平台客户端。Kotlin JVM 调用样例编译通过，生成的 Swift 绑定链接实际原生库，在两个独立进程中完成认证直连、1 KiB 收发、Found/Lost 及离线邮箱的确认前重拉。
- [x] 10.5 邮箱回退与同步（未确认重拉）；验证对端离线写入、上线同步 `received=1` 用例通过。依赖：f5 任务 7.6
  - `P2pConnection::send` 在已认证直连失联后复用原密文和 trace ID 写入目标设备邮箱。接收设备重启并重新绑定后通过 `mailbox_sync` 读取，处理后显式确认。实际 Auth、PG17、WSS 和 Iroh 验证 `queued=1 received=1 replayed=1`、发送端隔离、重复确认和确认后的空邮箱。
- [x] 10.6 迁移上游 SDK P2P 测试（`p2p_*_tests`，排除 `p2p_e2ee_tests`）；验证 `cargo test -p mp-sdk-core --features p2p,p2p-iroh` 全绿
  - 原生 P2P 专项 97 项通过。完整 `p2p,p2p-iroh` SDK 运行 66 个测试目标，1,511 项通过、69 项跳过、0 失败。双进程平台夹具单独运行并通过。预留 E2EE 功能未启用。

## 11. 体积与性能基线（第 12–14 周，C1）

- [ ] 11.1 按 `sdk-fork-plan.md` §6 测量并生成 `sdk/size-report.json`，CI 对预算超出 10% 失败、feature 增量偏离估值 20% 阻断（SC-06）；验证报告生成且全部产物在预算内
- [ ] 11.2 Android / iOS 示例采集主线程阻塞与 SDK 冷启动耗时，写 `sdk/perf-baseline.json`（SC-05、`E-PERF`）；验证主线程无 >16 ms SDK 阻塞且基线文件入库
- [ ] 11.3 迁移上游综合测试套件 `agent-code-platform/sdk/tests/comprehensive` 为 `sdk/tests/comprehensive`，删除 UakWeb 专用用例并改用 mp 服务端夹具（F 退出标准第 2 条 SDK 部分）；验证：`cargo test -p comprehensive-tests` 全绿，删除的用例逐条记录理由

## 12. 与 f5 联调与 G4 闸口（第 11–14 周，C1 + BE3）

- [ ] 12.1 IM 端到端：两个宿主 demo 用户经 `AppSession.im()` 换凭据、互发消息、断线补齐；验证联调记录与 f5 侧日志一致。依赖：f5 任务 8.1；f7 任务 3.2–3.5、11.1（demo 宿主）
  - 两名正式种子账号已通过原生 Rust、实际 Auth、受限 PG17 与本地 WSS 完成互发和离线补齐。启动与设备登记使用测试夹具。宿主 demo 和预发 F5 侧联调仍由本项验收。
  - Swift 与 Kotlin 生成异步 `AppSession.im()`。两个原生绑定实例经本地 Auth、PG17 和 WSS 获得会话，验证双向发送回执、断线入队、同绑定重开后的重放和幂等。 [原生宿主合同](../../../docs/bugfix/BugFix-20261129-native-bound-im-client.md)
  - Swift 与 Kotlin 的 `ImClient.history` 已接入。同一双宿主合同通过原生接口读取重连前的五条离线私聊，以及暂停连接后已覆盖的同一页。移动宿主演示与预发仍待联调。 [历史读取合同](../../../docs/bugfix/BugFix-20261129-native-im-history.md)
  - Swift 与 Kotlin 的原生消息订阅已生成并通过调用样例编译。双宿主合同以同一订阅读取在线以及重连补齐的消息。 [原生订阅合同](../../../docs/bugfix/BugFix-20261129-native-im-message-subscription.md)
  - macOS 运行两个静态链接生成 SDK 的 Swift 宿主，分别签名换凭据后双向发送。真实 TCP 断链再重连，核对五条回调、五条历史和退出后拒绝旧读取。iOS、Android 真机与预发依旧按本项验收。 [Swift 合同](../../../docs/detailed-design/sdk/bindings.md#swift-私聊实库合同)
  - Kotlin/JVM 两个独立进程通过生成绑定和本机原生库运行同一合同。JNA 设备签名、双向收发、真实 TCP 断链后五条回调和历史页均已核验，退出拒绝旧句柄。Android 设备和预发仍待验收。 [Kotlin 合同](../../../docs/detailed-design/sdk/bindings.md#kotlin-jvm-私聊实库合同)
  - API 34 Android 模拟器内的两个独立 SDK 实例使用生成 Kotlin 绑定。Auth 验证设备签名并签发 Wire2 凭据。本地 WSS 核验双向收发、断线重连、五条离线私聊回补和退出拒绝旧句柄。真机宿主演示及预发仍待验收。 [Android 合同](../../../docs/detailed-design/sdk/bindings.md#android-私聊实库合同)
  - 2026-12-03 移除旧集成客户端构造入口后，两个新生成的 Swift 宿主进程通过本机 Auth、Wire2 WSS 和隔离 PG17.12 复验。在线双向发送两条，重连后补齐五条并核对历史，退出后拒绝旧句柄。 [回归回执](../../../docs/gates/evidence/f6-local-native-platform-client/receipt.json)
- [ ] 12.2 推送端到端：三端 demo 登记推送 token，离线收到通知并点击后补齐消息；验证真机记录入库。依赖：f5 任务 8.2
- [ ] 12.3 P2P 端到端：两台原生设备证书认证直连收发、离线走邮箱；验证联调记录入库。依赖：f5 任务 8.3
  - 2026-12-01 本机两个独立 SDK 进程在平台真实凭据、WSS 与 PG17 上复验认证直连、离线邮箱接收及确认前重拉。另通过真实回环 Iroh Relay 的 relay-only 证书握手和 1 KiB 消息回归。正式双设备记录待验收。 [本地联调与采集](../../../docs/gates/G4-f2.md#f5-任务-83-本机-iroh-中继验证)
- [ ] 12.4 G4 闸口：SDK 零 `block_on`、体积在预算内、IM / P2P 客户端端到端完成（F 退出标准第 8 条及第 7 条客户端部分）；验证 G4 检查表 f6 项全部勾选并附 CI 与联调证据链接。依赖：任务 3.8、11.1、11.3、12.1–12.3
