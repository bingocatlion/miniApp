# SDK 扩展桥 BR-06 主线程基线

2026-12-02 在 macOS 27.2.1（Apple M4 Pro、arm64）、Chrome 158.0.8127.38 和本机 Dimina worker 上测试。WASM 使用 `a5883176` 的 `host,single-threaded` 切片，完整 SHA-256 为 `dbcebe0b59191af73498e4515194d72140e46e86f76b1bb320d3b2d252bbc11c`。

| 小程序触发的操作 | 样本数 | p50（ms） | p95（ms） | p99（ms） |
|---|---:|---:|---:|---:|
| `MPAuth.__hello` 成功 | 256 | 0 | 0.1 | 0.1 |
| `MPUpdate.getLaunchInfo` 成功 | 256 | 0 | 0.1 | 0.1 |
| `MPUpdate.getLaunchInfo` 返回票据不匹配 1302 | 256 | 0 | 0.1 | 0.1 |
| `MPAuth.onEvent` 建立订阅 | 256 | 0.1 | 0.2 | 0.2 |

每项预热 32 次，按 8 批各 32 次采样。计时从浏览器主线程进入已注册的 `extModules` 处理器开始，到处理器返回为止，包含票据检查、参数序列化和启动 WASM 调用的同步耗时。计时窗口止于函数返回，后续异步回调、网络和 worker 消息传送各由原有契约覆盖。Chrome 计时器分辨率约 0.1 ms，表中的 0 表示计时器两个读数落在同一刻度。

订阅样本从真实 worker 执行 `MPAuth.watch` 和 `wx.extOnBridge`，核对返回的 `sub` 及序号为 1 的授权首帧，再执行 `MPAuth.unwatch`。专用夹具每次用 `wx.extOffBridge` 撤下测量回调，只统计 `MPAuth.onEvent` 的同步注册耗时。公开 JS SDK 仍由 BR-03 验证取消时没有 `extOffBridge` 调用。

复验使用 [Web 宿主桥接契约](../../sdk/platforms/web/browser/launch-contract.mjs) 所需的四个本地制品路径，设置 `MP_TEST_BRIDGE_PERF=1`。

```sh
MP_TEST_BRIDGE_PERF=1 node --test sdk/platforms/web/browser/launch-contract.mjs
node scripts/ci/sdk-static.mjs
```

Chrome 同批两项测试通过，事件目录 81 项，21 项经 Dimina worker，60 项直接经 WASM 宿主。静态扫描 `sdk/bindings-*/src` 中的 `block_on` 核实为零命中。

## Web 双引擎复验

同一套 WASM 和 Dimina 制品改为每项预热 32 次、取样 1,000 次。测量页通过本机回环服务开启跨源隔离。WebKit 27.2 的计时刻度由 1 ms 缩小至约 0.02 ms。复验使用 Chrome 158.0.8127.38。

| 小程序触发的操作 | Chrome p99（ms） | WebKit p99（ms） |
|---|---:|---:|
| `MPAuth.__hello` 成功 | 0.040 | 0.040 |
| `MPUpdate.getLaunchInfo` 成功 | 0.015 | 0.020 |
| `MPUpdate.getLaunchInfo` 返回 1302 | 0.020 | 0.020 |
| `MPAuth.onEvent` 建立订阅 | 0.160 | 0.100 |

两个引擎各通过四项浏览器用例，覆盖真实 Dimina 加载与票据销毁、81 项事件、IM 凭据拒绝及订阅溢出恢复。WebKit 使用本机 Playwright 构建。Safari 应用的 WebDriver 会话因远程自动化设置未启用而未启动，Safari 验收继续跟踪。 [双引擎回执](../../docs/gates/evidence/f7-local-web-bridge-1000/receipt.json)

### CI 构建复验

2026-12-06 用 `7d88d5c0` 的 `host,js,single-threaded` WASM 和关闭调试信息的 dev 配置复验。Chrome 158.0.8127.108 与 Playwright WebKit 27.2 各执行 81 项桥目录验证。四条路径仍各测量 1,000 次。

