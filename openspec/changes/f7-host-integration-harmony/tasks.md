# Tasks

## 1. 跨端桥 fixture 与事件表（第 1–2 周，C2）

- [x] 1.1 在 `sdk/tests/bridge-fixtures/` 建立目录与 JSON Schema（每事件 `request` / `success` / `fail[]` 样本，`module`、`event`、`capability`、`implemented` 字段），按 `ext-bridge-protocol.md` §6 录入 bridge_version 1 全部事件；验证：`node sdk/tests/bridge-fixtures/validate.mjs` 通过且事件数与 §6 表一致
- [x] 1.2 录入框架级失败样本（1302 ticket_mismatch、3004、9012 surface / not_implemented、9013、9014、1001 payload_too_large、9015 溢出事件），每个样本的 `errMsg` 符合 `"<Module>.<event>:fail <短语>"`；验证：schema 校验脚本对 errMsg 正则与“不含 token / 路径”规则全部通过
- [x] 1.3 编写事件表生成器 `sdk/tests/bridge-fixtures/gen.mjs`，产出 Rust `bridge/events.rs`、Kotlin `BridgeEvents.kt`、Swift `BridgeEvents.swift`、ArkTS `BridgeEvents.ets`、TS `bridgeEvents.ts`；验证：生成两次结果字节一致，CI `gen --check` 对手改生成物报漂移
  - 2026-11-28 共 80 个限定事件与 12 个失败样本。五端产物包含同一组限定名，连续生成字节相等，手改产物的负例由测试捕获。Rust/WASM 错误名称与 Web `MPUpdate` 注册已消费生成目录。
- [x] 1.4 把 fixture 校验与生成漂移检查接入 f1 的 CI 工作流；依赖：f1 任务 2.9（`sdk.yml`）；验证：故意改动生成物的 PR 在 CI 失败
  - 2026-12-06 基线作业通过 fixture 与生成物检查。草稿 PR #4 通过真实 `gen.mjs --check` 检出 Harmony 生成文件漂移并使作业失败。 [正反验收](../../../docs/handoff/TASK-SNAPSHOT-2026-12-06-sdk-pr-negative-gates.md)

## 2. @mp/miniapp-sdk 最小集（第 2–4 周，C2）

- [x] 2.1 建立 `sdk/miniapp-js` 包（ES2017 目标、`dist/index.{cjs,mjs}`、`dist/wx-compat.*`），配置 vitest 与 QuickJS 运行器；验证：`pnpm -F @mp/miniapp-sdk build` 产物可在 QuickJS 中 `import` 不报语法错误
  - 使用 Dimina 随附的 QuickJS 源码构建 `qjs`，载入 ESM 主入口和兼容入口并运行字段转换。Node 验证 CJS 入口可调用。
- [x] 2.2 实现 `case.ts` camelCase ⇄ snake_case（只转键，不转值内对象）与显式改名表（`scope→scopes`、`header→headers`、`timeout→timeout_ms`）；验证：vitest JS-02、JS-08 通过
  - JS-02 / JS-08 验证协议字段往返、事件专属别名、嵌套值与 HTTP 头对象保持原样。
- [x] 2.3 实现 `errors.ts` `MpError` 与 `MpErrorCode`，`compat.ts` Promise / 回调双风格；验证：vitest JS-01（回调风格无 unhandled rejection）通过
  - 两种调用风格返回相同的数据与规范错误，`complete` 接收同一个结果。Vitest 验证异步回调自身拒绝完整报告且没有未处理拒绝。QuickJS 实际验证产物的 `MpError` 类型。
- [x] 2.4 实现 `bridge.ts`：`__mp` 信封（v、appId、ticket、rid=UUIDv7）、限定事件名、`__hello` 握手与 9013 / 9014 版本降级；验证：以 fixture 驱动的 mock `wx.extBridge` 单测断言每次调用 `data.__mp.ticket` 等于启动票据（JS-07）
  - 共用握手，按宿主版本降级，保留 9013 与 9014。JS-07 核对每次请求的票据与新 UUIDv7、拒绝调用方覆盖信封、无票据时零桥调用。在未提供 Web Crypto 的 QuickJS 上实跑握手和版本查询。
- [x] 2.5 实现订阅多路分发：每模块一条 `extOnBridge`，`watch` / `unwatch` 一次性调用，`seq` 去重，9015 后自动 unwatch 再 watch；验证：vitest JS-04 断言 `wx.extOffBridge` 调用次数为 0
  - 共享 IM 事件夹具覆盖单通道多监听、重复序号与溢出、自动重建、取消期间的迟到回执及同批首帧。宿主实际发送 9015 仍由 5.6、9.3 跟踪。
- [x] 2.6 实现 `index.ts`：`mp.ready()`（无 `__mpt` 不握手、不抛错，`env.available=false`）、`mp.env`、`mp.canIUse`，不可用时全部方法 reject 9012；各模块 facade 只做参数转发；验证：vitest JS-03、JS-07 通过
  - 公共入口、环境发现与 `auth.login` 已接入。Chrome 用实际构建的包验证 Web 握手从 `__mpa` 取得规范 appId。其余模块 facade 继续推进。
  - `auth`、`user`、`store` 和 `im` 的工单、通知会话及现有群成员操作已接入。共享夹具验证 IM 消息、历史的会话归属，QuickJS 验证包入口到 Store。
  - `file` 和 `request` 返回 Promise 兼容的任务。夹具覆盖先订阅再上传、进度透传、取消幂等、释放订阅、HTTP 别名和发送前取消。
  - `media`、`p2p` 和 `track` 已接入。媒体流验证任务归属、输出和迟到 ID 取消；P2P 验证 Native 映射和 Web 关闭；埋点验证写入后刷新。新增 `MPIM.groupOpen` 并保留 `im-group` 门控，群会话 JS 夹具使用宿主回传的会话 ID。宿主业务处理器按对应业务任务交付。
- [x] 2.7 实现 `wx-compat.ts` 骨架：替换七个 wx 方法，`available=false` 回退原实现，非平台 scope 走原 `wx.authorize`；验证：vitest 断言回退路径调用原实现一次且无 `MPAuth.*` 调用
  - Vitest 覆盖七个原方法回退、普通设备 scope、平台错误及权限合并。Chrome 真实 worker 与 QuickJS 共同验证兼容入口和主 SDK 只握手一次，`MpError` 类型及字段保持一致。实际发码兑换由 JS-06 及 BR-05 业务任务跟踪。
