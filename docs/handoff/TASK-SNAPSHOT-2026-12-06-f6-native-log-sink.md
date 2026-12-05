# F6 7.2 原生实例日志

Swift 和 Kotlin 宿主可在构建前选定日志级别，安装 `SdkLogSink`，并开启 SDK 存储根内的纯文本或 JSONL 文件。回调和文件复用同一份脱敏消息。实例日志线程有界排队，SDK 关闭后异步交付已接收的记录。现有进程日志入口可继续用于兼容调用。 [宿主示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的实例日志)

本机 Rust 合同覆盖两个实例的级别过滤、日志文件脱敏、符号链接拒绝和借用运行时的应用作用域。签名请求回归先运行无日志实例，再验证启用日志的实例取得应用 ID、请求 ID，且设备凭据未出现在输出中。开启群组与 P2P 的内核通过 1,134 项单测、54 项设备会话测试和 6 项基础服务测试。7 项沿用既有忽略设置。 [问题与回归](../bugfix/BugFix-20261206-native-log-sink.md)

无 IM 与标准 UniFFI 配置分别通过 98 项和 172 项测试。Swift 与 Kotlin/JVM 链接本机原生库，验证启动回调、JSONL 回读和停止回调。Kotlin/JVM 动态库由 Xcode 从同次静态库重链，导出符号与原产物一致。Android Release Kotlin 编译及 WASM host + IndexedDB 编译通过。移动设备上的日志交付属于后续设备验收。

F6 当前完成 58/73，7.2 继续跟踪统一 `SecureStorage` 等宿主端口。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
