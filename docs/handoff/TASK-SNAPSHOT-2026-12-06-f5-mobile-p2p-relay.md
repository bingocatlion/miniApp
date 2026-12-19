# F5 Android 与 iOS 本机 P2P 中继

Android API 34 ARM64 演示和 iOS 27.2 ARM64 Swift 探针用两份真实宿主授权绑定 SDK。两端通过本机 Auth、Wire2 和 Docker PostgreSQL 登记设备证书。Iroh Relay 0.98.0 全程在回环运行，验收脚本逐次核对登记的端点只含指定中继地址。两个端点通过中继各送达一条 1 KiB 消息，并核对发送方身份、应用 trace ID 和载荷。

Android 退线后有一条 1 KiB 消息进入邮箱。重启后，同设备两次读取同一条记录，显式确认后再次同步为空，PostgreSQL 中对应记录归零。Rust 联调和 Android 仪器测试各通过一项。原回环 UDP 直连探针先复跑通过，也验证了双向收发及离线邮箱确认。 [运行回执](../gates/evidence/f5-local-mobile-p2p-relay-20261206/receipt.json)

采集代理记录了 56,491 字节，含两条有数据的 WebSocket 流和一条重连流，共 91 个未掩码二进制帧。捕获的帧中找不到两条合成载荷标记或应用 trace ID。三份原始文件的 SHA-256 和帧解析结果均已复验。测试结束后回收了临时 APK、ADB 映射和 Docker 容器。 [采集回执与文件指纹](../gates/evidence/f5-local-mobile-p2p-relay-20261206/relay-capture.json)

本轮从 `70d6371a` 导出临时源码，使用单中继补丁和隔离的 Android 调试包。Android 打包在临时工作树中选用已有的 Gradle 依赖版本，生产依赖仍以仓库锁定配置为准。F5 8.3 与 F6 12.3 仍需实体设备验收，F7 12.2 还需 Harmony 设备界面验收。 [双端复跑方法](../../examples/host-demo/android/README.md#跨模拟器中继验证)