- [x] 2.8 体积门禁：核心 ≤ 8 KB gzip、全量 ≤ 18 KB gzip 写入 CI；在包 README 记录用法；验证：CI 体积步骤输出报告并在超限时失败（JS-05）
  - CI 作业对 ESM、CommonJS 各自检查 8192 / 18432 字节并发布作业摘要。用例验证两种超限时报告 FAIL 且退出 1。File 子路径构建图只含 file 和共享运行时，QuickJS 实跑共享实例。
  - 本地验收通过。GitHub Actions 的 `sdk.yml` 状态为 `disabled_manually`，推送 `166c9c99` 后没有该提交的运行记录，远端作业验收尚待执行。
  - 2026-12-06 恢复工作流后，`9de73712` 的 `sdk-miniapp-js` 作业通过两类超限对照。实际 gzip 报告中，ESM 核心、全量为 4,134、15,976 字节，CommonJS 核心、全量为 4,270、17,609 字节，全部低于预算。 [远端作业](https://github.com/bingocatlion/miniApp/actions/runs/47586682018/job/145883236764)

## 3. demo 宿主外壳与 mock 分发服务（第 2–5 周，C2）

- [x] 3.1 编写本地 mock 分发服务 `examples/host-demo/mock-dist`（返回 fixture 化的 `dist.device.register` / `manifest_token.rotate` / `launch.check` / 清单与包），可切换 `allowed=false`、`action=uninstall`、离线；第 10 周起样本改读 f3 任务 12.5 导出的 `docs/contracts/fixtures/dist/`；验证：`curl` 各端点返回与 `catalog.md` §6 字段一致的信封
  - 本地服务读取 F3 样本，实时切换正常、拒绝、下架与断开。Node 合约与 `curl` 验证登记、令牌轮换、启动、清单、真实包哈希和 Web 编译资源。
- [x] 3.2 Android demo `examples/host-demo/android`：依赖 dimina v1.8.0（JitPack），不改 dimina 源码，能以本地包启动 dimina 示例小程序；验证：`./gradlew :app:connectedCheck` 中启动用例显示首页
  - 2026-12-02 API 34 ARM64 模拟器通过 Gradle connectedCheck 两项，包含宿主实际启动 Dimina v1.8.0 内置包并查看 WeUI 正文。 [验收回执](../../../docs/gates/evidence/f7-local-android-host-im-6b195e17/receipt.json)
- [x] 3.3 iOS demo `examples/host-demo/ios`：SwiftPM 依赖 DiminaKit，经 `appWithConfig` + `DMPApp.launch(launchConfig:)` 启动示例小程序；验证：XCUITest 启动用例通过
  - 2026-12-02 iOS 27.2 模拟器使用 DiminaKit v1.8.0 安装并打开应用内置示例 ZIP。XCUITest 实际点击启动并断言「示例小程序首页」，1 项通过。 [验收回执](../../../docs/gates/evidence/f7-local-ios-dimina/receipt.json)
- [ ] 3.4 Harmony demo `examples/host-demo/harmony`：依赖 dimina har，创建 `DMPApp` 后启动示例小程序（x86_64 模拟器）；验证：`hvigorw` UI 测试启动用例通过
  - 2026-12-02 本机有 OpenHarmony 5.0.1 native SDK、HDC 及 Dimina 1.8.0 Harmony 源码。真实 C ABI 内核和应用账号绑定已通过本机合同。构建 HAR 和执行 UI 仍需 ArkTS SDK、DevEco 构建工具与模拟器，会话 IM 继续由 12.1 验收。 [本机环境与构建回执](../../../docs/gates/evidence/f7-local-harmony-native-e415aafc/receipt.json)
  - 2026-12-02 Harmony 演示入口已接上发版启动、Dimina 路由和当前票据扩展。用 Dimina 1.8.0 与已核验的两份 SDK ELF 完成四模块工程装配。DevEco HAR/HAP 构建、x86_64 容器和自动化 UI 启动仍待验收。 [工程装配回执](../../../docs/gates/evidence/f7-local-harmony-demo-source-b27a7a7b/receipt.json)
  - 2026-12-10 生成工程为 Dimina 容器声明两种 ABI。用本机 OpenHarmony NDK 实际构建并核对 `arm64-v8a` 与 `x86_64` 的 `libdimina.so`。Hvigor 打包及 x86_64 模拟器中的界面启动待验收。 [原生容器回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-10-f7-harmony-dimina-dual-abi.md)
- [x] 3.5 Web demo `examples/host-demo/web`：基于 `@dimina/fe-container-sdk` 创建容器，自取清单得 `resourceBaseUrl` 后 `openApp`；验证：Playwright 用例打开示例小程序首页
  - Chrome 使用本地分发、实际 WASM 和编译后资源打开示例首页，并验证关闭、下架拒绝和地址栏保留宿主 URL。
- [x] 3.6 在四个 demo 中放置三屏入口（小程序启动、IM、P2P；Web 隐藏 P2P）与宿主配置读取（`base_url`、`host_key` 走本地配置文件，不入库）；验证：gitleaks 扫描 demo 目录零命中
  - 2026-12-02 四端入口和本地配置接线完成。Web CLI、Swift 和 Harmony 回归验证统一地址字段，Chrome 实际打开 Dimina 示例并核对页面未显示 P2P 入口。已扫描 94 个受版本控制的演示文件，零命中。 [验收记录](../../../docs/bugfix/BugFix-20261202-f7-demo-local-profile.md)

## 4. Harmony C ABI 与 NAPI 骨架（第 3–6 周，C2）

- [x] 4.1 建 `sdk/c-abi-core`，参照 `agent-code-platform/sdk/bindings-ffi/src/dart_c_abi.rs` 写 `extern "C"` 函数集（create / free / bridge_invoke / bridge_subscribe / unsubscribe / prepare_launch / verify_launch_ticket / readiness_json / shutdown / free_string），先接 mock 内核；本任务是 `sdk/c-abi-core` 的唯一创建者，导出符号统一前缀 `mp_sdk_ffi_*`，f6 任务 7.5 在其上迁移 Dart；验证：`cargo test -p mp-c-abi-core` 覆盖每函数成功与失败路径
  - 完成（2026-11-02）：crate 名按 `bindings.md` §7 / Cargo 规范取 `mp-sdk-c-abi-core`（验证命令相应为 `cargo test -p mp-sdk-c-abi-core`，50 例全绿：33 单元 + 17 例经 `extern "C"` 签名调用）。内核接缝为 `SdkKernel` trait + `install_kernel_factory`，默认 mock 内核（feature `mock-kernel`），f6 第 4 组接入真实 `MpSdk` 时替换工厂即可。相对 §6 头文件的偏差：符号前缀统一 `mp_sdk_ffi_*`；`bridge_invoke` 增加可空 `platform_app_id`（任务 5.3 / R28 交叉校验）；新增 `mp_sdk_ffi_ticket_of`（§6 ArkTS 样例的 `sdk.ticketOf`）；`shutdown` 回调 `req_id=0`；Port 回调 `*resp_json` 由宿主 `malloc`、SDK `free`。注意：`sdk/bindings-ffi/src/lib.rs` 已导出同名 `mp_sdk_ffi_free_string`，f6 任务 7.5 让 bindings-ffi 依赖本 crate 时须删去其一，否则重复符号
- [x] 4.2 用 cbindgen 生成 `sdk/bindings-harmony/include/mp_sdk.h` 并加入漂移检查；验证：CI `cbindgen --verify` 通过
  - 完成：`sdk/bindings-harmony/cbindgen.toml` + `scripts/check-header.sh`（`cbindgen --verify`，手改头文件时退出 1 已验证）；接入 CI 作业随任务 10.5 / f1 2.9
- [x] 4.3 建 crate `mp-sdk-harmony`（staticlib），配置 `aarch64-unknown-linux-ohos` 与 `x86_64-unknown-linux-ohos` 交叉编译；验证：两个 target `cargo build --release` 成功
  - 完成：`sdk/bindings-harmony`（crate `mp-sdk-harmony`，staticlib + rlib）；`scripts/build-ohos.sh` 对两个 target `cargo build --release` 成功并用 `llvm-nm` 校验 11 个 `mp_sdk_ffi_*` 符号
- [x] 4.4 写 `napi/mp_sdk_napi.cpp`：全局 TSFN + `req_id → napi_deferred` 表，异步方法立即返回 Promise；验证：C++ 单测（mock C ABI）断言每 `req_id` 恰好 resolve 一次、100 并发无丢失
  - 完成（宿主验证）：NAPI 无关核心 `napi/core/mp_napi_core.{h,cpp}`（Dispatcher + SdkSession）承载 req_id 表与 TSFN 唤醒合并，`napi/mp_sdk_napi.cpp` 只做 napi 转换；CMake 经 OHOS 工具链产出 arm64-v8a / x86_64 `libmp_sdk_napi.so`（导出 `RegisterMpSdkNapiModule`）。C++ 单测（mock C ABI）：每 req_id 恰好一次（含内核重复回调被丢弃）、100 并发无丢失；另有对真实 Rust C ABI 的集成测试 5 例。NAPI 胶水本身需在设备 / 模拟器上运行验证（见 4.8）
- [x] 4.5 NAPI 订阅表 `sub_id → napi_ref` 与幂等 `unsubscribe`；验证：单测重复取消无错误、取消后无事件
  - 完成（宿主验证）：`SdkSession::Unsubscribe` 幂等（C 层 unsubscribe 只调一次、napi_ref 只释放一次），已入队未投递的事件在取消后丢弃
- [x] 4.6 NAPI Port 回调：`napi_tsfn_blocking` + `std::promise`，Rust 侧线程断言（非 blocking 池调用 → debug 断言 / release 返回 9030）；验证：单测 BD-04 在 ArkTS 线程触发 Port 时断言生效
  - 完成（宿主验证）：SDK 线程上 Port 经阻塞唤醒 + `std::promise` 等待（超时 9002，环境销毁 9010）；在 JS 线程上触发 Port 立即返回 9030 且不等待（BD-04）。Rust 侧 `CPortBridge` 在非 blocking 池线程调用时 debug 构建 panic、release 返回 9030（单测覆盖两种策略）
- [x] 4.7 ASan 构建跑 C ABI 与 NAPI 单测；验证：无泄漏与重复释放报告
  - 部分完成：`scripts/test-host.sh --asan` 下 C++ 核心 14 例 + 真实 C ABI 集成 5 例无 ASan 报告（跨边界的 free_string / malloc-free 由 ASan 拦截校验）。macOS 上 Apple clang 17 的 ASan 运行时启动即挂起（dyld 头遍历死循环），改链 Rust 工具链自带的 compiler-rt ASan 运行时；macOS 不支持 LeakSanitizer，泄漏检测待 Linux CI。Rust 侧 ASan 需 nightly（`-Zsanitizer=address`），本机未安装，待补
  - 2026-12-02 本机以固定 Rust nightly 运行 ASan，C ABI 51 项、Harmony 真实内核 3 项、NAPI C++ 核心和跨 ABI 集成 19 项均通过。macOS `leaks` 在识别阳性对照后复验相同源码的 6 个测试进程，全部报告 0 泄漏。 [本机回执](../../../docs/gates/evidence/f7-local-harmony-sanitizers-c6246677/receipt.json)
- [ ] 4.8 **G2 检查（第 6 周）**：两个 ohos target 编译通过、NAPI 骨架在模拟器加载 `libmp_sdk_napi.so` 并以 mock 内核返回 `__hello`；验证：G2 评审记录附模拟器日志
  - 未做：需要 HarmonyOS 模拟器 / hvigor（本机无）；`.so` 已可产出，ArkTS 包装 `ets/*.ets` 与 `ets/types/libmp_sdk_napi/index.d.ts` 已写但未经 hvigor 编译
  - 2026-12-02 修复 Android NDK 目录不完整导致 Harmony 构建提前退出。当前源码复建 arm64-v8a 和 x86_64 两份 `.so`，宿主 53 个 Rust 测试和 19 个 C++ 测试通过。模拟器加载与 ArkTS 运行仍待验收。 [跨编译回执](../../../docs/gates/evidence/f7-local-harmony-native-e415aafc/receipt.json)

## 5. Rust 桥路由（第 5–8 周，C2）

- [x] 5.1 在 `mp-sdk-core/src/bridge/` 实现信封解析（`__mp` 必填、snake_case、512 KB 上限 → 1001 payload_too_large）；依赖：f6 任务 4.10、7.2（MpSdk 导出骨架与 `bridge_invoke` 签名）；验证：`cargo test bridge::envelope` 覆盖缺票据、超限、非法 JSON
  - 2026-11-28 Rust 内核按 UTF-8 字节限制输入，拒绝缺票据、非法 JSON 和重复的票据元数据，校验 UUIDv7 与顶层参数命名。缺票据按桥规范返回 1302，超限返回 1001。原生和 WASM 内核均已编译。
- [x] 5.2 实现本地票据表 `TicketBook`（登记、过期、容器作废、按 appId 反查）与 `verify_launch_ticket`（1302 ticket_mismatch + 安全日志，脱敏）；验证：单测 BR-02 的票据部分与“日志无 `mplt_` 明文”断言通过
  - 2026-11-28 Rust 票据表以摘要索引，同步校验规范 app ID、过期和实例所有权。容器关闭只撤销该票据，在线拒绝移除已知应用票据。覆盖 1302 和 `LaunchPlan` 调试格式脱敏。
  - Rust 桥入口复用票据表并返回 `details.reason=ticket_mismatch`。签名 HTTP 合同捕获四次票据拒绝日志并核对无票据明文。宿主容器销毁回调接线仍由各端联调覆盖。
  - 缓存存储不可用时，票据表仍能从活跃票据回查规范应用并在一次锁内撤销相关票据。签名测试覆盖通过别名和规范 ID 启动的两个容器，Chrome 验证销毁后票据返回 1302。
- [x] 5.3 实现交叉校验入口：`bridge_invoke` 接受可选平台 appId，与票据 / `__mp.appId` 不一致 → 1302；验证：单测覆盖三方一致、平台 appId 不一致、`__mp.appId` 不一致
  - `MpSdk::bridge_invoke` 复用三方核对并接入 `MPUpdate.watch`、`MPUpdate.unwatch`。Rust 签名 HTTP 合同覆盖三方一致、两类不一致和无平台 appId 的情况。各宿主绑定按各端任务接入。
- [x] 5.4 实现校验顺序（信封 → 票据 → feature 9012 → 能力 3004 → 处理器）与 `not_implemented` 占位（9012）；验证：fixture 驱动测试对所有未实现事件返回 9012 且 `details.reason="not_implemented"`
  - 三种 Cargo feature 组合各跑 13 项签名 HTTP 合同。77 个待实现的请求和订阅逐字段检查，feature 缺失先返回 `not_compiled`，能力不匹配返回 3004，满足前置条件时返回 `not_implemented`。生成的 WASM 在真实 Chrome 验证原生专用模块、待实现事件和短事件名。
- [x] 5.5 实现 `__hello`（bridge_version / min_bridge_version / modules / capabilities / platform / contract_release_id）与 `MPUpdate.getLaunchInfo`；验证：fixture 成功样本逐字段相等
  - Rust 签名启动合同比较各已编译模块的握手和两个票据的版本、场景、能力字段。PG17 与 Redis 的生产分发路由核对稳定版和候选版。旧回执查询版本返回 `launch_info_unavailable`，关闭后返回 1302。
- [x] 5.6 实现订阅：`watch` 返回 `sub`、`unwatch`、`bridge_subscribe` 按票据归属、`seq` 单调、256 队列与进度合并、9015 溢出、取消幂等；验证：单测 BR-03、BR-10 与 proptest（任意 watch/unwatch 序列后 sub 数守恒）通过
  - `MPUpdate` 的 Rust 就绪订阅已支持每票据多 `sub`、初始快照、独立连续编号、最新快照合并、票据关闭或解绑时的 `end`，并验证跨票据取消隔离和宿主跨线程幂等取消。其他事件的有界队列、溢出协议与宿主回调适配继续跟踪。
  - 本地真实 WSS 与 PG17 断线合同同时观察 Rust 桥。桥按 `sub` 连续发出在线、断线恢复、重新追平和解绑结束，保留五条离线消息持久化断言。
  - `MPUpdate` 在真实签名绑定路径验证 256 条待送转换、按账号状态合并进度、单次 9015、原回调重建及票据终止隔离。BR-03 随机 `watch` / `unwatch` 守恒通过。
  - `MPIM.watch {}` 已接入每票据的 Wire2 连接状态。原生签名合同和真实 Chrome dimina worker 通过 BR-10，区分绑定前的一次性 9011 与凭据兑换后的 3801 流内事件。会话消息监听和其他模块的事件生产者继续跟踪。
  - `MPAuth` 从启动票据开始发账号和授权快照。签名测试验证绑定、本票据获准的 scope、无新请求时的 scope 过期和确认撤销。旧账号待送事件失效，Chrome worker 验证绑定前后及重复取消。
  - 2026-12-02 JS 壳按 sub 暂存早于 `watch` 回执到达的事件，独立执行 256 条上限。暂存溢出仅重建对应订阅，`end` 保留且终止该订阅。三项新增回归和 Chrome 真 worker 的 BR-10 通过。 [回归记录](../../../docs/bugfix/BugFix-20261202-f7-early-watch-packets.md)
  - 2026-12-03 文件、媒体和原生 P2P 的订阅控制接入同一生命周期。签名启动合同覆盖跨模块和跨票据取消、旧取消回调及票据终止。Chrome 的 Dimina worker 验证文件、媒体订阅分别收到 `end`，Web 的 P2P 继续由原生门控拒绝。业务事件生产者在相应业务变更交付。 [验收快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f7-bridge-subscriptions.md)
- [x] 5.7 实现 `VirtualPathResolver` 调用前的路径校验（`difile://` 前缀、拒绝 `..`、绝对路径、跨 appId → 1103）；验证：单测 BR-07 路径部分通过
  - Rust 签名启动合同覆盖默认及自定义方案、原始和 URL 编码的非法路径、票据与能力门控顺序。带 file 的 WASM 通过 Chrome 和 dimina worker 验证本地文件入参返回 1103。尚无文件处理器的合法请求仍返回 `not_implemented`。
  - 2026-12-05 已接通原生 `MPMedia.compressImage` 与宿主沙箱解析。签名启动合同核对真实 WebP 输出、缺失文件、目录逃逸、超限、无效格式与票据撤销。启用了媒体模块的 Chrome WASM 构建保持原生操作门控。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-05-f6-native-media-bridge.md)
