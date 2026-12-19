# F7 12.2 Android P2P 双界面收发

两个 Android 调试应用 ID 各使用独立的设备授权、进程和应用存储。两个界面分别发现、选择和连接对端，各发送一条不同的 1 KiB 密文。探针核对接收界面的完整密文、对端与 trace ID。关闭一个界面后，另一界面确认对端从发现列表消失，继续发送并显示离线邮箱回执。接收界面重开后两次取回同一条密文，确认后再次同步为空，Docker PostgreSQL 17.12 确认记录已删除。 [双界面回执](../gates/evidence/f7-local-android-p2p-dual-ui/receipt.json)

`--p2p-ui` 同时传入第二套 APK 时启用双界面合同。单接收界面和双 SDK 模式均复验通过。双界面分步启动，以应用监听回执控制前台窗口切换。 [运行方法](../../examples/host-demo/android/README.md#android-双界面回归) [并发启动修复](../bugfix/BugFix-20261206-f7-android-p2p-activity-order.md)

本轮使用一台 Android API 34 模拟器，Iroh 直连限制在回环，禁用公网中继和端口映射。F7 仍为 47/67。12.2 还需 iOS 与 Harmony 的完整界面以及两台物理设备直连验收。 [OpenSpec 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)
