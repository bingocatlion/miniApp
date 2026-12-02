# Android NDK 不完整导致 Harmony 构建提前退出

本机装有 OpenHarmony native SDK，但 Android NDK 目录缺少编译器。Harmony 构建脚本以 `set -euo pipefail` 加载共享环境。查找 Android 编译器的命令替换返回 1，脚本在读取 OHOS 配置前退出。原先的 Bash glob 在 zsh 无匹配时也会报错。

工具链查找允许可选目录缺席。Android 仅在找到预编译器目录时配置对应变量，指定完整目录时仍走同一配置路径。SDK 静态门禁新增两种情形的回归。

本机 OpenHarmony 5.0.1 构建 arm64-v8a 与 x86_64 的 NAPI 共享库，Rust 和 C++ 宿主测试均通过。当前共享库使用默认 mock 内核。F7 12.1 需要为 Harmony 的 C ABI 安装真实 SDK 实现，并在 NAPI 和 ArkTS 中提供应用账号绑定、IM 会话、消息收发及状态入口。F7 3.4 的 HAR 与 UI 验收需要具备 ArkTS 构建工具、Dimina HAR 和运行目标。 [本机构建回执](../gates/evidence/f7-local-harmony-native-e415aafc/receipt.json)