- [x] 5.8 desktop 宿主跑全部 bridge fixture；验证：`cargo test -p mp-sdk-core --test bridge_fixtures` 全绿，作为 `E-FX` 基准
  - 2026-12-02 桌面新增独立 Rust 测试目标，实际调用共享目录的 81 个事件并核对票据拒绝，使用共享参数核对未启用或待实现路由。默认与 IM/P2P 构建均通过，实际本机 IM 凭据请求产生 3801、单次 9015 和恢复快照。待实现授权处理器的取消与无效 scope 样本继续跟踪。 [本机桌面回执](../../../docs/gates/evidence/f7-local-desktop-bridge-0466211e/receipt.json)
  - 2026-12-02 开发者授权接通后，桌面用共享夹具逐字段核对 9003 取消、3412 无效 scope、9011 未绑定账户和 1103 非法虚拟路径。默认构建 16 项和 `im-group,p2p,animation` 构建 17 项通过，均无跳过。 [桌面 E-FX 回执](../../../docs/gates/evidence/f7-local-desktop-bridge-efx/receipt.json)

## 6. 启动前置（第 7–9 周，C2）

- [x] 6.1 实现 `updates/manifest.rs`：清单 URL 只含 `mt`、`lang`；`ManifestTokenProvider` 到期前 7 天 `dist.manifest_token.rotate`，失败沿用旧令牌；依赖：f6 任务 4.6、4.7（CredentialProvider 框架）；验证：单测 BR-11（URL query 恰为两个参数）与轮换时间点用例通过
  - 2026-11-28 BR-11 校验清单 URL 的两个查询参数。签名 HTTP 覆盖七天窗口内并发轮换，1003 暂时不可用时复用未过期旧令牌，以及 3400 设备拒绝继续返回错误。
- [x] 6.2 实现 `updates/launch.rs` `prepare_launch`：设备登记检查 → `dist.launch.check` → 规范 app_id → 票据登记 → 能力 / scopes / allowed_domains 按票据缓存 → `LaunchPlan`；依赖：f3 任务 12.2、12.5（`launch.check` 实现与契约 fixture）；验证：对 mock-dist 的集成测试 SC-10 通过
  - 2026-11-28 SDK 使用契约样本通过签名 HTTP 的启动与拒绝用例。对 `allowed=false` 透传操作且无票据或清单 URL。离线持久化与宿主 9018 映射分别由 6.3、6.4 跟踪。
- [x] 6.3 实现离线缓存：`allowed=true` 24h、`delisted` / `suspended` 不过期直至在线改写、无缓存时 9001；验证：用可注入时钟的单测覆盖 20h 放行、25h 拒绝、30 天 delisted 仍拒（BR-09）
  - 原生与 IndexedDB 持久化经认证加密的启动决策，同一设备重启可恢复，关闭票据不会复活。Rust 测试覆盖时间边界、别名下架、显式平台拒绝和设备隔离。Chrome 断开分发路由后从已验证的 Web 资源地址重开，仍遵守已缓存的下架决定。
- [x] 6.4 `allowed=false` 时返回 `9018 LaunchRefused`（`details.reason`、`details.action`），不签票据；验证：单测断言 9018 不进入桥事件表
  - Rust 宿主用 `LaunchPlan::require_allowed()`，Web 宿主从 `startMiniProgram` 抛出具名错误。签名 HTTP 确认无票据且撤销先前授权；Rust 事件表和实际桥路由均拒绝 `MPUpdate.LaunchRefused`。Chrome 验证两种下架操作返回 9018 且不创建视图。移动端壳与卸载联调按第 7、8、10 节验收。
