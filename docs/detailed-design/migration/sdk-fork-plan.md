# SDK 分叉计划：`uakweb-sdk-core` → `mp-sdk-core`

> 来源：`agent-code-platform/crates/uakweb-sdk-core`（以下简称 core）、`sdk/bindings-{ffi,wasm}`、`sdk/platforms/*`、`sdk/scripts/*`、`frontend/packages/{sdk,api-client}`。目标布局见架构 R 节 `sdk/`。
> 处置：**keep** 原样；**gate** 移到 feature 后（括号内为 feature 名，对应 `ids-time-config.md` §4）；**modify**；**delete**。
> 决定：mp-sdk-core 仍依赖 `mp-im-protocol`（`crates/im-protocol` 的复制品），但只在 `im` feature 下；非 IM 构建不得链接 `mp-im-protocol`。这是本次分叉最大的工作量（当前 `platform_adapter.rs`、`sdk_api.rs`、`storage_legacy.rs`、`im_protocol_adapter.rs` 等有约 140 处 `im_protocol` 引用）。

## 1. feature 目标

```toml
[features]
default = ["file", "media", "store", "updates", "request", "native-tls"]
file = []            # 文件上传 / 下载 / 分片 / 断点续传
media = ["file"]     # 媒体任务：系统编解码（D14）
ffmpeg-linked = ["media"]
store = []           # 离线 KV（app_kv + storage 后端）
updates = []         # 小程序包 / 清单更新：注意与 IM updates 区分，见 §2 注
request = []         # 受信请求（mp.request 走 OAuth 域名白名单）
management-dev = []; management-tenant = []; management-ops = []   # 控制台管理面（W 节，R20），每个 wasm 产物只开一个
management = ["management-dev", "management-tenant", "management-ops"]   # 仅 CI 全量编译用
im = ["dep:mp-im-protocol"]      # 客服 / 通知会话（D9）
im-group = ["im"]
p2p = ["im"]; p2p-iroh = ["p2p", "dep:iroh"]
animation = []
e2ee = ["im"]        # 占位：上游已删除，P7 取回或 MLS 重写（D15）
client-storage-redb / client-storage-sqlite / client-storage-sqlite-wasm / client-storage-indexeddb   # [搬]，仅 im 下 im-protocol 存储；非 im 下映射到 storage/ 自有实现
sqlite / bundled-sqlite / indexeddb / js / native-tls / rustls-tls   # [搬]
```

## 2. core 逐模块处置（`src/`）