| 操作 | Chrome p99（ms） | WebKit p99（ms） |
| --- | ---: | ---: |
| `MPAuth.__hello` 成功 | 0.025 | 0.020 |
| `MPUpdate.getLaunchInfo` 成功 | 0.035 | 0.020 |
| `MPUpdate.getLaunchInfo` 返回 1302 | 0.010 | 0.020 |
| `MPAuth.onEvent` 建立订阅 | 0.150 | 0.080 |

握手处理器加入 2 ms 同步等待后，Chrome 的 p99 为 2.035 ms，门禁按预期失败。专用 IM G2 使用 Chromium 执行该合同并归档 TAP 日志。 [本次回执](../../docs/gates/evidence/f7-local-web-br06-ci-20261206/receipt.json) [CI 工作流](../../.github/workflows/im-g2.yml)

### Web 流挂载复验

2026-12-06 的同步挂载对照在 WebKit 27.2 测到 `MPAuth.onEvent` p99 为 1.140 ms，重跑为 0.580 ms。修复后由扩展处理器先返回取消函数，再在微任务中建立 WASM 订阅。每条路径仍先预热 32 次，再测量 1,000 个同步处理器样本。

| 操作 | Chrome 158 p99（ms） | WebKit 27.2 p99（ms） |
| --- | ---: | ---: |
| `MPAuth.__hello` 成功 | 0.065 | 0.040 |
| `MPUpdate.getLaunchInfo` 成功 | 0.055 | 0.040 |
| `MPUpdate.getLaunchInfo` 返回 1302 | 0.025 | 0.020 |
| `MPAuth.onEvent` 返回取消函数 | 0.010 | 0.020 |

计时范围仍为已注册处理器进入至返回。浏览器合同另行等待授权首帧，执行取消并核对 IM 凭据拒绝、积压溢出和恢复。两个引擎各通过 8 项合同。Safari 应用和 Harmony NEXT 实机的验收待补。 [结构化回执](../../docs/gates/evidence/f7-web-deferred-stream-20261206/receipt.json)

## iOS Simulator

2026-12-02 在 Apple M4 Pro、macOS 27.2.1、Xcode 27.2 与 iOS 27.2 iPhone 17e 模拟器运行 Release XCTest。宿主使用 DiminaKit v1.8.0 和 `32160e72` 构建的原生 Swift SDK。小程序通过本机分发夹具安装，真实 Dimina JavaScriptCore 运行时发起 `wx.extBridge`，1,032 次均收到成功握手。预热 32 次后使用单调时钟记录两处同步耗时。

| `MPAuth.__hello` 测量窗口 | 样本数 | iOS 主线程数 | p50（ms） | p95（ms） | p99（ms） | 最大（ms） |
|---|---:|---:|---:|---:|---:|---:|
| 原生扩展处理器进入到返回 | 1,000 | 0 | 0.006167 | 0.008792 | 0.015792 | 0.041792 |
| `MainActor` 回调进入到返回 | 1,000 | 1,000 | 0.009875 | 0.014125 | 0.023958 | 0.054750 |

