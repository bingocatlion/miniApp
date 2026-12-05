# F6 11.1 Android ARM64 宿主库体积

使用 NDK 27.2、API 24 目标和 `android,host` 构建同一源码基线。将日志正则限制为现有表达式所需的 Unicode 能力后，剥离符号的库从 **11,446,080** 字节降至 **11,186,960** 字节，减少 **259,120 字节（2.26%）**。6 MiB 门禁仍未达到。 [体积报告](../../sdk/size-report.json)

Rust 使用 `opt-level=z`、fat LTO 和单份 codegen unit。单独启用 `--icf=safe` 和 `-O2` 的链接实验维持原体积。正则优化主要缩小 `.rodata` 和动态重定位；控制产物的 `.eh_frame`、`.eh_frame_hdr` 与 `.gcc_except_table` 合计约 2.65 MB。 [体积预算和复验命令](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

**验收范围**。602 个导出符号、过滤后的 UDL 及 libc、libdl、libm 动态依赖均逐项一致。APK 内 ARM64 库与实测库逐字节一致。在 API 34 ARM64 模拟器上，真实本机签名启动及 20 轮 Store 绑定、SQLite 写后读通过。核心库 230 项测试通过，另有 2 项既有跳过。覆盖 Unicode 脱敏和透明 WebM 处理。 [Unicode 脱敏回归](../../sdk/core/src/logging/scrub.rs) [Android 合同](../../examples/host-demo/android/README.md#android-sdk-冷启动与主线程基线)

F6 整体保持 60/73。11.1 继续跟踪 Android 预算、iOS 安装包增量及全量体积门禁。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