| 模块 | 行数 | im_protocol 引用 | 处置 | 说明 |
|---|---|---|---|---|
| `api_client.rs` | 751 | 0 | keep → `management` 基座 | `HttpClient` trait、`ApiClient`；按 W 节删同步 ureq 路径，Native 只留异步 |
| `auth.rs` | 915 | 0 | modify | `AuthManager / AuthToken / Credentials / SessionInfo` 保留；新增设备登记与会话（`dist.device.register`、`oauth.device.challenge`、`oauth.device.session` → `mpdv_`）、`oauth.authorize` PKCE S256（verifier 60s 副本 D13）、SDK 自用 token（`client_id=<app_id>.sdk` + `oauth.token.device`），见 `sdk/mp-sdk-core.md` §8、§14 |
| `crypto.rs` | 445 | 0 | keep | HMAC、AES-GCM、PKCE 用 SHA-256 |
| `cache.rs`、`lock.rs`、`time.rs`、`utils.rs`、`traits.rs`、`callbacks.rs` | — | 0 | keep | `callbacks.rs` 的 `MessageCallback` gate(im) |
| `config.rs` | 697 | 0 | modify | 去 wire2 / P2P 配置字段，改为 `MpConfig`：`base_url`、`host_key`、`host_secret`（派生 sign_key 后清零）、`auth_issuer`、`store_limit_bytes`（`sdk/mp-sdk-core.md` §5） |
| `error.rs`、`errors.rs` | 432 / 534 | 0 | modify | 合并为 `error.rs`；`SdkError::Api{code, error_key, details, request_id, retryable}` 按 `error-codes.md` 生成；重试类别 R0–R4 |
| `data_models.rs` | 178 | 0 | keep | |
| `app_kv.rs` | 208 | 0 | gate(store) | |
| `storage/{traits,backend,config,factory,memory_impl,indexeddb_impl,redb_impl,rusqlite_impl,sqlite_wasm_impl,unified_manager}.rs` | — | 0 | gate(store) | 平台选择不变 |
| `storage_manager.rs`、`storage_manager/js_safe.rs` | 2754 | 7 | modify | 拆为 `storage_manager.rs`（通用）+ `storage_manager_im.rs`（gate im） |
| `storage_layout.rs`、`storage_legacy.rs` | 426 / 1821 | 3 / 12 | gate(im) | IM 本地库结构；`storage_legacy` P7 评估删除 |
| `migrations/v001–v004.sql` | — | — | gate(im) | IM 本地库迁移；store 用 storage/ 自带 schema |
| `file.rs` + `file/*`（14 文件） | 3921 | 5 | gate(file)，modify | 去掉 5 处 `im_protocol` 文件协议调用，改走 HTTP `open.files.presign/complete`（`file_transfer.rs` 已有 HTTP 分片路径） |
| `file_client.rs`、`file_client_enhanced.rs`、`file_manager.rs`、`file_models.rs`、`file_resource_task.rs`、`file_transfer.rs` | ~7600 | 0 | gate(file) | |
| `file_protocol_client.rs` | 440 | 4 | gate(im) | 基于 IM 协议的文件 RPC |
| `media/{mod,types,composition,ffmpeg}.rs` | — | 0 | gate(media)；`ffmpeg.rs` gate(ffmpeg-linked) | 平台编解码通过 `PlatformMediaProcessor` 回调（platforms 实现） |
| `animation/*`（8 文件） | — | 0 | gate(animation) | `rlottie_backend.rs` 已随上游 feature 删除，保持 |
| `updates/{mod,backend,channel_poller,config,factory,hole_manager,migration}.rs`、`update_state.rs`、`sync_manager.rs` | — | 5 | gate(im) | **这是 IM 增量更新（pts/seq），不是小程序更新**；改名 `im_updates`。小程序清单 / 包更新由新模块 `mini_updates/`（feature `updates`，[新]：清单签名请求、版本比较、包下载 sha256 校验）实现 |
| `transport/{mod,ws,ws_native,tcp}.rs`、`transport_manager.rs`、`secure_connection.rs` | — | 0 | gate(im) | WSS / TCP 长连接；management 与 dist 只用 HTTP |
| `messaging_client.rs`、`im_protocol_adapter.rs`、`integrated_sdk.rs`、`sdk_api.rs` + `sdk_api/`、`dialog_id.rs`、`wire2_config.rs` | 1408 / 868 / 1699 / 6194 / 136 / 262 | 多 | gate(im) | `integrated_sdk.rs` 拆：非 IM 的 `MpSdk` 门面（auth / file / media / store / updates / request）[新]，IM 部分 gate |
| `group_channel_session.rs` + `group_channel_session_impl/*` + `group_channel_session_tests.rs` | — | 0 | gate(im-group) | |
| `conversations.rs`、`p2p/*` | — | 0 | gate(p2p)（已有） | |
| `platform_adapter.rs` | 6502 | 30 | modify | 最大文件：平台检测 / 传输选择保留，IM 存储与协议注入（约 30 处）抽到 `platform_adapter_im.rs` gate(im) |
| `im/session_rpc.rs` | — | — | gate(im) | DC 发现、账号会话与差量同步通过同一异步 RPC 传输提交请求。平台适配器解析 DC 响应，协议传输管理回执与超时。 |
| `bin/`、`src/bin/`、`examples/*_harness`、`sdk-difference-harness` | — | — | remove | 删除上游审计和差量测试的 SDK 构建入口 |
| e2ee | — | — | **缺失** | 上游 `uk-sdk-crypto` 拒绝（UX-60），`src/e2ee` 已删；bindings 用 `crypto_unavailable.rs` 占位。D15：P7 取回或 MLS 重写 |
| `management/` | — | — | [新] gate(management) | `ManagementClient{dev,tenant,ops}`，由 `scripts/gen-sdk.mjs` 从 `docs/contracts/catalog.json` 生成方法与 DTO |
| `request/` | — | — | [新] gate(request) | `mp.request`：校验 `allowed_domains.request`（`3416`），附 `Authorization` 用户 token |
| `dist/` | — | — | [新] gate(updates) | `dist.device.register`、`dist.manifest_token.rotate`、`dist.launch.check`（R27，启动票据 `mplt_`）、`dist.events.batch`；SDK 主动请求用 `X-Host-*` 头签名（sign_key 由 host secret 派生）；dimina 自取清单的 URL 只带 `mt=mpmt_` 令牌（R26），不做逐次签名 |

