# F6 Android 动画体积增量门禁

Android ARM64 API 21 宿主的本机对照构建增加了 95,808 字节。基础库为 11,133,088 字节，启用 `animation` 后为 11,228,896 字节。两组使用同一 Rust、NDK 27.2、Release 体积配置和链接参数，均剥离符号并检查 16 KiB 对齐与管理路径。只有动画制品导出 `MediaClient.animation()` 和 `AnimationManager.loadAnimationJson()`。 [实测回执](../gates/evidence/f6-android-animation-size-delta-20261206/receipt.json)

设计估值为 1,000,000 字节，当前实测低 90.4%，超出 ±20% 范围。SDK 工作流保留两份制品报告，汇总作业在 `featureDeltas` 中记录偏差并阻断。原生 rlottie 未纳入首版构建，测量覆盖当前公开的 Android `animation` feature。 [设计和测量规则](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

21 项脚本和工作流合同通过，包括区间边界、缺失报告及缺失或不同的 SQLite 编译参数。本机端到端复跑只提供 Android 两份实际报告，iOS 与 WASM 仍由各自 CI 作业采集。F6 11.1 继续跟踪远端复验、其余 feature 的增量和 Android 6 MiB 总预算。
