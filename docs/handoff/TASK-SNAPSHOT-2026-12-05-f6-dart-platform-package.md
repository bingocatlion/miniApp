# F6 7.5 Dart 平台宿主打包验收

Flutter 和 Dart VM 可通过 `package:mp_sdk/platform_host.dart` 使用 `MpSdk`。`build-dart.sh --platform-host` 按目标装入共享 C ABI 制品。iOS 用 XCFramework，Android 用 Gradle `jniLibs`，桌面通过 CocoaPods 或插件 CMake 装入。旧 Dart 客户端继续使用独立兼容构建。 [打包与生命周期示例](../../sdk/bindings-dart/README.md#platform-hosts-using-mpsdk)

| 验收项 | 本机结果 |
|---|---|
| macOS ARM64 | 实际 Release 动态库通过 27 个导出和管理面路径检查，CocoaPods 识别打包路径。Dart VM 从包内打开并关闭 SDK，包测试 166 项通过，26 项既有兼容库测试跳过。 |
| Android ARM64 | NDK Release ELF 已装入 `jniLibs/arm64-v8a`，通过 27 个导出和管理面路径检查。 |
| iOS | 实际 Release XCFramework 包含 ARM64 设备和 ARM64、x86-64 模拟器，三个目标的 27 个导出及管理面路径检查通过。用 CocoaPods 配置链接三个目标，动态导出表均含六个 Dart 运行时入口。 |
| Linux 和 Windows | Linux ARM64 在本机离线 Docker 生成实际 Release ELF，核对 27 个导出、管理面路径及装入后 `dlopen`。CMake 夹具验证 Linux x64、Linux ARM64 和 Windows x64 会装入匹配库。 |
| 包归档 | 本地 Dart dry-run 确认所选 Apple、Android 和 Linux 原生文件均在归档内，排除了旧库和测试数据库。该次组合压缩后为 123 MB，渠道的制品体积限制留在发布验收。 |
| 构建回归 | SDK 静态工作流 16 项 Node 测试与符号／路径扫描 8 项 Python 测试通过。Dart 分析、Shell 和 CocoaPods 语法检查通过。 |

本机 iOS 与 Android 验证覆盖制品和链接，整机 Flutter 运行和 Windows 原生运行留待对应环境。F6 7.8 跟踪远端扫描回执，F6 7.9 跟踪渠道发布。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md) [打包缺陷回归](../bugfix/BugFix-20261205-dart-platform-package.md)
