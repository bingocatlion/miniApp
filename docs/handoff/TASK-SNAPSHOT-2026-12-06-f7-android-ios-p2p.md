# Android 与 iOS 跨模拟器 P2P 验收

在 `40711f12` 上扩展本机 P2P 合同。Android API 34 演示界面和 iOS 27.2 Swift 探针各用独立宿主授权和设备私钥，经本机 Auth、Wire2 与 PostgreSQL 注册证书端点。隔离 UDP 转发仅连接两个模拟器的回环网络。SDK 在 Iroh QUIC 连接内完成设备证明和负载校验。 [运行入口](../../examples/host-demo/android/README.md#android-与-ios-跨模拟器-p2p)

- iOS 向 Android 发送 1 KiB，Android 界面核对发送端点、完整负载和 trace ID。Android 向 iOS 发送另一条 1 KiB，Swift 探针核对对应负载、发送端点和 trace ID。
- Android 关闭后，iOS 发送第三条 1 KiB。PostgreSQL 核对发送和接收设备、trace ID 以及完整邮箱负载。Android 重新启动后维持同一设备身份并使用新端点，两次同步返回同一邮箱项，确认后邮箱为空，数据库对应行数为 0。
- Rust 端到端合同和 Android instrumentation 各通过 1 项。夹具回收了临时数据库容器、Android TCP 和 UDP 映射及隔离 APK。两台模拟器及原应用仍在运行。 [验收回执](../gates/evidence/f7-local-android-ios-p2p-20261206/receipt.json)

本次复现了 Swift 命令行探针与新宿主配置的编译冲突，以及命令行进程访问应用 Keychain 时的 `9020`。探针更新了配置并使用进程内 SDK 存储。iOS 演示应用的默认存储继续使用 Keychain。Android UDP 子进程使用独立标准输入，确保 Rust 的接收命令始终交给应用探针。

单独执行现有的 Rust 端证书登记路径，在切换 JWKS 签发方公钥后的拒绝断言失败。现有二进制和新增跨模拟器步骤的二进制均复现此结果。该用例仍待诊断。

F5 8.3、F6 12.3 和 F7 12.2 保留实体设备验收。Android 和 iOS 的这次回执覆盖本机双模拟器。Harmony 仍需设备界面验收。 [F5 任务](../../openspec/changes/f5-im-p2p-runtime/tasks.md) [F6 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md) [F7 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)
