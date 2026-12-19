# Design

## Context

动机见 proposal.md。约束全部来自已冻结的 DD 与 dimina v1.8.0 源码核实（`docs/detailed-design/01-review-and-readiness.md` R26–R30、R43、R49）：

- ext 处理器签名四端均为 `(event, data, callback)`，拿不到 appId；Android 处理器为全局单例，Harmony 按 `DMPApp` 实例注册（`dimina/harmony/dimina/src/main/ets/DApp/DMPApp.ets:694`），Web 由 `container.registerExtModule` / `registerApi` 注册（`dimina/fe/packages/container-sdk/src/types.ts`，`MiniAppApiHandler` 的 `this` 为 `MiniApp` 实例）。
- `extOnBridge` 不传 data、订阅 `onFail` 不回 JS、`extOffBridge` 带回调会被当成新订阅（R29）。
- 清单由 dimina 原样 GET，失败时继续运行本地包（R26、R27）。
- 已核实的 dimina 签名见 `docs/detailed-design/sdk/bindings.md` §11（R49）。

本 change 在 f6 交付的 `mp-sdk-core` 骨架与 UniFFI / wasm 绑定之上，补齐桥路由、启动前置与 Harmony 绑定，并交付四端 demo 宿主与 `@mp/miniapp-sdk` 最小集。协议细节见 `docs/detailed-design/sdk/ext-bridge-protocol.md`，原生代码形态见 `sdk/bindings.md` §3–§6，JS 壳见 `sdk/miniapp-js-api.md`。

## Goals / Non-Goals

**Goals:**
- 桥协议的框架部分（握手、信封、票据、交叉校验、能力拦截、订阅、载荷与路径约束）在四端以同一份 Rust 路由实现，跨端 fixture 逐项相等。
- 启动前置（设备登记、清单令牌、`launch.check`、票据、离线缓存、卸载）四端可用。
- Harmony 绑定从零写到可在真机跑示例小程序。
- 为 f5 / f6 的 IM、P2P 端到端演示提供四端（P2P 为三端原生）宿主外壳。

**Non-Goals:**
- 各 ext 模块的业务事件（文件、媒体、Store、授权、受信请求等，MVP3）；F 中这些事件返回 `9012`、`details.reason="not_implemented"`。
- 原生 UI Kit（同意页、我的授权页）、`PlatformMediaProcessor` 原生实现（MVP3）。
- 修改 dimina 任何源码或向 dimina 提补丁（包括 iOS `public appId` 补丁）。
- Flutter / Dart 宿主（f6 负责 Dart 绑定，本 change 不做 Flutter demo）。

## Decisions

### D1. 桥路由与启动前置放在 Rust 内核，由 f7 实现
f6 提供 `MpSdk::bridge_invoke` / `bridge_subscribe` / `prepare_launch` / `verify_launch_ticket` 的导出签名与空实现（`sdk/mp-sdk-core.md` §5、`bindings.md` §2.1）；f7 实现 `mp-sdk-core/src/bridge/`（事件表、信封解析、票据表、能力拦截、订阅多路复用与背压）和 `updates/{manifest,launch}.rs`。
- 备选：每端在 Kotlin / Swift / ArkTS / TS 中各写一遍路由。否决：四份逻辑无法保证 `E-FX` 一致，且 Harmony 新写成本翻倍。
- 平台壳只负责：dimina 注册、线程切换、`DMPMap` / `JSONObject` 转换、把平台侧 appId 传进 Rust 做交叉校验。

### D2. 事件表由 fixture 生成，四端共用
`sdk/tests/bridge-fixtures/*.json` 是事件清单与请求 / 成功 / 失败样本的单一来源；构建时生成 Rust 事件表、Kotlin `BridgeEvents.ALL`、Swift / ArkTS / TS 常量。Android `registerAppIdProbes` 与 Web `registerApi` 交叉校验注册的限定事件名都来自此表。
- 备选：手写常量。否决：四端漂移不可检测。