- [x] 6.5 在 `docs/` 下补充宿主接入说明（启动入口、离线行为、卸载语义）；验证：文档中的示例代码在 desktop 宿主编译通过
  - [宿主接入指南](../../../docs/detailed-design/sdk/host-launch.md) 的 Rust 代码由 `cargo test --locked -p mp-sdk-core --doc mini_updates` 在 macOS 编译。示例接收宿主卸载回调；移动端 SDK 的实际卸载由各平台任务验收。

## 7. Android 平台壳（第 7–9 周，C2）

- [x] 7.1 在 `sdk/platforms/android/mp-sdk-dimina` 实现 `MpPlatform.init`、`registerExtModules`（只注册已编译模块）、`MpExtModule`（主线程 ≤ 1 ms，结果 `Handler(mainLooper).post` 回调）；依赖：f6 任务 7.3（Kotlin 绑定生成）；验证：`./gradlew :mp-sdk-dimina:test` 通过
  - 2026-12-02 独立 Android 适配模块已编译公开 Dimina v1.8.0 接口。Debug 与 Release 单测各通过 8 项，Release AAR 可构建。已验证编译模块目录过滤与回调交接。 [接入与复验](../../../sdk/platforms/android/mp-sdk-dimina/README.md)
  - 原生 `readinessJson.modules` 来源于 Rust 编译目录。`host` 与 `host,im` 两种 native feature 的合同测试各通过 2 项。Android SDK 独立打包任务保持只构建根组件。实体容器 BD-03、流式生命周期和 BR-06 时延继续由后续任务验证。 [接入验收回执](../../../docs/gates/evidence/f7-local-android-dimina-adapter-68b81cd3/receipt.json)
- [x] 7.2 实现 `registerAppIdProbes`：限定事件名经 `MiniApp.getInstance().registerApi(BaseApiHandler)` 注册，`handleAction` 的 appId 传入交叉校验；验证：instrumented 测试 BD-03 Android 部分通过
  - 2026-12-02 原生桥的结构化调用和订阅错误通过实际 Swift FFI 验证。Android Dimina 适配器的 Debug 与 Release 测试核对 1302、请求 ID 和拒绝原因进入失败回调。真实 Dimina 容器的 BD-03 仍待复验。 [本机回执](../../../docs/gates/evidence/f7-local-native-bridge-errors-396382fa/receipt.json)
  - 2026-12-02 API 34 ARM64 模拟器复验通过。两个 Dimina v1.8.0 容器的实际 appId 各不相同，两个 QuickJS worker 经公开 `wx.extBridge` 发出相同票据、声明 appId 与请求号。合法容器成功，外部容器经 `BaseApiHandler` 收到规范 1302，原始票据仍有效。 [设备回执](../../../docs/gates/evidence/f7-local-android-bd03-c6246677/receipt.json)
- [x] 7.3 实现 `startMiniProgram`：`MiniProgram.path="<entry>?__mpt=<T>"`、`updateManifestUrl`、`action=uninstall` 调 `Dimina.uninstallMiniProgram(appId, clearUserData, completion)`；验证：instrumented 测试 BR-08、BD-02 Android 部分通过
  - 2026-12-02 本机 API 34 ARM64 上，Dimina v1.8.0 通过清单下载新应用，QuickJS 从 `getLaunchOptionsSync().query.__mpt` 取得票据并完成 `MPAuth.__hello`。同 appId 重开取得新票据，旧容器销毁时撤销票据。两种下架都返回 9018 且无新容器，`keep` 保留安装包，`uninstall` 移除安装包。 [设备回执](../../../docs/gates/evidence/f7-local-android-launch-b9817d44/receipt.json)
  - 2026-12-02 新增原生启动错误结构。Rust 与实际 Swift UniFFI 验证无离线缓存返回 9001，Android JVM 验证回调代码保留。同版 ARM64 库与 Kotlin 绑定在 API 34 模拟器返回 9001，且未打开 Dimina 或安装包。 [原生回执](../../../docs/gates/evidence/f7-local-android-launch-error-784821a3/receipt.json) · [设备回执](../../../docs/gates/evidence/f7-local-android-offline-device-89a5e1be/receipt.json)
- [x] 7.4 dimina 版本区间 `[1.8.0, 1.9.0)` 检查与 warn 上报；验证：单测以伪造版本 1.9.2 断言 warn 一次且不阻断
  - 2026-12-02 从实际 AAR 读取版本，越界时写 warn 并在主 Looper 向宿主发一次诊断回调。验证 1.9.2 告警后返回、版本边界及正式 AAR 1.8.0。Debug 与 Release 各 13 项通过，Release AAR 包含反射保留规则。 [验收回执](../../../docs/gates/evidence/f7-local-android-version-compatibility/receipt.json)
- [x] 7.5 Android 跑全部 bridge fixture 与 BR-06 主线程耗时采样；验证：`connectedCheck` 中 fixture 全绿，BR-06 p99 < 1 ms
  - 2026-12-02 Android 启动日志脱敏通过本机 BR-08，真实 worker 两次完成票据握手，完整凭据日志由 2 行降到 0，其他 QuickJS DEBUG 保留。Debug 与 Release APK 的 DEX 验证通过。 [设备与打包回执](../../../docs/gates/evidence/f7-local-android-launch-log-redaction-cd35cca5/receipt.json)
  - 2026-12-02 API 34 ARM64 真正的 Dimina worker 完成 1,032 次握手，预热 32 次后记录各 1,000 项。实际处理器在 `JSThread-1`，p99 为 0.262875 ms，主 Looper 回调 p99 为 0.841667 ms。Android BR-06 本机通过，完整 `connectedCheck` bridge fixture 待验。 [Android 回执](../../../docs/gates/evidence/f7-local-android-br06/receipt.json)
  - 2026-12-03 修复 Android `wx.extOnBridge`。公开 Dimina v1.8.0 worker 通过实际 Activity 接入绑定票据，验证两份首帧、幂等取消、替换 Activity 后旧票据退役和新票据的终止事件。同版 ARM64 SDK 的 BR-06 p99 为处理器 0.11825 ms、主 Looper 0.548583 ms。全量 `connectedCheck` 仍待验收。 [复验快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-03-f7-android-bridge-subscriptions.md)
  - 2026-12-03 API 34 ARM64 的全能力与关闭 P2P 制品均通过 `connectedCheck`，覆盖 81 个目录入口及 15 类共享失败样本。回环 Auth 验证 9003、HTTPS Bearer、真实 Wire2 凭据拒绝和 9015 恢复。同版 BR-06 的处理器和主 Looper p99 分别为 0.115792 ms 与 0.435834 ms。 [全量回执](../../../docs/gates/evidence/f7-local-android-bridge-catalog/receipt.json)

## 8. iOS 平台壳（第 8–10 周，C2）

- [x] 8.1 在 `sdk/platforms/ios/Sources/MpSdkDimina` 实现 `MpPlatform.initialize`、`registerExtModules`（`DMPAppManager.sharedInstance().registerExtModule`）、处理器（`Task.detached` + `MainActor` 回调，JSON ⇄ `DMPMap` 走 `JSONSerialization`）；依赖：f6 任务 7.4（Swift 绑定生成）；验证：`swift test` 通过
  - 2026-12-02 iOS 27.2 模拟器 XCUITest 走真实 DiminaKit 一次性桥。有效票据握手，App 声明不符返回 1302，参数格式错误返回 1001，拒绝保留请求 ID。JS SDK 24 项通过。全局挂载以票据校验为准，订阅等待可区分调用容器的入口。 [iOS 桥回执](../../../docs/gates/evidence/f7-local-ios-dimina-bridge/receipt.json)
- [x] 8.2 实现 `startMiniProgram`：`DMPAppConfig.updateManifestUrl`、`appWithConfig(appConfig:)`、`DMPLaunchConfig.query=["__mpt":T]`、`await app.launch(launchConfig:)`；`action=uninstall` 调 `uninstallMiniProgram(appId:clearUserData:)`；验证：XCUITest BR-08、BD-02 iOS 部分通过
  - 2026-12-02 iOS 27.2 模拟器 XCUITest 使用真实 Swift SDK 与 DiminaKit，从回环分发夹具按别名安装发布包，读取启动票据并在胶囊关闭时撤销。`keep` 保留已安装包，`uninstall` 删除规范 App ID 的包，两次拒绝均返回 9018。真实服务端清单轮换由 11.4 跟踪。 [iOS 发布启动回执](../../../docs/gates/evidence/f7-local-ios-published-launch/receipt.json)
  - 2026-12-02 正式服务端清单按已验证的 iOS 设备取所选发布槽位的入口。真实 PostgreSQL 及分发进程核对稳定版默认入口、候选版显式入口和 Android 空字段。 [清单兼容回执](../../../docs/gates/evidence/f7-local-ios-manifest-path-259298bc/receipt.json)
- [x] 8.3 iOS 跑全部 bridge fixture 与 BR-06；验证：XCTest fixture 全绿，p99 < 1 ms
  - 2026-12-03 iOS 27.2 Release XCTest 在同一共享目录上核对 75 个一次性入口、6 条事件流和 15 类失败样本。全能力和关闭 P2P 的制品均通过，覆盖开发者授权取消、回环 HTTPS Bearer、Wire2 凭据拒绝、队列溢出恢复、票据撤销与重新启动。BR-06 同版处理器 p99 0.012875 ms，主线程回调 p99 0.015666 ms。 [iOS 全量验收回执](../../../docs/gates/evidence/f7-local-ios-bridge-catalog/receipt.json)