## 3. bindings 与平台

| 源 | 目标 | 处置 |
|---|---|---|
| `sdk/bindings-ffi/{Cargo.toml,build.rs,uniffi.toml,uniffi-bindgen.rs,generate_*.rs,android-config.toml}` | `sdk/bindings-ffi/` | modify：crate 名 `mp-sdk-ffi`；features 映射 §1；`android = ["bundled-sqlite","rustls-tls"]` 保留 |
| `bindings-ffi/src/{lib,runtime,error,helpers,callbacks,auth,dart_c_abi,udl_filter}.rs`、`api.udl` | 同 | modify：`api.udl` 删 messaging / p2p 段，新增 `MpSdk` 门面（auth、file、media、store、updates、request）；IM 段放 `api_im.udl`，`udl_filter.rs` 按 feature 过滤 |
| `bindings-ffi/src/messaging.rs`、`messaging/*`、`animation.rs` | 同 | gate(im) / gate(animation) |
| `bindings-ffi/src/p2p*.rs` | 同 | gate(p2p) |
| `bindings-ffi/src/plugin_package_crypto.rs` | — | delete（上游已禁用） |
| `bindings-ffi/src/*_property_tests.rs`、`proptest-regressions/` | 同 | keep（messaging 的 gate im） |
| `bindings-ffi/*.db`、`*.sqlite`（`messaging_storage.db` 等提交进仓库的测试库） | — | delete，加 `.gitignore` |
| `sdk/bindings-wasm/{Cargo.toml,package.json,rollup/vite/webpack config,tsconfig.json,scripts/check-bundle-size.js}` | `sdk/bindings-wasm/` | modify：包名 `@mp/sdk-wasm`；新 feature `console-dev = ["management-dev","js"]`、`console-tenant = ["management-tenant","js"]`、`console-ops = ["management-ops","js"]`、`host = ["file","media","store","request","updates","client-storage-indexeddb","js"]`（dimina Web 宿主，`sdk/bindings.md` §5）；`default` 改 `host` |
| `bindings-wasm/src/{lib,auth,config,error,file,storage,utils,callbacks,compat}.rs` | 同 | keep / modify（导出名改 `Mp*`） |
| `bindings-wasm/src/messaging.rs`、`messaging_impl/*`、`p2p.rs`、`animation.rs` | 同 | gate |
| `bindings-wasm/*.db`、`test-e2ee-indexeddb-runtime-probe.html` | — | delete |
| `bindings-wasm/src/management.rs` | — | [新] `#[wasm_bindgen]` 导出生成的 management 方法（`tsify` 类型） |
| `sdk/bindings-dart` | `sdk/bindings-dart` | keep（Flutter 宿主），P5 再验证 |
| `sdk/platforms/android`（gradle 工程、`src/main/kotlin/com/...`、examples） | `sdk/platforms/android` | modify：包名 `co.mp.sdk`（与 `sdk/bindings.md` §2 `uniffi.toml` 一致）；新增 `mp-sdk-dimina` 模块：全部 MP* ext 模块、`registerApi` appId 交叉校验、`startMiniProgram`（`launch.check` + `__mpt` 票据经 `MiniProgram.path`，见 `sdk/ext-bridge-protocol.md` §4）与 `PlatformMediaProcessor`（MediaCodec） |
| `sdk/platforms/ios`（`Package.swift`、`UakWebSDK.podspec`、`Sources/UakWebSDK`、`UakWebSDK.xcframework`） | `sdk/platforms/ios` | modify：重命名 SwiftPM 产品 `MpSdk`、`MpSdkDimina`（与 `sdk/bindings.md` §4 一致）；xcframework 不入库，CI 产出；AVFoundation 媒体实现 |
| `sdk/platforms/flutter`、`desktop/{macos,linux,windows}` | 同 | keep，P5 后验证 |
| Harmony | `sdk/bindings-harmony/` | **缺失**，[新]：C ABI（复用 `dart_c_abi.rs` 的导出风格）→ NAPI 壳 → ArkTS 包装（D10）；目标 `aarch64-unknown-linux-ohos` |
| `sdk/scripts/{build-android,build-ios,build-wasm,build-xcframework,check-wasm-gzip-size,verify-feature-matrix,validate-build,setup-*}.sh` | `sdk/scripts/` | keep，改路径与包名；其余 closure / evidence / threshold 脚本（约 40 个）delete |
| `frontend/packages/sdk`（`wasm-adapter.ts` 363、`services.impl.ts` 7684、`composables.ts` 240、`types.ts`、`services/{auth,admin,http-client,normalize,types,messaging}.ts`） | `sdk/console-sdk`（`@mp/console-sdk`） | modify：保留 `HttpClientService`（401 single-flight `inflightAuthRefreshPromise`、外部 token getter / refresher）、`AuthService`、多实例；`AdminManagementService` 替换为生成的 `management` 包装；删 `AdminBillingService`、`PeerMessagingService`、`messaging.ts`（1427 行，P7 再接 realtime）；composables 增 `useMenus / useAccessCodes / useList / useMutation`；依赖 `@vben/utils` 去掉 |
| `frontend/packages/api-client`（`http-transport.ts`、`transport.ts`、`errors.ts`、`auth-flows.ts`、`auth-types.ts`、`stub-transport.ts`、`scripts/gen-api.mjs`） | 合并入 `@mp/console-sdk/src/transport/` | modify：Cookie + CSRF transport 保留为可选（D18 首版 Bearer）；`gen-api.mjs` 改读 `docs/contracts/catalog.json` → 归入 `scripts/gen-sdk.mjs` |