### D3. 基座阶段未交付事件返回 9012
F 的事件表包含 bridge_version 1 的全部事件，但只有 `__hello`、`watch`、`unwatch`、`MPUpdate.getLaunchInfo` 有实现；其余事件经票据与能力校验后返回 `9012 SurfaceDisabled`、`details.reason="not_implemented"`。
- 备选：返回 `9013 BridgeEventUnknown`。否决：9013 语义是“宿主 bridge_version 无此事件”，会误导 JS 壳降级；9012 的“面未启用”语义正确，且 `mp.canIUse` 可据 `__hello` 结果预判。MVP3 交付业务后只需移除占位，不改协议。
- 校验顺序固定为：信封 → 票据 / 交叉校验 → 编译 feature（9012）→ 能力（3004）→ 处理器，保证安全检查先于“未实现”。
- `__hello` 从已编译的事件表和票据读取模块与应用能力，从宿主设备配置读取平台，并报告构建时契约版本。`MPUpdate.getLaunchInfo` 从当前票据读取 `launch.check` 已选中的版本及宿主启动场景。旧启动回执可继续启动，缺少版本字段时查询返回 9012。

### D4. 订阅绑定持有票据的容器
`onEvent` 注册时 data 为空。Android 将 `<Module>_onEvent` 注册为标准 API，通过 Dimina 提供的实际 Activity 和 appId 找到宿主准入票据。回调由该 Activity 的生命周期管理。iOS 的公开扩展回调没有容器身份，宿主为每次准入生成私有 `__mpStream`，JS 使用 `onEvent_<标识>` 注册，只能关联签发该标识的 SDK 实例、启动票据和规范 appId。关闭启动时删除该路由，Dimina 负责取消原生监听。Harmony 用注册闭包的 appId 解析本次票据。
- 文件、媒体和原生 P2P 的订阅控制复用同一注册、取消与终止逻辑。文件和媒体校验 `task_id`。这些模块的事件由业务处理器产生，尚无事件时订阅等待，票据关闭、到期或解除绑定时发送 `end`。
- Web 容器的扩展模块表由同一 `AppManager` 共享。`MPUpdate_onEvent` 经 dimina `apis` 优先路由，读取 `this.appId`，并用宿主 `launchFor(this)` 解析该 `MiniApp` 的票据。扩展处理器返回取消函数后，经微任务把同一 App 和票据交给 WASM 挂载订阅。dimina 可在挂载前阻止注册，也可在挂载后取消并释放句柄。WASM 错误仍通过原调用的失败回调返回。
- 备选：在 `onEvent` 中推送全部 sub 由 JS 过滤。否决：跨小程序泄漏事件。

### D5. 各端启动接口按 R49 核实签名，不照搬 DD 示意代码
- Android：`Dimina.startMiniProgram(Activity, MiniProgram)`，`MiniProgram.path = "<entry>?__mpt=<T>"`，`updateManifestUrl` 为清单 URL。
- iOS：清单 URL 写 `DMPAppConfig.updateManifestUrl`，经 `DMPAppManager.appWithConfig(appConfig:)` 取 `DMPApp`，`DMPLaunchConfig.query = ["__mpt": T]` 后 `await app.launch(launchConfig:)`。`bindings.md` §4 示意代码中的 `DMPLaunchConfig(appId:manifestUrl:)` 与 `DMPAppManager.launch(_:from:)` 在 dimina 源码中不存在，以 §11 已核实签名为准（不属契约冲突：契约只规定票据经 `DMPLaunchConfig.query` 传递）。
- Harmony：`DMPAppConfig.updateManifestUrl` + `DMPLaunchConfig.query`（`DMPMap`），卸载经串行队列调用 `DMPAppManager.uninstallMiniProgram`。
- Web：dimina Web 容器的 `openApp` 不接收清单 URL，而是由宿主拉清单得到 `resourceBaseUrl`（`webBaseUrl`，R30，见 `dimina/fe/packages/container/src/services/index.js`）。`@mp/host-web` 自行 GET 清单 URL（同样只带 `mt`、`lang`），再 `openApp({appId, path: "<entry>?__mpt=<T>", resourceBaseUrl})`。这是宿主代码而非 SDK 内核自取清单，不违反“SDK 不自取清单”。Web 容器无卸载接口，`action=uninstall` 时只拒绝启动并清除宿主记录的 `dimina:manifest:<appId>`。
- Web 交叉校验的 `registerApi` 必须在 `openApp` 之前注册（容器选项 `apis`），否则不在逻辑层 `wx` 可枚举键中。
- Web 宿主在读取 `webBaseUrl` 后登记当前容器票据，再调用 `openApp`。dimina 会复用同 appId 的视图，换票时先销毁旧视图。新视图用 dimina 扩展订阅的销毁回调撤销票据。票据只通过 `openApp` 的 query 进入小程序，宿主启动入口关闭 dimina 的地址栏和分享链接同步。

