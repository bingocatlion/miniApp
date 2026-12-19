# F6 11.2 Android SDK 冷启动与主线程基线

Android 演示首次构建 SDK 时，最长主线程执行片段由 **87.267 ms 降至最多 0.483 ms**。首次构建总耗时为 69.732–90.901 ms，包含后台实际工作。三个新进程各通过 20 轮真实签名启动、应用绑定及 SQLite 写后读，主线程最长为 6.958 ms。 [实测基线](../../sdk/perf-baseline.json)

本机环境为 Android API 34 ARM64 模拟器、Debug APK 和隔离 Docker PostgreSQL。`FrameMetrics` 记录的最长整窗帧为 34.543 ms，包含窗口绘制、合成及调度。16 ms 门禁检查 SDK 同步执行片段。双 Android 演示在线互发两条、断线补齐五条并核对历史的回归通过。 [复验命令](../../examples/host-demo/android/README.md#android-sdk-冷启动与主线程基线)

F6 当前为 59/73。11.2 的 iOS 冷启动与 `os_signpost` 基线仍待验收。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
