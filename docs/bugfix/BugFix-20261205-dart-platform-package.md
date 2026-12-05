# Dart 共享平台库打包

旧 Dart 构建入口只处理 `mp-sdk-ffi`。新增 Flutter Android 打包用例先得到 `Unknown option: --platform-host`。此外，默认 pub 归档沿用 Git 忽略规则，排除了已生成的本地库。宿主入口和包归档需要各自声明制品位置。

第一次 iOS 实际编译生成了设备静态库。Xcode `nm` 报 `Unknown attribute kind (105)`，因为其 LLVM reader 早于编译静态归档所用的 Rust LLVM。改为读取 Rust 当前工具链的 `llvm-nm`，并和共享 C 头比对。静态库测试还复现了原过滤器放过 `uakweb_sdk_ffi_create_client` 的问题。现在来自两个 SDK 命名空间的未知符号以及缺少共享入口都会导致失败。

CocoaPods 通过 CoreFoundation 满足链接依赖，并保留 Dart 会在运行时查找的六个符号。Rust 和 C 依赖构建均读取 `IPHONEOS_DEPLOYMENT_TARGET`，默认与插件声明的 iOS 12.0 一致。arm64 模拟器由工具链使用自己的最低版本。

平台构建使用 `--platform-host` 并装入对应插件目录。桌面运行时也可从 Dart 包内读取库。包归档包含已装入的共享平台制品，并排除测试数据库。旧原生 ABI 由独立的兼容构建提供。 [打包入口与运行测试](../../sdk/bindings-dart/README.md#platform-hosts-using-mpsdk)
