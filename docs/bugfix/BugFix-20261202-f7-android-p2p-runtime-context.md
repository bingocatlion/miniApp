# BF-20261202-F7-ANDROID-05 · Android P2P 运行时初始化

两个 Android 绑定会话均通过真实 Wire2 完成设备发现，凭据和 JWKS 也返回 HTTP 200。旧演示调用 `listen()` 时，两次在实际应用进程触发 `android context was not initialized`。没有 JVM 的独立 ARM64 探针提供了辅助证据，同样错误分别出现在应用 UID 和 shell UID 的 Iroh 启动实验中。

Iroh 启动时读取 Android DNS。宿主演示直接用生成的 Kotlin 绑定创建 SDK，漏掉了现有 JNI 初始化。原生监听任务触发 panic 后，等待端通过关闭的单次回执通道得到网络错误。

演示在建立原生会话前，串行调用 `MpAndroidRuntime.initialize(applicationContext)`。该入口持有进程级 JVM 和应用 Context。SDK AAR 与设备签名、证书和传输流程复用原样。

同一 AAR 组装的新 APK 在 API 34 ARM64 模拟器通过真实 PG17、Auth 和 Wire2 合同。两个绑定会话完成端点发现和失效事件，直连收发 1 KiB，离线邮箱写入 1 KiB，重启后重放并确认。Android 仪器测试和服务端合同各通过 1 项，Base64 JVM 测试通过 4 项。 [本机回执](../gates/evidence/f7-local-android-p2p-b4819ed0/receipt.json)
