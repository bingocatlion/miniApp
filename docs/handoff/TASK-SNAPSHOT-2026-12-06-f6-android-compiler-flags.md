# F6 Android SDK 编译参数与体积增量

Android feature 体积汇总要求两个制品使用同一套 C/C++ 编译参数。SDK 体积脚本将全局、交叉目标、ARM64 专用编译参数和 cc-rs 的参数解析及默认选项开关计算为 SHA-256。汇总保留总量和本次对照的体积，遇到指纹缺失或不一致时将该增量记为不可比较并阻断门禁。 [测量规范](../detailed-design/migration/sdk-fork-plan.md#6-体积测量)

回归先复现了 C/C++ 参数指纹不同时原汇总仍接受 1,000,000 字节的 animation 增量。修复后，匹配的合法指纹通过，不同或均缺失的指纹被拒绝。汇总套件 12 项通过。

使用 `f0e431d6`、Rust 1.96、NDK 27.2 和 Android API 21 测量 `android,host` 库。现用配置剥离符号后为 **10,012,200 字节**。仅给 ARM64 C 编译增加 `-flto=thin` 后为 **10,020,288 字节**，增加 8,088 字节。两组均核对 UDL、602 个动态导出、动态依赖、API 21 重定位和 16 KiB LOAD 对齐。体积试验采用静态制品校验。复测分别重现两份制品的 SHA-256，报告的编译参数指纹分别以 `52192d831351` 和 `5459bf2e739b` 开头。

F6 11.1 继续跟踪 6 MiB 的 Android 体积预算和各 feature 增量。按本次对照值，非 IM 库距目标还有 3,720,744 字节。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
