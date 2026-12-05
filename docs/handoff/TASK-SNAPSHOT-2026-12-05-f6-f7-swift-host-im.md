# 双宿主 Swift 私聊本机复验

F6 12.1 与 F7 12.1 共用一条服务端消息链路。平台凭据服务校验设备签名，两个宿主使用不同账号建立 Wire2 连接。实时事件投递走协议网关，重连后的差量和历史读取与 PostgreSQL 里的持久记录核对。

SDK 综合探针和 iOS 演示探针各有验收入口。两份 macOS 探针使用同一轮生成的 Swift 绑定和 Rust 静态库。演示侧复用 `HostImSession`，该适配器也供 SwiftUI 界面调用。 [入口与复验命令](../../examples/host-demo/ios/README.md#私聊验证)

本机 Docker PostgreSQL 17.12、真实 OAuth 凭据服务与回环 TLS WebSocket 上，Rust 原生宿主合同、Swift 演示合同及 Swift SDK 综合合同各通过一项。两份 Swift 合同各确认在线互发两条、断线期间提交五条、重连补齐五条、历史位置一致以及登出后旧句柄被拒绝。服务端 `ab_im.im_messages` 各返回位置 1–7。综合合同另通过四份开发者授权回执、一项撤销及退出后的 Store 关闭。 [回归缘由](../bugfix/BugFix-20261205-swift-host-im-contract.md)

首次 iOS 界面验收显示消息区在屏幕下方，未实例化要查找的文本行。让测试滚动到消息区后，iPhone 17e 模拟器的 XCUITest 通过。测试从界面收到一条并发回一条，断线期间再输入五条。原生对端重连后核对回调和历史页。服务端再次核对七条持久记录与位置 1–7。 [界面测试](../../examples/host-demo/ios/NetworkUITests/BoundImUITests.swift)

从当前源码重新构建 `aarch64-apple-ios-sim` SDK，以同一静态库链接演示 App 与独立 Swift 对端。iOS 27.2 的 `xcresult` 确认 1 项通过，耗时 39.696 秒。回环后端再次返回 2 条在线消息、5 条离线补齐与 7 条持久记录。 [机器回执](../gates/evidence/f7-local-ios-host-im-20261205/receipt.json)

分发启动与设备登记由联调夹具供给，凭据交换使用真实 Auth。F7 11.1 仍跟踪四端分发接入，F7 12.1 仍跟踪四端界面和双设备验收。 [F6 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md) [F7 清单](../../openspec/changes/f7-host-integration-harmony/tasks.md)

在本机 Docker PostgreSQL 上设置 `TEST_DATABASE_URL`，按演示文档生成两个 Swift 探针，将路径分别放入 `MP_TEST_F6_IM_SWIFT` 和 `MP_TEST_F7_IM_SWIFT_DEMO` 后运行以下合同。界面测试仍由演示文档中的 `fixture.py --run` 启动。 [构建说明](../../examples/host-demo/ios/README.md#模拟器界面收发合同)

```sh
cargo test --locked -p mp-server --no-default-features \
  --features miniapp-distribution,miniapp-sdk-oauth,im \
  --test im_platform_device_id_postgres_test -- \
  --exact --include-ignored --test-threads=1 --nocapture \
  should_reconnect_bound_native_im_over_wss \
  should_reconnect_bound_swift_host_demo_im_over_wss \
  should_reconnect_bound_swift_im_over_wss
```
