# F6 7.10 G3 验收

Kotlin、Swift、Dart 的绑定生成或装配与单测已验收。PR #5 生成 Kotlin 并执行两个 Gradle 单测任务。Swift 用本次 UDL 生成绑定并链接新编译的 macOS ARM64 静态库，通过 47 项。Dart 用本次打包的共享库启动并关闭 SDK，通过 166 项。Swift 的 3 项与 Dart 的 26 项既有条件跳过已保留。 [绑定和测试回执](../gates/evidence/f6-sdk-g3-20261206/receipt.json)

本机 Chrome 实际加载优化后的 Web 宿主及三个控制台。宿主初始化后 Foundation 就绪，重复关闭后返回预期的 `9010`。控制台分别核对目录方法、请求范围、凭据隔离和清除。非 IM Web 宿主 gzip 合计 642,788 字节，三个管理面也各自在预算内。 [G3 检查表](../gates/G3-f6.md)

PR #5 合并检出的 Android 非 IM 宿主实测 11,147,584 字节，iOS 与四个 Web 制品均达标。渠道发布仍由 7.9 跟踪，总预算与逐 feature 检查仍由 11.1 跟踪。 [体积作业](https://github.com/bingocatlion/miniApp/actions/runs/47589722471/job/145905029010)
