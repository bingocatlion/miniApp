# F7 12.2 Android P2P 接收界面

Android API 34 的演示界面使用真实设备授权绑定并开启 Iroh 监听。发送方通过生成的 Kotlin SDK 绑定发出 1 KiB 密文，探针核对接收界面显示的完整密文、发送端和 trace ID。关闭接收页面后，发送端将另一条 1 KiB 密文投递到设备邮箱。重新进入页面后，两次同步均显示同一条记录。探针点击确认后再次同步为空，Docker PostgreSQL 17.12 核实该条记录已删除。 [本机回执](../gates/evidence/f7-local-android-p2p-receiver-ui/receipt.json)

`--p2p-ui` 运行接收界面验收，原有 `--p2p` 模式复验双 SDK 会话的发现、端点失效、投递和邮箱合同。旧仪器 APK 因返回 SDK 对象而无法满足界面端点断言。新仪器 APK 在同一应用和模拟器上通过该断言与端到端收件流程。两个模式各通过 1 项 Rust 合同和 1 项 Android 仪器测试，载荷输入单测另通过 4 项。 [复验方法](../../examples/host-demo/android/README.md#本机-p2p-回归)

两个独立授权账号运行在同一台专用 Android 模拟器，Iroh 回环制品禁用了公网中继和端口映射。F7 仍为 47/67。12.2 还需覆盖发送方界面、iOS 和 Harmony 的完整 P2P 界面操作，以及两台物理设备的直连收发。 [OpenSpec 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)