## 9. Web 平台壳（第 8–10 周，C2）

- [x] 9.1 在 `sdk/platforms/web`（`@mp/host-web`）实现 wasm `MpSdk` 加载、`registerExtModule`（不注册 MPP2P）、`registerApi` 交叉校验（经容器 `apis` 选项在 `openApp` 前注册，读 `this.appId`）；依赖：f6 任务 7.6（wasm `host` 构建）；验证：`wasm-pack test --headless --chrome` 与 vitest 通过
  - F6 7.6 的 WASM 门面已通过 Chrome。`bridgeInvoke` 和 `bridgeSubscribe` 接受可信 `platformAppId` 参数。真实 WSS 用例验证错配返回 1302，绑定后回调送达就绪和票据结束事件。
  - `@mp/host-web` 用生成的事件目录和 WASM 的编译模块列表注册 API 与扩展。Vitest 验证可信 `this.appId`、票据隔离、模块过滤及取消。Chrome 的真实 dimina 小程序经 `wx.extBridge` 完成握手和版本查询。全量桥样本由 9.3 跟踪。
- [x] 9.2 实现 `startMiniProgram`：宿主 GET 清单 URL（只带 `mt`、`lang`）取 `webBaseUrl` → `openApp({appId, path:"<entry>?__mpt=<T>", resourceBaseUrl})`；`action=uninstall` 只拒绝并清除 `dimina:manifest:<appId>`；验证：Playwright BR-08、BD-02 Web 部分通过
  - 2026-11-28 Playwright 驱动真实 Chrome、生成的 WASM、dimina 容器和编译后的小程序。BR-08 核对逻辑线程读取启动票据、地址栏无票据、销毁后校验返回 1302。BD-02 核对 `keep` 保留清单记录、`uninstall` 清除规范 appId 的清单记录，两种拒绝均返回 9018 且无小程序视图。分发服务用本地 HTTP 夹具。
- [x] 9.3 Web 跑全部 bridge fixture；验证：headless Chrome 下 fixture 全绿
  - 2026-11-28 最小 host 和启用 file 的构建都遍历 80 个事件。最小构建 17 个、file 构建 27 个通过真实 dimina worker，其余通过浏览器 WASM 宿主核对入口错误。共验证 9 个可用失败样本、就绪初值、重复取消和票据结束。9015 溢出、路径校验及 9003、3412、3416 的事件业务路径继续跟踪。
  - 启用 IM 的 WASM 产物单独验证 `MPIM` 连接初值、重复取消和 Auth 返回 3801 时由 worker 的 `onEvent` 接收固定错误体。
  - 带 file 的构建由真实 worker 验证 28 个事件，其余 53 个经浏览器 WASM 入口验证。新增 `MPAuth` 绑定前后快照和重复取消。
  - 2026-12-02 本机 Chrome 和含 IM 的 WASM 核对 81 个事件，38 个经 Dimina worker，43 个经 WASM 入口。受信请求经真实回环 HTTPS 验证 Bearer、响应和 3416，授权流验证新增 scope。Dimina worker 的 `MPIM.onEvent` 收到一次 9015，同模块的另一订阅继续收到拒绝事件，重新订阅恢复初始快照。`MPAuth.authorize` 尚未实现，9003、3412 待验收。 [本机回执](../../../docs/gates/evidence/f7-local-web-bridge-catalog-7942b96e/receipt.json)
  - 2026-12-02 Chrome 复验 5 项通过。含 IM 的 WASM 支持对 4 个 `MPIM.group*` 命令执行真实 Dimina Worker 路由检查，有效票据返回 9012、错配返回 1302。开发者授权、同意路由及由此产生的 9003、3412 仍待联调。 [补充回执](../../../docs/gates/evidence/f7-local-web-bridge-groups-3f76a6d9/receipt.json)
  - 2026-12-02 按 ADR-0010 校正同意结果契约。批准返回授权码和实际签发范围，拒绝只返回状态，`consent_ref` 列为日志 D 类。后续验收覆盖开发者客户端的 S256 授权和兑换、设备绑定的一次性同意决策，以及由真实 Worker 回传的 9003、3412。 [契约 ADR](../../../docs/adr/0010-oauth-consent-response.md)
  - 2026-12-02 Redis 已验证按核验值原子消费状态，设备挑战已复用同一接口。同意运行路由仍需接入。开发者 sandbox 授权须从设备会话读出签发时的 Host Key 环境，当前会话仓库尚无该字段。 [缓存回归](../../../docs/bugfix/BugFix-20261202-oauth-bound-cache-consumption.md)
  - 2026-12-02 已将验签得到的 Host Key 环境写入设备会话。PG17 验证生产、sandbox、存量空值及 RLS 隔离。开发者授权路由仍需在同一租户事务内使用该信息。 [ADR-0011](../../../docs/adr/0011-device-session-host-key-environment.md)
  - 2026-12-02 开发者授权入口已使用会话签发环境与客户端登记，并接入精确 redirect、scope 校验和 Redis 待同意记录。九组 PG17 查询及 13 项本机 HTTP 和仓库合同通过。设备挑战及签发 HTTP 回归已补验，同意决策、兑换及 Worker 验收仍待接入。 [授权入口回归](../../../docs/bugfix/BugFix-20261202-developer-oauth-authorize.md)
  - 2026-12-02 同意端点已接通拒绝、部分批准与原子消费。批准按实时策略签发实际范围，并在同一租户事务写入可持久同意和分析事件。首次授权 webhook、机密客户端兑换、真实 Worker 回传 9003 与 3412 继续跟踪。 [同意回归](../../../docs/bugfix/BugFix-20261202-developer-oauth-consent.md)
  - 2026-12-02 本机 PG17、Redis 及开发 KMS 验证首次授权 webhook 入队、配对 OpenID、重复批准去重和写入失败回滚。机密客户端兑换、真实 Worker 回传 9003 与 3412 继续跟踪。 [首次授权回归](../../../docs/bugfix/BugFix-20261202-developer-authorization-webhook.md)
  - 2026-12-02 开发者授权码兑换已支持 Basic 与 POST 密钥，并验证 PKCE、精确回调、重放和首代刷新族。`openid` 的 RS256 签发、机密客户端刷新和真实 Worker 的 9003、3412 验收仍需完成。 [兑换回归](../../../docs/bugfix/BugFix-20261202-developer-oauth-code-exchange.md)
  - 2026-12-02 机密客户端刷新已接通。PG17 验证范围缩小持久化、存量首代轮换、同意撤销、重用撤销和 0058 迁移往返。RS256 `id_token` 与真实 Worker 的 9003、3412 验收继续跟踪。 [刷新回归](../../../docs/bugfix/BugFix-20261202-developer-oauth-refresh.md)
  - 2026-12-02 开发者授权码与刷新已签发 RS256 `id_token`，本机 issuer JWKS 验签覆盖配对身份、`auth_time`、`nonce`、`at_hash` 和签名失败重试。真实 Worker 的 9003、3412 验收继续跟踪。 [身份令牌回归](../../../docs/bugfix/BugFix-20261202-developer-oidc-id-token.md)
  - 2026-12-02 Chrome 158 复验宿主和 IM WASM，5 项浏览器合同通过，覆盖 81 个目录事件。独立浏览器合同连接真实授权及兑换路由、PG17 和 Redis，通过 Dimina Worker 核对 9003、3412、批准、S256 兑换及拒绝无发码。 [浏览器回执](../../../docs/gates/evidence/f7-local-web-developer-authorization/receipt.json)
  - 2026-12-02 独立 IM CI 的 PostgreSQL 作业已增加浏览器和制品准备步骤。本机以同一制品脚本和 Docker 数据库复验，17 项授权合同通过，无跳过。 [CI 修复记录](../../../docs/handoff/TASK-SNAPSHOT-2026-12-02-f7-web-auth-ci.md)

## 10. Harmony ArkTS 包装与注册（第 7–10 周，C2）

- [ ] 10.1 `sdk/bindings-harmony/ets/MpSdk.ets`：包装 NAPI（`create`、`bridgeInvoke`、`bridgeSubscribe`、`unsubscribe`、`prepareLaunch`、`readiness`、`shutdown`），把 mock 内核切换为真实 `mp-sdk-core`；依赖：本 change 任务 4.6、5.4；验证：`hvigorw test` 单测通过
  - 2026-12-02 C ABI 以 `real-kernel` 连接真实 `mp-sdk-core`。本机 C ABI 通过回环设备登记、启动检查、Ed25519 清单轮换、`MPAuth.__hello`、跨 app 1302、授权订阅及幂等关闭。arm64-v8a 与 x86_64 原生库均已链接。ArkTS 宿主配置、签名接线、`hvigorw test` 和应用会话 IM 仍待完成。 [原生回执](../../../docs/gates/evidence/f7-local-harmony-real-kernel-d8f7f510/receipt.json)
  - 2026-12-02 ArkTS SDK 增加 `createPlatform` 与异步签名 Port。macOS Node 的实际 NAPI 和 SDK 验证延时 Ed25519、拒绝码 9020、关闭和超时后忽略迟到回执。TypeScript 兼容性核对与两种 OHOS ABI 链接通过。Harmony 宿主的系统密钥实现及 `hvigorw test` 待验收。 [本机异步签名回执](../../../docs/gates/evidence/f7-local-harmony-async-port-fa5c74fb/receipt.json)
