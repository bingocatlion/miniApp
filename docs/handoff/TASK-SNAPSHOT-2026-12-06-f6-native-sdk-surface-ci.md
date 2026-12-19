# F6 7.8 原生 SDK 管理接口隔离验收

提交 `364dc855` 的原生 SDK 三个 GitHub 作业均通过。扫描检查 `/api/v1/admin`、`/api/v1/tenant` 和 `/api/v1/dev`，在下列发布制品中均为零命中。

- Android 扫描发布 AAR 和仪器测试 APK，核对其中 ARM64、ARMv7、x86_64 库字节一致。每个 ABI 核对 1,062 个 UniFFI 导出。 [Android 作业](https://github.com/bingocatlion/miniApp/actions/runs/47587414620/job/145885593871)
- iOS 扫描 `MpSdk.xcframework` 清单声明的全部库，包含通用模拟器切片。 [iOS 作业](https://github.com/bingocatlion/miniApp/actions/runs/47587414620/job/145885593960)
- Dart 扫描包内 Linux x64 平台库和独立兼容库。 [Dart 作业](https://github.com/bingocatlion/miniApp/actions/runs/47587414620/job/145885593797)

F6 7.8 已验收。发布渠道与制品体积继续由 F6 7.9 和 11.1 跟踪。 [验收回执](../gates/evidence/f6-remote-native-sdk-surfaces-20261206/receipt.json)
