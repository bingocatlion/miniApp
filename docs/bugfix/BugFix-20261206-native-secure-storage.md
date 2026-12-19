# 原生统一安全存储端口

原生绑定此前只有按命名空间操作整份刷新记录的 `PlatformSecureCredentialStore`。现在可通过 `setSecureStorage` 注入接受 `(namespace, key)` 的存储。SDK 为刷新记录使用固定键 `grants`，与共享 C ABI 一致。两个入口共用同一个凭据库和工作线程序列化路径。 [原生构建器和示例](../detailed-design/sdk/bindings.md#swift-和-kotlin-的应用凭据存储)

Swift SDK 提供 `KeychainSecureStorage`，原有刷新记录继续使用 `co.mp.sdk.app-refresh` 服务。Android 在原有 Keystore 后端与 `grants` 文件中保存同一份值。旧 Swift Keychain 实现用字符串构造 `StorageError`，更新后传递结构化错误 9020，省略系统查询和底层错误详情。 [Swift 实现](../../sdk/platforms/ios/Sources/MpSdk/KeychainSecureStorage.swift) [Kotlin 实现](../../sdk/platforms/android/src/main/kotlin/co/mp/sdk/AndroidSecureCredentialStore.kt)

iOS 模拟器本地探针通过 `__TEXT` 中由 Xcode 生成的模拟器 entitlement 访问测试应用的 Keychain。直接将 entitlement 写入临时应用的 ad hoc 签名会被系统拒绝启动。运行通过后确认 Swift UniFFI 与实际 Keychain 执行原槽位读回和替换，普通关闭保留，退出仅删除刷新记录。Android 回归借助 Android API 34 系统 Keystore 核对同一行为及写入缓冲区擦除。 [Android instrumentation](../../sdk/platforms/android/src/androidTest/kotlin/co/mp/sdk/KeystoreSecureStorageTest.kt)
