# 原生 SDK 管理面路径隔离

F6 7.8 的回归在真实 Android ARM64 演示 APK、标准和 P2P AAR、iOS ARM64 模拟器 xcframework 中均可复现。解压后的原生库含 `/api/v1/admin`、`/api/v1/tenant` 和 `/api/v1/dev`。原生宿主只调用分发和 OAuth，但是调试构建把契约的整个 `Surface::prefix` 分支表链接到了二进制。

宿主签名根据已支持的方法在编译期选择分发或 OAuth 前缀。生成清单地址也在编译期取得分发前缀。共享契约保留通用函数供服务端和控制台使用，并允许消费方编译时内联。相同 Rust 编译器的未优化对象对照中，旧契约的对象包含全部三个前缀，修复后的对象均无命中。本机新编译的 `host,im,p2p,rustls-tls` SDK 核心库扫描同样零命中。

`scripts/ci/verify_native_sdk_surface.py` 解压并扫描 APK/AAR 成员，读取 xcframework 声明的每个库，也支持 Dart 动态库。它按固定大小流式读取，检查横跨读取边界的路径。四项回归覆盖压缩 Android 成员、原生库跨读取边界、xcframework 多切片和缺少 SDK 的包。Android 发布 AAR、Swift xcframework 和 Dart Linux 库已接入 SDK 工作流。

```sh
python3 -m unittest discover -s scripts/ci -p test_verify_native_sdk_surface.py
python3 scripts/ci/verify_native_sdk_surface.py app.apk MpSdk.xcframework libmp_sdk_ffi.dylib
```

本机 Dart 动态库首次重编在余量约 5.34 GB 时提前停止。空间回升后复用已编译的依赖，成功链接 macOS ARM64 动态库。产物 SHA-256 为 `ea6264c6ef158589bd723aa0fb8110777432c70ac28c084ef9ac40287ef72a13`，扫描三个路径均为零。Dart 从该路径加载 SDK，原生库加载、生命周期和 KV 五项测试全部通过。

同一 Dart 动态库也通过两项本机原生认证测试。新构建的 ARM64 Swift 模拟器静态库用 Xcode 打成单切片 xcframework，三个前缀均为零。同一构建输出的 UDL 生成的 Swift 绑定通过模拟器目标类型检查。 [Swift 产物回执](../gates/evidence/f6-local-swift-native-surface/receipt.json)

重新构建的 Android ARM64 发布 AAR 和签名演示 APK 均零命中。两份包中的 SDK 库摘要相同。AAR 的 1,181 个 UniFFI 导出与同次生成的 Kotlin 一致。53 项 Gradle Release 单测通过，1 项缺少本地演示视频夹具跳过。 [Android 产物回执](../gates/evidence/f6-local-android-native-surface/receipt.json)

macOS ARM64 与 iOS 设备 ARM64 Release 静态库也均零命中，macOS 程序经本次 UDL 生成的 Swift 绑定读取版本和 Git 版本号。macOS Cargo Release 动态库通过路径扫描，实际加载报 `mis-aligned LINKEDIT string pool`。从本次静态库用 Xcode clang 和原导出清单重链后，1,248 个导出与原库完全一致，零路径命中。Dart 通过实际加载和两项本机认证测试。标准动态库构建流程仍待处理。 [Apple Release 回执](../gates/evidence/f6-local-swift-release-d163615f/receipt.json)

标准脚本构建了 macOS ARM64、iOS 设备 ARM64 及双架构模拟器的完整 Swift Release xcframework。四个 Rust 目标的 UDL 摘要一致，包内切片的 lipo 检查和路径扫描通过。SwiftPM 本机测试 35 项通过，两个 iOS/tvOS 媒体用例和两个真实后端用例按现有条件跳过。

F6 7.8 继续跟踪标准 macOS 动态库打包、Dart Linux 库及 CI 回执。远端 SDK 工作流本次仍显示手动停用。
