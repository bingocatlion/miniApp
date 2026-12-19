# F6 11.2 移动 SDK 冷启动与主线程基线

iOS 27.2 ARM64 模拟器从三个新应用进程分别执行首次 SDK 构建和 20 轮签名启动、应用绑定及 SQLite 写后读。首次构建总耗时为 **49.935–149.647 ms**，冷启动期间最长主 RunLoop 活跃片段为 **0.017 ms**，绑定和 Store 期间最长为 **13.757 ms**。三轮均通过 16 ms 门禁。 [实测基线](../../sdk/perf-baseline.json)

模拟器统一日志采集到每轮的 `Cold SDK Build` 与 `Signed Bind and Store` 区间。单独的负对照在临时测试包内加入 35 ms 主线程等待。检测器记录到 44.779 ms 并拒绝该次运行。 [iOS 复验命令](../../examples/host-demo/ios/README.md#ios-sdk-冷启动与主线程基线)

Android API 34 ARM64 的三轮基线保持通过。冷启动最长 SDK 主线程片段为 0.483 ms，绑定和 Store 最长为 6.958 ms。F6 11.2 的双端本机验收已完成，F6 进度为 60/73。设备性能矩阵继续由 F7 跟踪。 [Android 验收](./TASK-SNAPSHOT-2026-12-06-f6-android-sdk-perf.md) [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