- [ ] 10.2 `HarmonySecureStorage.ets`（Asset Store Kit，按 `(ns,key)` 隔离，缺键返回空）；验证：单测覆盖读空、写读、删除
  - 2026-12-02 本机编译实际 `HarmonySecureStorage.ets`，使用 API 12 形状的夹具验证缺键、二进制读写、删除、命名空间与键隔离、替换中断及重试。替换仅更新秘密值，Asset Store 写入错误映射为 9020。本机只有 Harmony 原生工具链，ArkTS/Hvigor 编译与设备上的 Asset Store 验收待完成。 [本机回执](../../../docs/gates/evidence/f7-local-harmony-asset-port-c594ffde/receipt.json)
- [ ] 10.3 `MpExtModules.ets`：`registerMpExtModules(app, sdk)` 经 `DMPApp.registerExtModule` 注册，闭包取 `app.appConfig.appId` 交叉校验；`toDMPMap` / `toJsonString` 只用 get / set / keys；验证：单测嵌套结构往返深度相等、BD-03 Harmony 部分通过
  - 2026-12-02 本机用 Dimina 1.8.0 的 `DMPMap`、应用模块生命周期与扩展派发源码联测真实 NAPI/Rust。嵌套 JSON 等值往返，两个独立注册的宿主使用相同请求时仅匹配 App ID 的宿主成功。宿主更新 App 配置后旧身份请求返回 1302，订阅可收到首个事件并随派发生命周期取消。Harmony 设备 BD-03 和 ArkTS/Hvigor 构建待验收。 [本机回执](../../../docs/gates/evidence/f7-local-harmony-ext-registration-a5883176/receipt.json)
- [ ] 10.4 启动包装：`DMPAppConfig.updateManifestUrl`、`DMPLaunchConfig.query['__mpt']`、注册早于 `launch`；卸载 / 安装 Promise 队列串行化；验证：单测 100 ms 内两次卸载均成功且无 `operation is in progress`
  - 2026-12-02 本机 TypeScript 和 Node 使用 Dimina 1.8.0 的配置类及 DMPMap 验证规范身份、启动完成回调、确切票据撤销和并发包队列，6 项通过。真实 Rust/NAPI 的扩展回归 4 项通过。同一轮提交的两次卸载均成功，Harmony HAR、真机启动和日志验收待补齐。 [Harmony 启动回执](../../../docs/gates/evidence/f7-local-harmony-launch-wrapper/receipt.json)
- [ ] 10.5 打包 `@mp/sdk` 与 `@mp/sdk-dimina` 两个 har（版本同 core），接入 CI（两 target 编译、`hvigorw test`、`block_on` grep、fixture），并通知 f1 把 `sdk-harmony` 改为阻断；依赖：f1 任务 2.9；完成后交付 f1 任务 6.2（把 `sdk-harmony` 作业改为阻断）；验证：CI Harmony 作业全绿且无 `continue-on-error`
  - 2026-12-05 双 HAR 模块和 NAPI 类型包的清单改用 Cargo 的 core 版本。拒绝原生 crate 版本漂移，版本回归已接入 `sdk-static`。用 Dimina 1.8.0 和既有双 ABI 原生库验证了本机工程装配。HAR 编译、Hvigor 执行和设备验证仍待完成。 [工程装配回执](../../../docs/handoff/TASK-SNAPSHOT-2026-12-05-f7-harmony-har-version.md)
- [ ] 10.6 **G3 检查（第 10 周）**：Harmony 模拟器上 ArkTS 经 NAPI 调真实内核 `MPAuth.__hello` 成功（hello 级 NAPI 可调用）；验证：G3 评审记录附 `hvigorw` 测试报告

## 11. 接入 staging 与示例小程序（第 11–12 周，C2）

- [ ] 11.1 四端 demo 宿主从 mock-dist 切换到 staging `/v1/dist`（Host Key 签名）；依赖：f3 任务 13.3、13.4、14.1（种子示例小程序、接入文档、G3）；验证：四端 `dist.device.register` 与 `launch.check` 返回 200 且得到 `mplt_`
  - 2026-12-02 Web demo 可配置真实分发来源、演示凭据和应用选择器。Chrome 经本机正式分发 API 与隔离 PostgreSQL 验证设备登记、启动检查和清单均返回 200，使用 `mplt_` 在 Dimina 渲染首页。初次测试发布由隔离测试库夹具准备，正式种子发布已在 11.2 复验。其余宿主及环境结果继续按各端记录跟踪。 [Web 本机回执](../../../docs/gates/evidence/f7-local-web-dist-cb72ccc3/receipt.json)
- [ ] 11.2 四端以种子示例小程序跑 E-HOST-01（登记 → 检查 → 带 `__mpt` 启动 → dimina 用 `mt` 拉清单下载校验 → 运行 → `__hello` 与 `getLaunchInfo` 往返）；验证：四端 E2E 用例全绿，事件上报在服务端可查
  - 原生 Rust SDK 的签名批次已在本地真实 API 和受限 PG17 验证，分发 inbox 与去重后的分析 outbox 均可查。四端 E2E 继续跟踪。 [SA-07 验收](../../../docs/bugfix/BugFix-20261128-dist-events-ingestion.md)
  - 2026-12-02 Chrome 在本机真实分发和种子发布上完成登记、启动票据、发布包摘要与实际 Dimina worker 的 `__hello`、`getLaunchInfo`。共享 `MPUpdate.track` 持久入队，`flush` 发送真实签名批次，PostgreSQL 收件箱及分析 outbox 各新增一条。[Chrome E-HOST-01 回执](../../../docs/gates/evidence/f7-local-web-published-telemetry/receipt.json)
  - 2026-12-02 iOS 27.2 Release XCUITest 以真实 Swift SDK、DiminaKit、本机分发和隔离 PG17 验证签名登记、发布包下载与 SHA-256、票据、逻辑线程 `__hello` 和 `getLaunchInfo`。`track` 入队及 `flush` 确认各一条，真实签名批次返回接受 1、丢弃 0，收件箱与分析 outbox 各新增一条。 随后复用该宿主验收 Android 使用的同一份发布 ZIP，摘要一致，双表各新增 1 条。 [iOS E-HOST-01 回执](../../../docs/gates/evidence/f7-local-ios-published-telemetry/receipt.json)
  - 2026-12-02 Android API 34 ARM64 经本机真实分发和隔离 PG17 验证签名登记、规范 `pages/index`、发布包摘要与 Dimina worker 的 `__hello`、`getLaunchInfo`。实际签名批次接受 1、丢弃 0，收件箱和分析 outbox 各新增 1 条。Harmony 端继续跟踪。 [Android E-HOST-01 回执](../../../docs/gates/evidence/f7-local-android-published-telemetry-0bccd8b6/receipt.json)
  - 2026-12-02 Harmony Dimina 1.8.0 冷启动要求 `path` 非空。真实分发路由由清单令牌绑定的设备平台识别 Harmony，并返回命中发布包的入口。隔离 PostgreSQL 清单合同 15 项通过。 [Harmony 清单回归](../../../docs/bugfix/BugFix-20261202-f7-harmony-manifest-path.md)
  - 2026-12-02 本机 Node 加载真实 Harmony NAPI/Rust 并连接已发布种子的真实分发。由宿主核对签名启动、清单入口和包摘要，`__hello`、`getLaunchInfo`、`track`、`flush` 通过，PG 收件箱及分析 outbox 各增加一条。Harmony NEXT 的 Dimina worker 和设备端启动待验。 [Harmony 本机分发回执](../../../docs/gates/evidence/f7-local-harmony-published-smoke/receipt.json)
- [ ] 11.3 E-HOST-02：用测试夹具把示例小程序置为下架后再启动被拒，断网后仍沿用拒绝结果；验证：四端 E2E 用例全绿
  - 2026-12-06 Harmony 本机 N-API、真实 Rust SDK 和宿主启动包装接入 Docker PostgreSQL 的分发服务。在线收到 `delisted/keep` 后，当前 SDK 及重新打开后的别名和规范 App ID 共三次在断网时返回 9018。拒绝期间未创建容器、读取清单或请求卸载。Harmony NEXT 容器实机验收由 11.5 跟踪。 [Harmony 本机 E-HOST-02 回执](../../../docs/gates/evidence/f7-local-harmony-delisted/receipt.json)
  - 2026-12-02 Chrome 用本机正式分发和隔离 PG17 验证先启动、再下架。真实启动检查返回 `delisted/keep`，在线及断开分发请求后均显示 9018。两次拒绝都未挂载 Dimina 页面，也未读取清单。[Chrome E-HOST-02 回执](../../../docs/gates/evidence/f7-local-web-delisted-offline/receipt.json)
  - 2026-12-02 iOS 27.2 Release XCUITest 使用真实 Swift SDK、DiminaKit 与本机分发和隔离 PG17。发布包成功打开。下架后的真实检查返回 `delisted/keep`，宿主在线及分发连接被断开后均显示 9018。两次拒绝期间均无小程序视图和清单请求，原上架状态已恢复。 [iOS E-HOST-02 回执](../../../docs/gates/evidence/f7-local-ios-delisted-offline/receipt.json)
  - 2026-12-02 Android API 34 ARM64 经本机正式分发及隔离 PG17 打开种子发布。实测在线及断网缓存均为 `9018 delisted/keep`。两次拒绝期间无新容器、清单或包请求，原包保留。Harmony 继续跟踪。 [Android E-HOST-02 回执](../../../docs/gates/evidence/f7-local-android-delisted-offline-a5883176/receipt.json)
