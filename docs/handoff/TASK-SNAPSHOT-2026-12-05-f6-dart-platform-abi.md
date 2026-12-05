# F6 7.5 Dart 共享平台 ABI 验收

SDK 的 Dart 原生作业构建 `mp-sdk-dart-platform`，扫描动态库的实际导出。期望集合由共享 C 头和五个 Dart isolate 回调运输函数组成。漏导出、旧构造入口或额外符号都会使校验失败。兼容库仍执行管理面路径扫描。 [SDK 工作流](../../.github/workflows/sdk.yml) [符号检查](../../scripts/ci/verify_native_sdk_surface.py)

本机 Mach-O 实际产物通过 27 个符号的精确匹配。直接编译的调试库被 Dart 拒绝加载，报 Mach-O `LINKEDIT` 对齐错误。按现有 Darwin 构建做法禁用 Rust 后置裁剪并使用 Apple 链接器裁剪后，Dart VM 用真实平台库创建宿主、退出账号、关停及合并两个关停调用。Dart 包 166 项通过，26 项既有兼容库测试因缺少对应测试库跳过。扫描器 6 项、工作流源码 5 项回归通过。 [Darwin 构建记录](../bugfix/BugFix-20261203-dart-native-account.md)

本机验收覆盖 macOS Dart VM。Linux 作业已定义，GitHub API 在本次核对时报告 `sdk.yml` 为 `disabled_manually`。F6 7.5 继续跟踪 Flutter 各平台制品接线与远端验收。 [OpenSpec 清单](../../openspec/changes/f6-sdk-core-and-bindings/tasks.md)
