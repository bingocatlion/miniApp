# F6 原生账号绑定错误码

`bindNativeApp` 是 Swift 与 Kotlin 可信宿主接入原生账号界面的绑定入口。它与现有 `bindApp` 共享 UniFFI 执行器和 Rust SDK 的票据验证、设备证明及会话绑定。通过 `NativeAccountError` 分别报告 9011（需要登录）和 1302（票据无效）。Kotlin 发布源码按原有 `animation,host,im` 接口配置重新生成，Swift 随库生成。 [原生宿主用法](../detailed-design/sdk/bindings.md#swift-和-kotlin-原生账号)

在 macOS 编译 Swift 与 Kotlin/JVM 探针并加载同一份 `host,rustls-tls` 原生库。两个探针通过本地 Docker PostgreSQL 17、Redis、实际 `mp-server` 和回环邮件网关验证四个步骤。无效票据返回 1302。有效未登录票据返回 9011。用户注册后用同一票据取得已认证应用会话。退出后旧会话失效，原票据返回 1302。服务端隔离数据库仍核对两枚验证码已消费及六份设备会话已撤销。 [联调夹具及复现方法](TASK-SNAPSHOT-2026-12-03-f6-ffi-native-live.md)

F6 4.7 继续跟踪原生登录界面集成、其他语言绑定及移动端验收。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)

UniFFI 宿主合同 4 项全部通过，Swift 和 Kotlin/JVM 各复跑 14 个回环请求。Android `testReleaseUnitTest` 使用本地 Gradle 缓存编译更新后的接口，53 项通过、1 项沿用跳过，零失败。