## 4. 步骤

1. 复制：`crates/uakweb-sdk-core` → `sdk/core`（crate `mp-sdk-core`）；`crates/im-protocol` 已在后端计划中复制为 `crates/mp-im-protocol`，SDK 共用。
2. Cargo：`im-protocol` 依赖改 `optional`，挂 `im`；§1 features 落地；`[target.'cfg(target_arch="wasm32")']` 与 native 依赖块原样保留。
3. 按 §2 逐模块加 `#[cfg(feature = ...)]`，从叶子到根：`file_protocol_client` → `storage_layout/legacy` → `im_updates` → `messaging_client / im_protocol_adapter` → `sdk_api` → `integrated_sdk` → `platform_adapter`（最后拆）。每步 `cargo check --no-default-features` + 默认 feature。
4. 新增 `mini_updates/`、`request/`、`dist/`、`management/`（生成器产出空骨架即可使 P0 编译）。
5. 绑定：ffi / wasm 按 §3 门控与改名；Android / iOS 壳改包名。
6. console-sdk：复制 TS 包，删 IM / billing，接 wasm `console` 构建；vitest 跑 `services.impl.test.ts`（删 messaging 用例）。
7. 品牌清零：`rg -i 'uakweb|vben|agent-base' sdk/` 为空（第三方 license 文件除外）。

