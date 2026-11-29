# BF-20261129-95 · Android AAR 的平台 IM 绑定

Android 的 Kotlin 测试在读取 `MpSdkBuilder` 时复现 `ClassNotFoundException`。旧构建未启用 `host`，生成命令读取的是未过滤的 UDL。发布 POM 的坐标也仍为 `co.mp:sdk-android:0.1.0`。

Android 原生库启用 `android,host,im,animation`。脚本用 NDK 工具链直接调用 Cargo，从构建事件取得本次过滤后的 `api.udl`，生成 Kotlin。若三个 ABI 的 UDL 不一致，打包会失败。Gradle 按本次请求的 ABI 生成 AAR，发布坐标为 `co.mp:mp-sdk:0.1.0`。

NDK 27.2 与 JDK 17 构建成功。AAR 只包含 `arm64-v8a`，ELF 的 LOAD 段对齐到 16 KiB。Kotlin 声明的 1,097 个 UniFFI 符号均由包内 ELF 导出。Gradle 通过 53 项，1 项因缺少原有演示视频夹具而跳过。新增回归验证 `build`、`bindApp` 和 `im` 的 suspend 签名。发布 POM 通过坐标检查。

本地使用 ARM64。其他两个 ABI 由 F6 7.9 的发布流水线验收。Android 移动宿主的真实服务联调仍由 F6 12.1 跟踪。 [Android 绑定与示例](../detailed-design/sdk/bindings.md#3-androidkotlin)
