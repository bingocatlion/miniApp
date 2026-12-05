# F6 7.8 Android 安装 APK 发布门禁

SDK 工作流在发布 AAR 之外构建 instrumentation APK。JitPack staging 解压扫描两份制品，并逐字节比较全部三个 ABI 的 SDK 库。通过后将 APK SHA-256 写入回执。 [本地复验命令](../../sdk/platforms/android/README.md#verify-the-android-release) [回归记录](../bugfix/BugFix-20261206-android-apk-surface-gate.md)

从 `160dcd1056c0` 重建 `arm64-v8a`、`armeabi-v7a`、`x86_64` 的 Release SDK。三个 UDL 一致，生成 Kotlin 的 1,060 个 UniFFI 导出在各切片均存在。APK 与 AAR 的三份 SDK 库逐一相同，三个管理面路径零命中。向同一份 APK 的压缩测试副本加入 `/api/v1/dev` 后，发布校验拒绝并未生成 staging 目录。原始 APK 通过签名验证，AAR 经 JitPack 安装脚本安装到本地 Maven，字节一致。 [制品回执](../gates/evidence/f6-local-android-apk-surface-20261206/receipt.json)

Debug 和 Release 各通过 58 项 JVM 单测，各有 1 项缺少演示视频夹具而跳过。将通过扫描的同一份 APK 安装到 API 34 ARM64 只读模拟器，从系统读回的 APK 与本地文件逐字节一致。9 项仪器测试通过，覆盖 Android Keystore、按键存储与登出清理、SDK 启动、文件管理及 Wire2 客户端构造。Gradle 全程离线，使用此前保存的 Media3 和 Lottie 依赖。

F6 仍为 61/73。7.8 的 Android 本机验收已补齐。GitHub 的 `sdk.yml` 仍为手动停用，远端扫描作业回执待验收。ARMv7 和 x86_64 已核对打包、路径及导出，本次安装运行覆盖 ARM64。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
