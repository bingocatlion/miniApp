# BF-20261129-45 · UniFFI 文件管理器初始化

## 复现

宿主 Tokio 任务创建文件管理器，旧构造器尝试同步等待缓存初始化并触发 panic。

## 修复

原生 UniFFI 使用异步 `FileManager.create` 打开文件缓存，`SdkClient.getFileManager` 等待同一条初始化路径。文件管理器继承文件客户端和认证对象使用的实例执行器。Dart 的构造保留原有 C ABI，Swift 和 Kotlin 示例与设备测试切换到异步工厂。

## 验证

回归在宿主异步任务内创建独立文件句柄，验证初始诊断为空。两实例回归验证派生文件句柄与认证句柄复用本实例执行器，同时验证另一实例关闭后本实例继续工作。 [文件初始化](../../sdk/bindings-ffi/src/file.rs) [执行器归属](../../sdk/bindings-ffi/src/helpers.rs)
