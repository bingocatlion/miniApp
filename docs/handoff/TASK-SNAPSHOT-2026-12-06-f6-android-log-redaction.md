# F6 11.1 Android 宿主日志减重

从 `07a4cb7f` 使用同一 NDK、Android API 21、`android,host` 和 Rust Release 体积参数构建对照与优化库。剥离后的 ARM64 库从 **11,195,144** 字节降至 **11,135,904** 字节，减少 **59,240** 字节。602 个动态导出、UDL、16 KiB LOAD 对齐与动态依赖一致。 [测量回执](../gates/evidence/f6-local-android-log-redaction-20261206/receipt.json)

无需脱敏的日志在预热后从 13 次分配降至 2 次。1,164 条普通与边界输入的脱敏输出逐字节一致。桌面 ARM64 探针在三次本机重复中，普通事件每批耗时中位数从 12.06 ms 降至 10.03 ms，三个合成长文本样本的批次中位数从 35.50 ms 升至 38.52 ms。最终配置保留惰性 DFA、有界回溯和字面匹配。 [脱敏变更与回归](../bugfix/BugFix-20261206-sdk-log-redaction-allocations.md)

两份签名 APK 的 ARM64 库均与体积测量文件逐字节一致。本机 API 34 ARM64 模拟器上各完成 20 轮真实签名绑定和 SQLite 写后读。最长主线程片段为对照 7.54 ms、优化版 7.77 ms，均低于 16 ms。原生 Host 核心通过 231 项，IM 核心通过 926 项，UniFFI 宿主合同通过 12 项。原有忽略分别为 2、6、0 项。真实签名启动请求的设备会话脱敏合同也通过。 [本机复验命令](../../examples/host-demo/android/README.md#android-sdk-冷启动与主线程基线)

F6 为 61/73。Android 6 MiB 预算、逐 feature 增量门禁和远端 SDK 作业回执继续由 11.1 跟踪。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