### D6. Harmony：每请求 TSFN + 全局 req_id 表
NAPI 层用一个全局 `napi_threadsafe_function` 加 `req_id → napi_deferred` 表，订阅另用 `sub_id → napi_ref` 表；比“每个 Promise 一个 TSFN”少建销毁开销，且 `mp_result_cb` 恰好一次的语义天然落在表删除上。Port 回调用 `napi_tsfn_blocking` + `std::promise`，Rust 侧在调用前断言当前线程属于 blocking 池（BD-04）。C ABI 与 Dart 共用 `sdk/c-abi-core/`（`bindings.md` §7），参考 `agent-code-platform/sdk/bindings-ffi/src/dart_c_abi.rs`。
- 备选：使用 ohos-rs / napi-rs 直接从 Rust 写 NAPI。否决：DD D10 已定 C ABI → NAPI 自研；C ABI 还要给 Dart 复用。

### D7. Harmony 卸载串行化放在 ArkTS 包装层
`@mp/sdk-dimina` 维护一个 Promise 链队列，所有 `installMiniProgram` / `uninstallMiniProgram` 调用入队顺序执行。dimina 的互斥标志是进程级的，只能在宿主侧排队；放 Rust 侧需要额外 Port 往返，没有收益。

### D8. demo 宿主独立于 dimina 示例工程
新建 `examples/host-demo/{android,ios,harmony,web}`，以二进制 / 包依赖方式引用 dimina v1.8.0（Android JitPack、iOS SwiftPM、Harmony har、Web `@dimina/fe-container-sdk`），不在 dimina 仓库内改动 demo。每个 demo 有三屏：示例小程序启动（含下架演示）、IM 收发（`AppSession.im()`，f6）、P2P 直连（原生三端，`AppSession.p2p()`）。IM / P2P 演示走强类型 API，不经桥，避免依赖 MVP3 的 `MPIM` 业务事件。

Web demo 可以接入指定的分发来源和演示 Host Key。分发面按设计未开启跨域访问，回环 demo 服务在同一来源提供网页和四个启动相关的分发入口。浏览器仍由 WASM SDK 签名，转发保持请求路径、参数和 body 的原始字节，资源地址取真实清单。 [配置方式](../../../examples/host-demo/web/README.md)

