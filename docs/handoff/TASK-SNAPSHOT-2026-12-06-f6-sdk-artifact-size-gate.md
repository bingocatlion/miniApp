# F6 11.1 SDK 制品体积汇总

SDK 工作流分别测量 Android ARM64 API 21 和 iPhoneOS ARM64 的完整非 IM 宿主，在已有四项 WASM 测量之后汇总同一源码版本的六项数据。超过预算 110% 时门禁失败，报告仍上传。 [工作流](../../.github/workflows/sdk.yml)

在 `2de79190` 上重建真实制品，以本地目录复现 Actions 下载布局，直接执行 `sdk-size` 作业的汇总命令。 [完整回执](../gates/evidence/f6-local-sdk-size-20261206/size-report.json)

| 制品 | 实测字节 | 预算字节 | 门禁 |
| --- | ---: | ---: | --- |
| Android API 21 ARM64 剥离库 | 11,195,144 | 6,291,456 | 阻断 |
| iPhoneOS ARM64 IPA 增量 | 5,381,081 | 8,388,608 | 通过 |
| Web 宿主 WASM 和加载器 gzip | 642,533 | 2,097,152 | 通过 |
| 开发者控制台 WASM gzip | 338,732 | 380,000 | 通过 |
| 租户控制台 WASM gzip | 290,355 | 380,000 | 通过 |
| 运营控制台 WASM gzip | 274,197 | 400,000 | 通过 |

Android 制品保留 602 个动态导出，UDL 与同 API 级别的上一版一致。iOS 设备目标 IPA 通过临时签名、ARM64 和 598 个公开 FFI 导出的检查。三套控制台通过路由过滤，Web 宿主通过生成接口检查。汇总对 Android 实测返回退出码 1，其余五项保留数值与结果。缺少输入的负对照也生成报告并失败。 [门禁回归](../bugfix/BugFix-20261206-sdk-artifact-size-gate.md)

F6 仍为 61/73。11.1 继续跟踪 Android 6 MiB 预算、逐 feature 增量偏差与正式 CI 回执。GitHub `sdk.yml` 仍处于手动停用。 [OpenSpec 任务](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
