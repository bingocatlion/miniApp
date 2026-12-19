# BF-20261129-29 · UniFFI 异步认证

## 复现

在宿主 Tokio 任务中初始化绑定认证对象，旧实现同步进入 Tokio，报 `Cannot start a runtime from within a runtime`。

## 修复

认证构造、登录、票据恢复、刷新、登出及状态查询提供异步接口。UniFFI 0.28 的 Kotlin 生成器需要具名异步构造器，因此两端都提供 `AuthManager.create`。同步构造保留为无网络连接的本地配置。

需要网络的操作提交到所属实例，等待操作结果，在外部 future 取消时停止未完成的工作。Dart 的兼容 C ABI 保留原签名。Swift 示例使用 `Task` 等待认证操作并在进行中禁止重复提交。

## 验证

Rust 异步宿主可创建管理器并恢复票据，取消外部 future 时验证实例停止该工作。原生 IM/P2P 绑定通过 153 项，核心认证通过 10 项，覆盖无效令牌映射、回环登录及登出错误后的状态。 [认证回归](../../sdk/bindings-ffi/src/auth.rs)

Swift 和 Kotlin 生成文件更新了认证接口及对应的校验值。Swift 通过 Rust 静态库实测创建、凭据恢复和状态查询。iOS 示例及 Android 测试源码分别通过启用 P2P 的类型检查和编译，真实后端登出用例继续使用现有验收环境。 [Swift 示例](../../sdk/platforms/ios/Tests/MpSdkTests/RealBackendDifferenceHarnessTests.swift) [Kotlin 示例](../../sdk/platforms/android/src/androidTestLegacy/kotlin/co/mp/sdk/RealBackendPublicLogoutInstrumentedTest.kt)