## 5. 编译矩阵

```bash
rustup target add aarch64-linux-android aarch64-apple-ios wasm32-unknown-unknown
# core
cargo check -p mp-sdk-core                                                  # 主机，默认
cargo check -p mp-sdk-core --no-default-features --features native-tls     # 最小
cargo check -p mp-sdk-core --features im,im-group,p2p,animation             # IM 全开
cargo check -p mp-sdk-core --target aarch64-linux-android --no-default-features --features file,media,store,updates,request,bundled-sqlite,rustls-tls
cargo check -p mp-sdk-core --target aarch64-apple-ios     --no-default-features --features file,media,store,updates,request,rustls-tls
cargo check -p mp-sdk-core --target wasm32-unknown-unknown --no-default-features --features management-dev,js        # 控制台（tenant / ops 同理各一行）
# dimina Web 宿主：IM 由 feature 开关控制（用户决定 2026-11-02）。正式产物不带 IM（存储用 indexeddb）；带 IM 的构建只在 MVP5 客服会话时显式开启
cargo check -p mp-sdk-core --target wasm32-unknown-unknown --no-default-features --features file,media,store,request,updates,indexeddb,js           # Web 宿主（默认，不含 IM）
cargo check -p mp-sdk-core --target wasm32-unknown-unknown --no-default-features --features file,media,store,request,updates,im,client-storage-indexeddb,js   # Web 宿主 + IM（opt-in）
# bindings
# Android uses the release AAR feature set and the Android TLS backend.
cargo check -p mp-sdk-ffi --target aarch64-linux-android --no-default-features --features android,host,im-group,animation
cargo check -p mp-sdk-ffi --target aarch64-apple-ios
cargo check -p mp-sdk-wasm --target wasm32-unknown-unknown --no-default-features --features console-dev   # console-tenant / console-ops 同理
cargo check -p mp-sdk-wasm --target wasm32-unknown-unknown --no-default-features --features host,js,single-threaded
cargo check -p mp-sdk-wasm --target wasm32-unknown-unknown --no-default-features --features host,js,single-threaded,client-storage-indexeddb
cargo check -p mp-sdk-wasm --target wasm32-unknown-unknown                  # 既有消息客户端兼容构建
# 反向断言：非 im 构建不链接 im-protocol
cargo tree -p mp-sdk-core --target aarch64-linux-android --no-default-features --features file,media,store,updates,request -i mp-im-protocol  # 期望：无输出 / 报错 not found
bash sdk/scripts/verify-feature-matrix.sh
```

## 6. 体积测量

```bash
# Android ARM64 非 IM Release 库，使用 AAR 的 API 21 下限
bash sdk/scripts/measure-android-host-size.sh "$ANDROID_NDK_HOME" /path/to/new-android-size-directory
# iOS 设备版控制组与 SDK 组，输出本机 IPA 增量
CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  bash sdk/scripts/measure-ios-host-ipa.sh /path/to/new-ios-size-directory
# wasm
wasm-pack build sdk/bindings-wasm --release --target web -- --no-default-features --features console-dev
wasm-opt -Oz -o out.wasm pkg/mp_sdk_wasm_bg.wasm && gzip -9 -c out.wasm | wc -c
node sdk/bindings-wasm/scripts/check-bundle-size.js --host /path/to/wasm-bindgen-web-output
```