配置 Wire2 应用引用后，Web demo 启用私聊屏。回环服务将用于设备会话、应用授权和 IM 凭据的指定 POST 请求转发到配置的 Auth 来源。界面使用本次 Dimina 启动票据绑定用户并调用 `AppSession.im()`。重新连接沿用启动票据、消息订阅和当前会话。 [Web IM 用法](../../../examples/host-demo/web/README.md#web-宿主私聊)

Android P2P 本机双界面验收在同一模拟器安装两个调试应用 ID，各自使用应用私有配置和 SDK 存储。测试按账号角色把真实 Auth 与 Wire2 夹具分发到对应进程，经原生界面执行发现、连接、收发和确认。回环 Iroh 制品只用于本机验收，两台物理设备的直连验收按 12.2 单独记录。

iOS 双界面验收同样使用两个独立应用 ID。单个 XCUITest 依次激活当前操作的应用，凭据由回环夹具按角色在内存交接。两个应用各持有自己的 Keychain 访问组和运行目录。生产导入继续使用系统文件选择器。

iOS 演示从宿主窗口的生命周期暂停后台 IM 连接，并由 `UNUserNotificationCenterDelegate` 接收通知点击。通知载荷仅用于定位会话，实际授权、差量补齐和历史读取由当前绑定的 IM 客户端完成。APNs 环境随设备签名配置选择。模拟器合同通过系统通知服务注入相同路由字段，真机送达由 12.3 验收。

Android 演示在用户开启系统通知后启动 FCM token 获取和更新回调，由绑定的 IM 会话登记当前设备。整个应用进入后台时暂停 Wire2，前台 Activity 切换沿用连接。后台 `notification + data` 由系统展示，用户点击后，启动 Activity 仅向私有 IM Activity 转交 `session_ref`。SDK 在完成重连与同步后验证引用并读取当前账号可见的历史。

Harmony 演示从通知授权和 Push Kit 获取 token，使用当前应用绑定登记。单实例 `EntryAbility` 在冷启动和已有实例收到通知时读取 `Want.parameters`，仅传递合法形状的私聊引用。Ability 进入后台暂停 Wire2，用户点击后恢复并等待 SDK 同步，再解析会话和加载历史。若进程重建，演示在当次重新导入测试配置后处理待打开引用。 [Push Kit 点击数据](https://developer.huawei.com/consumer/en/doc/HarmonyOS-Guides/push-send-alert/)

Harmony 的 P2P 界面通过会话控制器映射实际 SDK 操作和界面快照。发现行按端点更新，页面退出后丢弃未完成操作的界面结果。两份真实 NAPI 会话在本机运行同一控制器，验证双向收发、离线投递及确认。ArkUI 渲染、HAR/HAP 构建和物理设备仍以设备验收为准。

### D9. JS 壳只交付最小集
`@mp/miniapp-sdk` 在 F 交付 `bridge.ts`、`case.ts`、`errors.ts`、`compat.ts`、`capability.ts`、`index.ts`（`mp.ready` / `env` / `canIUse`）和 `wx-compat.ts` 骨架；各模块 facade（`file.ts` 等）只放类型与调用转发，业务结果依赖宿主（F 中为 9012）。体积门禁按 `miniapp-js-api.md` §1（核心 ≤ 8 KB gzip）。

## Risks / Trade-offs

- [Harmony 真机与 NEXT SDK 版本可用性] → 第 1 周申请真机与开发者账号；G3 前只要求模拟器（x86_64）hello 级可调，真机验证放第 11–13 周；HarmonyOS API 12 为最低基线。
- [依赖 f6 的绑定节奏，第 1–6 周 f6 尚未出可用内核] → f7 前 6 周先做不依赖内核的部分：fixture、JS 壳、C ABI 头与 NAPI 骨架（以 mock C 实现联调）、demo 宿主外壳与 dimina 集成；第 7 周起接入真实内核。
- [依赖 f3 的 `launch.check` 与种子在第 8–10 周才就绪] → 第 7–10 周用基于 fixture 的本地 mock 分发服务（同一 JSON 样本）开发；G3 后切 staging。
- [Android `registerApi` 交叉校验依赖 dimina 路由顺序“标准 API 先于 ext”] → 用 BR-02 / BD-03 用例锁定行为；dimina 升级时版本区间检查给出 warn。
- [iOS 只靠票据，同宿主恶意小程序无法伪造他人票据但若票据泄漏则无交叉校验兜底] → 票据只出现在各自启动 query、24h 过期、容器销毁即作废、日志脱敏；接受该残余风险（DD R28）。
- [Web 宿主自取清单与 SDK“不自取清单”表述易混淆] → 在 `@mp/host-web` README 与代码注释中说明这是代替 dimina 原生端的清单拉取，内核不读取清单内容做决策。
- [9012 占位在 MVP3 被遗忘] → 占位集中在事件表的 `not_implemented` 标记，生成覆盖率报告进 CI，MVP3 以报告清零为验收。

## Migration Plan

全新代码，无存量迁移。发布顺序：`@mp/miniapp-sdk`（npm，私有 registry）→ `mp-sdk-dimina` 四端预发布版（0.x）→ demo 宿主内部分发。回滚：demo 宿主固定依赖版本，出现问题回退到上一预发布版本；dimina 版本固定 v1.8.0。

## Open Questions

- Harmony `@mp/sdk-dimina` 发布到公共 ohpm 还是私有仓库：只影响发布任务的目标地址，F 期间先用本地 har 引用。
