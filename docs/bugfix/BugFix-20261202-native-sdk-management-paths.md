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

macOS ARM64 与 iOS 设备 ARM64 Release 静态库也均零命中，macOS 程序经本次 UDL 生成的 Swift 绑定读取版本和 Git 版本号。macOS Cargo Release 动态库通过路径扫描，实际加载报 `mis-aligned LINKEDIT string pool`。从本次静态库用 Xcode clang 和原导出清单重链后，1,248 个导出与原库完全一致，零路径命中。Dart 通过实际加载和两项本机认证测试。 [Apple Release 回执](../gates/evidence/f6-local-swift-release-d163615f/receipt.json)

标准脚本构建了 macOS ARM64、iOS 设备 ARM64 及双架构模拟器的完整 Swift Release xcframework。四个 Rust 目标的 UDL 摘要一致，包内切片的 lipo 检查和路径扫描通过。SwiftPM 本机测试 35 项通过，两个 iOS/tvOS 媒体用例和两个真实后端用例按现有条件跳过。

## Dart Release 打包

`build-dart.sh --current-only --no-bindings` 完成 Cargo Release 编译后，复制步骤跳过了实际产物，验证报告 `No FFI libraries found`。脚本固定查找 `sdk/target`，Cargo 的默认目录是仓库根目录的 `target`，本机隔离构建还可通过 `CARGO_TARGET_DIR` 指定位置。编译、头文件生成、复制、验证和构建汇总现共用同一目录。CLI 回归覆盖默认目录、绝对与相对路径覆盖，以及指定目录缺少产物。

```sh
node --test sdk/scripts/build-dart.test.mjs
```

同一 macOS ARM64 Release 构建复现了动态库加载失败。采集 Rust 调用 Apple 链接器结束时的原文件，字符串表偏移按 8 字节对齐。对该原文件单独运行 `rust-objcopy --strip-debug` 后，`dyld_info` 报告与标准 Cargo 产物相同的未对齐偏移 `0x029EAF04`。Dart 的 macOS 打包现在用 `cargo rustc --lib` 将调试信息裁剪交给 Apple 链接器，关闭 Rust 的后置裁剪。 [Rust 1.96.0 的 Darwin 链接实现](https://github.com/rust-lang/rust/blob/1.96.0/compiler/rustc_codegen_ssa/src/back/link.rs#L1051-L1067)

标准脚本在调用目录使用相对的 `CARGO_TARGET_DIR` 完成构建和复制。包内 ARM64 动态库通过 Mach-O、签名和动态加载检查，与原库的 1,175 个外部定义符号一致，三个管理面路径均零命中。Dart 原生加载、认证、生命周期和 SQLite KV 共七项通过。F6 7.8 继续跟踪 Dart Linux 库及 SDK 工作流回执。 [Dart Release 回执](../gates/evidence/f6-local-dart-macos-release-4ce9301e/receipt.json)

Linux x86-64 Release 在本机 Debian 12 容器中使用 CI 的 Cargo 命令构建。容器禁用网络，使用已安装的 Rust 1.96.0 和本地缓存。产物经 ELF 架构、动态依赖和 C ABI 加载检查，`strings` 与 CI 产物扫描器均确认三个管理面路径零命中。Dart Linux 运行时对同一份库通过加载、认证、生命周期和 SQLite KV 共七项测试。GitHub SDK 工作流仍为手动停用，F6 7.8 继续跟踪 CI 回执。 [Linux Release 回执](../gates/evidence/f6-local-dart-linux-x64-3f76a6d9/receipt.json)