| 产物 | 预算 | 说明 |
|---|---|---|
| Android `libmp_sdk_ffi.so`（arm64，非 im） | ≤ 6 MB | 含 bundled sqlite |
| iOS 增量（非 im） | ≤ 8 MB | |
| wasm `console-dev` / `console-tenant`（gzip） | ≤ 380 KB | 以 `sdk/console-sdk.md` §9 为准 |
| wasm `console-ops`（gzip） | ≤ 400 KB（P7 加 im 后 ≤ 650 KB） | 同上 |
| wasm `host`（gzip） | ≤ 2 MB | 现有门禁 |

每次 PR 记录到 `sdk/size-report.json`，超出预算 10% CI 失败。

SDK CI 用 `host,js,single-threaded` 构建默认 Web 宿主。对 `wasm-bindgen --target web` 产物运行 `wasm-opt -Oz`，再以 gzip level 9 计量 WASM 二进制及 JS 加载器。两文件须存在且非空，合计不得超过 2 MiB。作业保留 `host-wasm-size` JSON 报告。

`sdk-native-size` 在独立作业中测量 Android API 21 的完整非 IM ARM64 库和 iOS 16 的非 IM 单架构 IPA 增量。`sdk-size` 汇总这两个报告、三个控制台 WASM 以及 Web 宿主，共六项。每项记录预算、实测和阻断上限。实测超过预算的 110% 时作业失败，输入缺失、源码版本不一致或错误的制品配置也会失败。即使门禁失败，作业仍上传本次生成的 `sdk/size-report.json`，供评审查看实测数据和失效原因。 [SDK 工作流](../../../.github/workflows/sdk.yml) [Actions 状态条件](https://docs.github.com/en/actions/reference/workflows-and-actions/expressions#status-check-functions)

Android 体积作业使用相同源码、API 21、NDK、Rust 和链接参数测量五个增量。`animation` 和 `im` 都对照非 IM 宿主，估值分别为 1,000,000 和 2,000,000 字节。`im-group` 以 `im` 制品为基准，估值 600,000 字节。两份库都验证 `AppSession.im()` 导出，群组入口随 `im-group` 启用。`p2p` 对照 `im-group`，估值 800,000 字节。`p2p-iroh` 对照同一 P2P 制品，估值 3,000,000 字节。汇总将剥离符号后的字节差填入 `featureDeltas`。差值在估值上下各 20% 的闭区间内才通过。缺少当前项或其依赖制品的报告，以及构建配置不同，都会使对应比较失败。其他 feature 的增量继续在 F6 11.1 验收。 [估值表](../sdk/mp-sdk-core.md#3-feature-矩阵)

Android 子报告的 `native_compiler_flags_sha256` 记录全局、交叉目标和 ARM64 专用的 C/C++ 编译参数，以及控制参数解析和默认选项的环境变量。两份报告的指纹必须一致才能计算增量。已有报告如果缺少指纹，需重新测量后再用于门禁。

ARM64 Release AAR 和体积脚本共用 `sdk/scripts/android-sqlite.flags`，默认关闭 SDK 自有数据库未使用的 FTS3、FTS5、RTree 和 DBSTAT 扩展。体积对照可以通过显式设置 `LIBSQLITE3_FLAGS=` 使用 SQLite 上游默认值，调用方指定的其他 SQLite 编译选项也会照常传入。报告的 `sqlite_cflags` 记录实际参数。

iOS 本机测量需要完整 Xcode、`aarch64-apple-ios` Rust 目标和当前 Rust 工具链的 `llvm-tools`。两个 IPA 使用同一个 Swift 宿主、iOS 16 最低系统和 ARM64 设备目标。SDK 组使用 `host,native-tls,bundled-sqlite` 及同次构建生成的 Swift 绑定。链接器保留 SDK 的全部公开 Rust FFI 符号。脚本验证签名、设备架构和符号差异，记录压缩包和解压后 Payload 的增量。正式分发尺寸仍由带分发签名的 Xcode App Thinning Size Report 验证。

省略 Cargo 的三个配置变量可按默认 Release 对照。2026-12-06 的本机测量使用 Xcode 27.2。剥离局部符号后，默认 Rust Release 的 IPA 增量约 9.16 MiB。采用上述 Rust 体积配置后为 5.13 MiB。 [两组测量记录](../../../sdk/size-report.json)

Android ARM64 体积对比可在同一工具链及同一 feature 集下使用下列命令。`ndk_bin` 指向 NDK LLVM 工具目录。查看剥离前后的 `.so` 体积和运行时依赖，并用 `llvm-nm -D --defined-only` 核对导出名称。

```bash
CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$ndk_bin/aarch64-linux-android24-clang" \
CC_aarch64_linux_android="$ndk_bin/aarch64-linux-android24-clang" \
AR_aarch64_linux_android="$ndk_bin/llvm-ar" \
CARGO_PROFILE_RELEASE_OPT_LEVEL=z CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
cargo rustc --locked -p mp-sdk-ffi --lib --crate-type cdylib --release \
  --target aarch64-linux-android --no-default-features --features android,host -- \
  -Cllvm-args=-outliner-benefit-threshold=32 \
  -Clink-arg=-Wl,-z,max-page-size=16384 -Clink-arg=-Wl,--icf=safe -Clink-arg=-Wl,-O2
"$ndk_bin/llvm-strip" --strip-all -o "$stripped_library" target/aarch64-linux-android/release/libmp_sdk_ffi.so
wc -c "$stripped_library"
```

2026-12-06 的对照记录包含原构建、仅修改链接参数的构建，以及调整正则依赖后的构建。三份均保留相同的非 IM 宿主 UDL。 [实测数据](../../../sdk/size-report.json)

Android 测量脚本默认使用 SDK AAR 的 API 21 下限，输出剥离后的库、ELF 段、导出名称、UDL 和 JSON 报告。第四个参数接受 `animation`、`im-group`、`p2p` 或 `p2p-iroh`。IM 和 P2P 变体会核对各自的公开入口。所有变体使用相同体积配置。ARM64 构建把 LLVM 重复指令提取的最小收益设为 32 字节，并记录在 `profile_overrides`。对照测量中，减少短函数的异常展开条目让整库缩小 380,592 字节。 [构建与设备回执](../../gates/evidence/f6-android-arm64-outlining-20261206/receipt.json)

第三个参数可指定较高的 API 下限。API 23 起可使用 Android 压缩重定位，脚本按下限选择编码并核对 ELF 标记。报告按实际的 API 下限记录。 [Android NDK 构建系统指南](https://android.googlesource.com/platform/ndk/+/ndk-r28-release/docs/BuildSystemMaintainers.md#relr-and-relocation-packing)

## 7. 验收清单

- [ ] §5 矩阵全部通过；`cargo tree -i mp-im-protocol` 在非 im 目标上为空
- [ ] `cargo test -p mp-sdk-core`（默认）与 `--features im` 均绿；property tests 绿
- [ ] wasm `console-dev` 构建可被 `@mp/console-sdk` 加载并调用 `management.dev.apps.list`（对 mp-server 测试实例）；`console-dev` 产物不含 `/api/v1/tenant`、`/api/v1/admin`（CS-10、SC-04）
- [ ] Android example 调通 `dist.device.register` → `dist.launch.check` → 带 `__mpt` 启动 → dimina 用 `mt` 令牌拉清单 + 包下载 sha256 校验 + `MPAuth.login`（PKCE）（BR-08、BD-02、SC-10）
- [ ] iOS example 同上
- [ ] §6 体积在预算内并已入 `size-report.json`
- [ ] 仓库内无 `.db / .sqlite` 测试产物；`rg -i 'uakweb|vben'` 为空
- [ ] 缺口登记：e2ee（D15，P7）、Harmony 绑定（D10，新写）、analytics 无 SDK 侧缺口；`allowed_domains` 由 `dist.launch.check` 返回（已入 catalog）