Dimina 的 JavaScriptCore 服务线程调用已注册处理器，时间包含 `DMPMap` 序列化和派发 SDK 任务。SDK 在后台完成校验和握手，随后切回 iOS 主线程解析响应并交给 Dimina 回调。表中分别记录这两个同步窗口，异步执行、排队和小程序往返耗时在窗口之外。物理 iOS 设备和其余桥事件的时延继续跟踪。 [验收回执](../../docs/gates/evidence/f7-local-ios-br06/receipt.json) [XCTest 复验](../../examples/host-demo/ios/README.md#ios-桥耗时-br-06)

2026-12-03 在 iOS 27.2 iPhone 17 模拟器用启动订阅路由更新后的 Release 宿主复验。处理器和主线程回调各采样 1,000 次，p99 分别为 0.014583 ms 与 0.027584 ms。 [复验回执](../../docs/gates/evidence/f7-local-ios-bridge-stream-route/receipt.json)

同日在通过 iOS 全量桥接目录的 Release 制品复测，预热 32 次后每处记录 1,000 个样本。处理器 p99 为 0.012875 ms，主线程回调 p99 为 0.015666 ms。 [全量验收回执](../../docs/gates/evidence/f7-local-ios-bridge-catalog/receipt.json)

## Android API 34

2026-12-02 在 Apple M4 Pro、macOS 27.2.1 和 API 34 ARM64 模拟器运行 Debug 仪器测试。宿主使用 Dimina v1.8.0、`02b463c0` 构建的原生 SDK 和本机回环分发服务。真实 QuickJS worker 的 1,032 次 `wx.extBridge` 均收到正确握手，前 32 次用于预热。

| `MPAuth.__hello` 测量窗口 | 样本数 | 线程 | p50（ms） | p95（ms） | p99（ms） | 最大（ms） |
|---|---:|---|---:|---:|---:|---:|
| `BaseApiHandler.handleAction` | 1,000 | `JSThread-1` | 0.037000 | 0.124542 | 0.262875 | 2.882125 |
| `ExtCallback.onSuccess` | 1,000 | 主 Looper | 0.203583 | 0.514375 | 0.841667 | 7.629500 |

两个窗口通过 Debug 夹具在实际适配器方法的入口与返回处记录单调时钟。处理器窗口包含读取参数和派发 SDK 工作，回调窗口包含成功响应和完成通知交给 Dimina。回执分别核对了两个窗口的线程和样本数。对照 APK 完成同批 worker 调用，在缺少处理器样本的断言处失败。 [验收回执](../../docs/gates/evidence/f7-local-android-br06/receipt.json) [复验命令](../../examples/host-demo/android/README.md#android-桥耗时br-06)

2026-12-03 使用通过全量 Android 桥 `connectedCheck` 的同版 SDK 复测。1,000 个处理器样本的 p99 为 0.115792 ms，1,000 个主 Looper 回调的 p99 为 0.435834 ms。实体设备矩阵继续按 F7 13.1 跟踪。 [全量验收回执](../../docs/gates/evidence/f7-local-android-bridge-catalog/receipt.json)

## Harmony 本机 N-API

2026-12-06 在 Apple M4 Pro、macOS 27.2.1 和 Node 26.7.0 运行三轮。每轮经 Dimina 1.8.0 的实际扩展分发器、编译后的 Harmony 扩展包装、真实 N-API 和 Rust SDK 完成握手与跨应用票据拒绝。每条路径预热 32 次、测量 1,000 次。全部结果和完成回调按请求核对，回调均在处理器返回后进入 Node 主线程。

| `MPAuth.__hello` | 每轮样本 | 处理器 p99 范围（ms） | 回调 p99 范围（ms） | 处理器最大单样本（ms） |
|---|---:|---:|---:|---:|
| 已授权 | 1,000 | 0.008292–0.181083 | 0.001417–0.007375 | 2.887209 |
| 跨应用票据拒绝 1302 | 1,000 | 0.005917–0.164709 | 0.000500–0.006417 | 2.802000 |

处理器窗口从进入已注册的扩展处理器到返回，包含 DMPMap 序列化和发起 N-API 任务。回调窗口测量结果交给 Dimina 后的同步调用和完成通知。两处均使用单调时钟。加入 2 ms 同步等待的对照测得授权路径 p99 为 3.136750 ms，门禁按预期失败。绑定源码静态扫描零命中。Harmony NEXT 的 ArkTS 界面线程采样仍待验收。 [三轮回执](../../docs/gates/evidence/f7-local-harmony-br06/receipt.json) [复验命令](../../examples/host-demo/harmony/README.md#harmony-桥耗时-br-06)
