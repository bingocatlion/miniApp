# F6 SDK 四目标编译门禁

F6 1.5 和 2.10 要求在 CI 上通过主机、Android ARM64、iOS ARM64 和 WASM 四个目标的 SDK 编译。原有 CI 分别验证应用制品、尺寸及部分 feature，F6 编译矩阵还没有独立的四目标结果。

在 `sdk.yml` 增加 `sdk-feature-matrix`，复用 SDK 的编译行、负向编译与依赖图断言。每个作业执行指定目标，使用锁定依赖。WASM 包含带 IM 和不带 IM 的宿主，以及三个独立的控制台构建。Android 使用 NDK 27.2 和 API 21，iOS 通过 Xcode 选择 iPhoneOS sysroot。

必跑模式下，缺少目标、工具链或选中零行均返回失败。依赖反查只接受 Cargo 对 `mp-im-protocol` 的缺失诊断，SDK 包本身缺失会令检查失败。本机保留原手动运行模式，便于开发者在缺少移动工具链时检查可用行。

本机通过 22 项工作流和矩阵合同，Android ARM64 与 iOS ARM64 各通过 3 项真实编译及依赖反查，均零跳过。完整四目标的远端验收由草稿 PR 执行。

[SDK 工作流](../../.github/workflows/sdk.yml) · [编译矩阵脚本](../../sdk/scripts/verify-feature-matrix.sh)
