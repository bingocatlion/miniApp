# BF-20261129-98 · Android 三 ABI 发布检查

旧 `sdk-android` 作业只编译核心 Rust 库。门禁探测因缺少 `build-android.sh --all-abis` 失败。新的发布校验回归先复现单 ABI 包与残留 ABI 库被接受。

更新后的作业用固定 NDK 构建 ARM64、ARMv7 和 x86_64，打包 AAR，运行两种 Gradle 构建变体的单测并生成 Maven POM。校验器核对包内 ELF 架构、1,097 个当前绑定的 JNI 导出和宿主 Kotlin 类。Maven 坐标与两份 Cargo 版本一致后，AAR 和 POM 才上传到工作流产物。

本机 ARM64 重建通过。Gradle 从已选 NDK 读取路径和版本后，`stripReleaseDebugSymbols` 完成，先前的 `CXX1100` 和符号剥离警告消失。包内 1,097 个导出与 `co.mp:mp-sdk:0.1.0` 均通过校验。四项校验器回归通过，默认发布校验拒绝这份单 ABI AAR。Debug 和 Release 各通过 53 项，各跳过一项视频夹具。工作流通过 actionlint。

GitHub 返回 `sdk.yml` 为 `disabled_manually`，分支无该工作流运行记录。远程三 ABI 验收仍待执行。 [本地验证方式](../detailed-design/sdk/bindings.md#android-发布产物校验)