- [x] 11.4 清单令牌轮换端到端：把令牌到期时间夹具调到 6 天内，验证轮换后新旧 URL 均能拉清单；验证：BR-11 E2E 通过
  - 2026-12-02 Chrome 用正式分发接口与隔离 PG17，把新登记的令牌调到六天后到期。首次临时失败复用旧 URL，随后 SDK 签名轮换得到新令牌，Dimina 两次打开均成功。轮换后用独立 HTTP 上下文回读新旧 URL 均为 200，清单发布版本和包摘要一致。 [Chrome BR-11 回执](../../../docs/gates/evidence/f7-local-web-manifest-rotation-b9817d44/receipt.json)
  - 2026-12-02 iOS 27.2 Release XCUITest 使用真实 Swift SDK、DiminaKit、本机分发进程和隔离 PG17。六天到期时首次临时失败沿用旧凭据，随后真实服务验证设备签名并轮换。Dimina 两次打开，轮换后原样回读新旧 URL 均为 200，清单的规范 App ID、版本 1000 及包摘要一致。 [iOS BR-11 回执](../../../docs/gates/evidence/f7-local-ios-manifest-rotation/receipt.json)
- [ ] 11.5 Harmony 真机（NEXT）跑 11.2–11.3；验证：真机测试报告归档

## 12. 宿主内 IM 与 P2P 演示（第 11–13 周，C2）

- [ ] 12.1 四端 demo 的 IM 屏：经 `AppSession.im()` 打开会话、收发消息、显示连接状态；依赖：f6 任务 9.1–9.5（IM 客户端运行态）、f5 任务 6.2、8.1；验证：两台设备不同宿主用户互发消息 E2E 用例通过
  - 2026-12-06 Android 和 iOS 的原生界面通过独立 Auth 与 `mp-im-gateway` 按同一私聊合同复验。两端互发两条，Android 断线后从持久位点补齐五条。 [独立部署回执](../../../docs/gates/evidence/f6-local-standalone-mobile-im/receipt.json)
  - 2026-12-02 WASM 宿主已提供应用会话 IM 客户端、持久发件箱状态、历史和消息订阅。两个 Chrome 宿主账号通过本机 Auth 和 Wire2 在线互发两条、重连补齐五条。 [本机双宿主回执](../../../docs/gates/evidence/f7-local-web-bound-im-ba09feea/receipt.json)
  - 2026-12-02 Web demo 私聊屏通过 Chrome 实际点击验收。两个 Dimina 视图各自绑定宿主账号，界面在线互发两条，断开后重连补齐五条，关闭视图清空当前会话。三个原生 demo 和物理双设备验收继续跟踪。 [界面联调回执](../../../docs/gates/evidence/f7-local-web-im-demo-3aaa9e42/receipt.json)
  - 2026-12-02 iOS 私聊屏完成 Swift 模拟器目标类型检查。演示适配器通过本机 PG17、Auth 和 Wire2 WSS 的两宿主合同，在线互发两条、重连补齐五条，并核对历史及退出后句柄失效。随后用同批 `host,im` 切片在 iOS 27.2 模拟器安装启动演示，并在两个模拟器进程中复验该合同。界面双账号操作和物理设备待验。 [iOS 模拟器回执](../../../docs/gates/evidence/f7-local-ios-host-im/receipt.json)
  - 2026-12-02 Android 宿主双账号在本机 Auth、PG17 和 WSS 上在线互发两条，断开后补收五条，历史页序号一致。退出后清空界面。物理双设备和其余原生验收继续跟踪。 [Android 回执](../../../docs/gates/evidence/f7-local-android-host-im-6b195e17/receipt.json)
  - 2026-12-02 iOS 27.2 XCUITest 用真实私聊界面和独立模拟器 Swift 对端双向在线收发。界面另发五条，断线对端重连后补齐并核对历史。XCUITest 1 项通过，关闭后回到配置导入。双可视界面及物理双设备待验。 [iOS 界面合同](../../../docs/gates/evidence/f7-local-ios-host-im-ui/receipt.json)
  - 2026-12-05 iOS 27.2 模拟器使用演示专用验收入口，实际滚动到消息区并核对界面收发。断线对端重连补齐五条，服务端回执确认消息位置 1–7。四端界面和物理双设备验收继续跟踪。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-05-f6-f7-swift-host-im.md)
  - 2026-12-02 Harmony 宿主已接通异步 `bindApp`。本机经实际 NAPI 和 Rust 核对设备签名、账号身份、跨 App 拒绝、同 App 两份票据的独立关闭及退出。Harmony 会话 IM、ArkTS/Hvigor 及设备双账号收发待验收。 [账号绑定回执](../../../docs/gates/evidence/f7-local-harmony-app-session-8f7744f9/receipt.json)
  - 2026-12-02 Harmony 宿主的可选 IM 切片已接通 `AppSession.im()`。两个本机 Node 宿主通过实际 Harmony NAPI、Auth、隔离 PG17 和 Wire2 WSS 在线互发两条，网络中断后补齐五条，历史序号一致，宿主退出后旧句柄失效。OHOS API 13 下 `arm64-v8a` 与 `x86_64` 均通过交叉链接。Harmony HAR、真机界面与物理双设备收发待验收。 [双宿主和双架构回执](../../../docs/gates/evidence/f7-local-harmony-wire2-2c714f4d/receipt.json)
  - 2026-12-02 Harmony demo 的实际私聊控制器通过严格 TypeScript 和四项生命周期用例。真 Auth、PG17 与 Wire2 复验双控制器私聊、断线补齐、历史和退出清理。 [控制器回执](../../../docs/gates/evidence/f7-local-harmony-demo-controller-b4819ed0/receipt.json)
  - 2026-12-02 Harmony ArkUI 增加配置导入、私聊界面、收发状态、断开恢复与退出。配置和控制器共七项本机用例通过，Harmony 系统签名调用和设备界面收发待验。 [演示文档](../../../examples/host-demo/harmony/README.md)
  - 2026-12-06 Android API 34 和 iOS 27.2 两个独立模拟器的演示界面，通过同一本机 Auth、Wire2 WSS 和 Docker PostgreSQL 在线互发两条。Android 断开后由 iOS 发送五条，重连按序补齐并核对历史、退出清理及服务端位置 1–7。Harmony NEXT 界面及物理双设备仍待验收。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-android-ios-im.md)
  - 2026-12-06 Chrome 实际 Dimina 界面与 macOS 上的 Harmony N-API 私聊控制器经独立网关互发两条。强制断开 Harmony TLS 连接后按序补齐五条，历史、PostgreSQL 位置和退出清理一致。Harmony NEXT HAP、ArkUI 与物理双设备仍待验收。 [跨端回执](../../../docs/gates/evidence/f7-local-harmony-web-standalone-20261206/receipt.json)
