# F6 原生 SDK CI 启动修复

恢复 SDK 工作流后，Linux SDK 静态作业在 Dart 制品验证处失败。Node 22 Linux Docker 在离线模式复现。Bash 计数改为前置自增后，默认和自定义 Cargo 目录均能通过验收，三类缺失输出能一起出现在错误汇总中。

Android 原生发布和体积测量作业先装入固定版本的 SDK 命令行工具，再调用 `sdkmanager` 安装原有平台、构建工具和 NDK。iOS 发布和体积测量改用 GitHub 支持的 `macos-15` ARM64 运行器。 [故障和修复](../bugfix/BugFix-20261206-sdk-native-ci-bootstrap.md)

SDK 静态合同在 macOS 和 Linux Docker 各通过 20 项。Dart 制品验收另在离线 Linux Docker 通过 2 项。Android、iOS 的 GitHub 原生构建与制品扫描继续由 F6 7.8、7.9 和 11.1 验收。 [机器回执](../gates/evidence/f6-local-sdk-native-ci-bootstrap-20261206/receipt.json)
