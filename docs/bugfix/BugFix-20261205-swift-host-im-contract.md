# Swift 宿主演示私聊验收入口

iOS 演示和 SDK 综合探针使用相同的 `SWIFT_IM_*` 消息帧。开发者 OAuth 和 Store 用例接入 SDK 综合探针后，共享入口也开始要求演示客户端发送 `SWIFT_IM_DEVELOPER_AUTH` 和 `SWIFT_IM_STORE`。用演示探针复跑原入口，测试在等待 `SWIFT_IM_DEVELOPER_AUTH` 时退出。

演示探针现使用 `should_reconnect_bound_swift_host_demo_im_over_wss`，命令行演示与 XCUITest 夹具均选择该入口。SDK 综合探针继续校验授权签发、撤销和 Store 关闭。两个入口共用平台凭据交换、真实 Wire2 链接、实时事件投递、断线补齐及登出约束。 [演示复验命令](../../examples/host-demo/ios/README.md#私聊验证)

回归增加了服务端持久化位置比对。测试按租户、宿主与会话读取 `ab_im.im_messages`，再逐一比对发送回执、在线回调及历史页覆盖的消息位置。本机 PG17.12 演示回执为 `rows=7 first=1 last=7`。两名宿主在线互发两条，一端断开后由另一端继续提交五条，重连后按顺序补齐。 [回归入口](../../crates/mp-server/tests/im_platform_device_id_postgres_test.rs)

iPhone 17e 的首次界面验收已写入首条消息，但辅助功能快照显示消息区在可视窗口下方，原用例直接查找尚未出现的列表行。XCUITest 现在先滚动会话表单，再核对实际收到的文本和消息位置。沿用同一 SDK 制品复测通过，界面收一条、发一条，再为断线对端发送五条。 [界面回归](../../examples/host-demo/ios/NetworkUITests/BoundImUITests.swift)
