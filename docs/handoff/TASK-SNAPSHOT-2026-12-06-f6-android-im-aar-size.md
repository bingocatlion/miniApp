# F6 标准 Android IM AAR 的 ARM64 体积

标准 IM AAR 的 ARM64 SDK 动态库由 52,869,928 字节降至 21,144,448 字节，减少 60.0%。本机单 ABI AAR 从 22,242,955 字节降至 13,219,241 字节。两组采用同一源码、NDK 27.2、API 21 与 `android,host,im-group,animation`。打包保留 1,069 个动态导出、相同 UDL、相同动态依赖与 16 KiB ELF 对齐。 [制品和测试回执](../gates/evidence/f6-android-im-aar-size-20261206/receipt.json)

正式构建入口在 ARM64 默认采用 Rust `opt-level=z`、fat LTO、单个 codegen unit 和 32 字节的 LLVM 最小提取收益。命令测试覆盖三种 ABI 的配置隔离和调用方提供的 Cargo 配置。Kotlin Debug 和 Release 单测分别通过 58 项，各有 1 项既有跳过，两次打包使用同一份生成绑定。SDK 源码版本一致性检查仍为 `0.1.0`。 [Android 发布命令](../../sdk/platforms/android/README.md#verify-the-android-release)

两份 Release AAR 与各自签名 instrumentation APK 中的 SDK 库逐字节相同。API 34 ARM64 模拟器上的两个独立 SDK 会话分别取得本机认证凭据，经 Wire2 双向互发两条，断线后补齐五条，查询历史并核对 PostgreSQL 连续位置 1–7。测试结束后移除专用测试包。

本机安装验收覆盖 ARM64 和私聊回归。三 ABI 远端发布验证、6 MiB 非 IM 宿主预算及 G4 其余门禁继续跟踪。
