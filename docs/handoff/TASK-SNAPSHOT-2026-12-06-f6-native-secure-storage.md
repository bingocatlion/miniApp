# F6 7.2 原生统一安全存储

Swift 和 Kotlin 宿主可在构建时安装 `SecureStorage`，按照设备命名空间与记录键访问 Keychain 或 Android Keystore。新旧宿主接口共用已发布的 `grants` 槽位。Swift SDK 发布 `KeychainSecureStorage`，两端宿主演示均改用统一入口。 [宿主接入](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用凭据存储)

- iOS 27.2 ARM64 模拟器运行真实 Swift UniFFI 和 Keychain。验证读回原始字节、覆盖、命名空间隔离、关闭保留和重开后按键删除。
- Android API 34 ARM64 模拟器通过 6 项 Keystore instrumentation，覆盖两个入口互通、写入缓冲区擦除、密文认证、中断写入时保留已提交记录及 SDK 退出隔离。Android Release Kotlin 编译通过。 [设备测试](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/KeystoreSecureStorageTest.kt)
- 纯宿主与标准 UniFFI 配置分别通过 100 项和 174 项测试，共享 C ABI 通过 24 项。macOS、Android 和 iOS 构建输出的标准 UDL 字节一致。 [回归记录](../bugfix/BugFix-20261206-native-secure-storage.md)

F6 当前完成 58/73。7.2 继续跟踪 Web 标准构建的旧 SDK 导出。实体设备与真实 Auth 冷启动续期仍按各自验收任务跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