- [ ] 12.2 原生三端 demo 的 P2P 屏：发现、直连、发送与邮箱同步；依赖：f6 任务 10.1–10.5（P2P 客户端运行态）、f5 任务 8.3；验证：两台设备直连收发 E2E 用例通过
  - 2026-12-06 Android 演示界面和 iOS Swift 探针以回环 Iroh Relay 复验双向送达、邮箱重拉和确认，原直连链路也通过。Harmony 设备界面与实体双设备继续验收。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-06-f5-mobile-p2p-relay.md)
  - 2026-12-06 Android 演示界面与 iOS Swift 探针完成双模拟器发现、双向证书直连及 Android 离线邮箱确认。Harmony 设备界面和实体设备待验收。 [跨模拟器阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-android-ios-p2p.md)
  - 2026-12-02 修复锁定的 Darwin 依赖在 iOS 的编译失败。`aarch64-apple-ios-sim` 含 `p2p-iroh` 的原生静态库成功构建，应用会话、发现、监听和邮箱符号已核对。独立 IM 源码包的宿主与网关锁定依赖图通过。 [构建回执](../../../docs/gates/evidence/f7-local-ios-iroh-dependencies/receipt.json)
  - 2026-12-02 iOS P2P 屏使用匹配的 Iroh SDK 静态库通过 ARM64 iOS Simulator 27.2 Release 构建。同一 Swift 演示适配器在本机两个独立进程经真实签名 Auth、PG17、Wire2 WSS 和 Iroh 验证 1 KiB 直连、设备发现、离线邮箱入库及重启后同步和确认。iOS 模拟器 Iroh 界面收发及物理双设备待验。 [iOS Swift 回执](../../../docs/gates/evidence/f7-local-ios-p2p-demo/receipt.json)
  - 2026-12-02 Android 配置了可选 P2P 界面和真实 PG17／Wire2 探针。ARM64 AAR、APK 和 4 项输入测试通过，API 34 实际界面入口和未绑定门禁通过。首次复验中两个会话的凭据和 JWKS 请求均返回 200，`discover()` 成功，`listen()` 在登记端点前失败。 [Android 本机回执](../../../docs/gates/evidence/f7-local-android-p2p-b4819ed0/receipt.json)
  - 2026-12-02 Android 监听失败由实际应用进程中缺少 Android Context 导致。初始化后，同一 ARM64 AAR 的 API 34 本机合同通过证书监听、1 KiB 直连收发、设备事件、离线邮箱重放和确认。物理双设备及原生平台合并验收继续跟踪。 [Android RED/GREEN 回执](../../../docs/gates/evidence/f7-local-android-p2p-b4819ed0/receipt.json)
  - 2026-12-02 `02b463c0` 重建后的 Android APK 在 API 34 再次通过双会话直连和离线邮箱合同。设备安装摘要、AAR 原生条目和管理路径扫描已核对。 [主分支产物回执](../../../docs/gates/evidence/f7-local-android-p2p-final-apk-02b463c0/receipt.json)
  - 2026-12-02 Harmony 的原生 P2P SDK 和演示适配器分别使用两份真实宿主授权在本机回环验证。各轮均通过 1 KiB 直连、设备发现变化、离线邮箱入库、收件重放和显式确认。 [Harmony 本机回执](../../../docs/gates/evidence/f7-local-harmony-p2p-edf497f4/receipt.json)
  - 2026-12-02 iOS 27.2 发布配置 XCUITest 验证 P2P 页的导入入口。专用同一模拟器的两个独立 Swift 宿主通过回环 Iroh、真实 Auth、Wire2 WSS 和 PG17 验证 1 KiB 直连、离线入库和重启后确认。双账号界面收发和双物理设备待验。 [iOS 模拟器回执](../../../docs/gates/evidence/f7-local-ios-p2p-demo/receipt.json)
  - 2026-12-02 Harmony 的 `p2p-iroh` 完成 `arm64-v8a` 与 `x86_64` 的 OHOS Rust Release 和 NAPI 交叉链接。两份 ELF 均完成符号核对，并用于 Dimina 四模块工程源码装配。DevEco 打包、Harmony 界面与真实设备对待验。 [双架构回执](../../../docs/gates/evidence/f7-local-harmony-p2p-ohos-ead5442e/receipt.json)
  - 2026-12-06 Android API 34 本机接收界面用真实授权开启 Iroh 监听，读取 1 KiB 直连消息，重进页面后两次同步同一条 1 KiB 离线消息。界面确认后再次同步为空，Docker PostgreSQL 核实该条记录已删除。发送方通过原生 SDK 接入，原有双 SDK 合同仍通过。三端完整界面与双物理设备验收待完成。 [界面回执](../../../docs/gates/evidence/f7-local-android-p2p-receiver-ui/receipt.json)
  - 2026-12-06 Android API 34 的两个独立调试应用执行双界面验收。两个账号通过实际界面互相发现、分别连接，各发送一条不同的 1 KiB 密文并核对对端、trace 和载荷。接收方关闭后，发送界面刷新列表并显示离线投递回执。接收方重开确认后，Docker PostgreSQL 核实离线记录已删除。iOS、Harmony 完整界面及双物理设备待验。 [双界面回执](../../../docs/gates/evidence/f7-local-android-p2p-dual-ui/receipt.json)
  - 2026-12-06 iOS 27.2 同一模拟器上的两个独立应用 ID 通过 XCUITest 双向发现、连接和收发各 1 KiB 密文。接收界面逐字节核对载荷、trace 和对端。接收方退出后，原链路提交离线密文。重进页面后两次读取再显式确认，Docker PostgreSQL 确认记录已删除。Harmony 完整界面与两台物理设备直连仍待验。 [iOS 双界面回执](../../../docs/gates/evidence/f7-local-ios-p2p-dual-ui/receipt.json)
  - 2026-12-06 Harmony ArkUI 所用控制器经两个独立 macOS NAPI 进程、真实 Auth、Wire2、Iroh 和 Docker PostgreSQL 核对双向各 1 KiB 收发、端点失效、离线入库及重开后确认。修复切换设备失败后显示与发送目标不一致的问题。当前版本的 ARM64 和 x86_64 原生库已重新构建并装配四模块工程。ArkUI 渲染、HAR/HAP 打包和双物理设备直连待验。 [本机控制器回执](../../../docs/gates/evidence/f7-local-harmony-p2p-panel/receipt.json)
- [ ] 12.3 推送演示：demo 进入后台后收到离线消息推送（APNs / FCM / Harmony Push）；依赖：f5 任务 5.5、8.2；验证：三端各一次送达记录
  - 2026-12-06 iOS 演示接入通知权限、APNs 设备登记和普通私聊点击。iOS 27.2 模拟器进入后台后由网关确认 Wire2 连接关闭。通过 `simctl push` 注入持久化私聊引用，点击系统通知回到 IM 页，自动重连并读取位置 8–12 的五条离线消息。供应商真机送达仍待验收。 [本机点击回执](../../../docs/gates/evidence/f7-local-ios-im-notification-20261206/receipt.json)
  - 2026-12-06 Android 演示接入通知权限、FCM token 登记和更新回调。API 34 模拟器退到桌面后，网关确认在线账号从两个减为一个。点击本机通知栏中带有持久化私聊引用的通知，自动恢复连接并读取位置 8–12 的五条离线消息。PostgreSQL 核对位置 1–12。真实 FCM 送达和 Harmony 通知演示继续验收。 [本机点击回执](../../../docs/gates/evidence/f7-local-android-im-notification-20261206/receipt.json)
  - 2026-12-06 Harmony 演示接入通知授权、Push Kit token 登记和 Ability 通知参数。两份真实 N-API 宿主在本机验证后台断连、通知私聊引用解析和自动恢复，界面控制器读取位置 8–12 的五条消息，PostgreSQL 核对位置 1–12。系统通知栏及三端供应商实际送达仍待设备验收。 [本机控制器回执](../../../docs/gates/evidence/f7-local-harmony-im-notification-20261206/receipt.json)

## 13. F 退出联调（第 13–14 周，C2）

- [ ] 13.1 真机矩阵（Android API 26 / 34、iOS 16 / 18、Harmony NEXT、Chrome / Safari）跑 BR-01–BR-11、JS-01–JS-08、BD-02–BD-04；验证：矩阵报告全绿并归档
- [ ] 13.2 `grep -R "block_on" sdk/bindings-*/src` 与 BR-06 性能基线记录到性能基线文档；验证：零命中，基线文件已提交
  - 2026-12-06 WebKit 复测 `MPAuth.onEvent` 同步注册 p99 为 1.140 ms。将 WASM 订阅挂载延后到微任务后，Chrome 与 WebKit 的处理器 p99 分别为 0.010 ms 和 0.020 ms。16 项宿主单测及两个引擎各 8 项实际浏览器合同通过，包含 IM 凭据拒绝和溢出恢复。静态扫描零命中，Safari 应用及 Harmony NEXT ArkTS 线程继续验收。 [阶段快照](../../../docs/handoff/TASK-SNAPSHOT-2026-12-06-f7-web-deferred-stream.md)
  - 2026-12-06 专用 IM G2 新增 Chromium BR-06 门禁和日志归档。当前 WASM 在 Chrome 和 Playwright WebKit 上各对四条路径取样 1,000 次，最高 p99 分别为 0.150 ms 和 0.080 ms。2 ms 对照触发门禁，绑定静态扫描零命中。 [复验回执](../../../docs/gates/evidence/f7-local-web-br06-ci-20261206/receipt.json)
  - 2026-12-02 静态扫描零命中。Chrome 的真实 Dimina 主线程处理器对握手、发布元数据和票据拒绝各采集 256 次，p99 均为 0.1 ms。原生与 Safari 待验。 [基线与复验命令](../../../perf/baseline/sdk-bridge-br06.md)
  - 2026-12-02 补测 Chrome 真实 worker 的 `MPAuth.onEvent`。256 次建立订阅均核对首帧和取消，主线程同步注册 p99 为 0.2 ms。 [流式订阅基线](../../../perf/baseline/sdk-bridge-br06.md)
  - 2026-12-02 iOS 27.2 Release XCTest 经真实 Dimina 小程序采集 1,000 次握手，JavaScriptCore 线程处理器 p99 为 0.015792 ms，iOS 主线程回调 p99 为 0.023958 ms。物理 iOS 和其余平台门禁继续跟踪。 [iOS 回执](../../../docs/gates/evidence/f7-local-ios-br06/receipt.json)
  - 2026-12-02 Chrome 和 Playwright WebKit 各用真实 worker 对四个操作采集 1,000 次，四项 p99 均小于 1 ms。两端均通过 81 项目录及 IM 订阅拒绝和溢出恢复。实际 Safari 应用验收仍待开启 WebDriver。 [双引擎回执](../../../docs/gates/evidence/f7-local-web-bridge-1000/receipt.json)
  - 2026-12-02 Android 两个真实同步窗口的 p99 均小于 1 ms。原生处理器与主 Looper 回调的摘要已归档。其余平台与设备继续跟踪。 [BR-06 基线](../../../perf/baseline/sdk-bridge-br06.md#android-api-34)
  - 2026-12-06 Harmony 本机通过 Dimina 扩展分发器、N-API 和真实 Rust SDK 跑三轮，每轮握手成功与跨应用拒绝各采 1,000 次。处理器 p99 最高为 0.181083 ms，2 ms 同步等待对照被门禁拒绝。绑定源码扫描零命中。Harmony NEXT ArkTS 线程采样继续跟踪。 [回执](../../../docs/gates/evidence/f7-local-harmony-br06/receipt.json)
- [ ] 13.3 **G4 检查（第 14 周）**：示例小程序在四端经 `launch:check` 启动并完成桥往返；两宿主用户 IM 收发、推送送达、P2P 直连演示通过；验证：G4 评审记录附 E-HOST-01 / E-HOST-02 报告与演示录屏
