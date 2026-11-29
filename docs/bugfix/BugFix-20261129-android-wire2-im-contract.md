# BF-20261129-97 · Android 双宿主 Wire2 V2 实库合同

API 34 模拟器运行探针时，桌面用的 Ed25519 `KeyFactory` 返回 `NoSuchAlgorithmException`。Android 测试 APK 改用独立的 Bouncy Castle 签名回调，桌面仍用 JDK 签名。两个环境共用同一套 Kotlin 命令和断言。Android 测试监听器顺序接收两个控制连接，各 SDK 实例独立执行。

本机 Auth、PostgreSQL 17 和 WSS 接入两个 Android SDK 实例。设备证明通过签发校验。两端各发一条私聊。网关切断收件端 TCP，在线端继续发送五条。收件端重连后，原订阅按序收齐五条，历史页的位置一致。退出后的原句柄读取被拒绝。

最终 Android 复跑回执为 `BOUND_ANDROID_IM_PASS hosts=2 online=2 offline=5 history=5`。Kotlin JVM 同合同复跑通过。ADB 转发和反向映射随运行结束清理。预发、移动宿主演示和真机推送继续由 F5 与 F6 验收。 [运行方式](../detailed-design/sdk/bindings.md#android-私聊实库合同)

PostgreSQL 默认合同通过 22 项。Android 默认设备套件通过 15 项，Debug 和 Release 单测各通过 53 项。Android 的三个套件各因缺少同一演示视频夹具跳过一项。
