# BF-20261203-F6-FFI-02 原生平台绑定迁移集成客户端入口

启用 IM 后，UniFFI 同时生成平台应用会话、上游 `SdkClient` 及 `create_client`。Android 发布检查只验证声明的 Kotlin JNI 符号是否存在，混入旧构造入口的库也能通过。

原生平台应用从 `MpSdkBuilder` 和 `MpSdk.bindApp` 获取 `AppSession` 后访问 IM。Cargo 默认构建精简宿主，Android 和 Apple SDK 打包显式启用 IM。上游示例及旧 Dart 动态库通过 `legacy-client` 启用集成客户端。C ABI 负责旧版兼容，平台绑定与旧 Dart 脚本分别绑定自己的产物配置。

回归覆盖 UDL 特性组合、真实 Swift 和 Kotlin 生成、Android AAR 中的 Kotlin 类和原生符号，以及 Apple XCFramework 与 SwiftPM 测试。AAR 校验在 Kotlin 类或本地库出现旧构造入口时拒绝该产物。 [验收回执](../gates/evidence/f6-local-native-platform-client/receipt.json)

较早的文件与消息适配仍使用 `AuthManager`，应用级 `AuthClient`、`StoreClient` 的强类型门面及旧适配迁移留在 F6 7.2。
