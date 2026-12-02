# F7 Android Dimina 版本检查

2026-12-02 完成 7.4。初始化读取实际加载的 Dimina AAR 版本。稳定版 1.8.x 继续正常启动。越界版本记录一条 warn 并通过主 Looper 发出一次宿主诊断回调，然后交付 SDK 实例。

1.9.2 的 RED 用例到达未实现桩。实现后通过源码版和发布版各 13 项 Android 适配器测试。发布 AAR 包含供宿主 R8 保留运行时版本字段的规则。

[验收回执](../gates/evidence/f7-local-android-version-compatibility/receipt.json) · [接入说明](../../sdk/platforms/android/mp-sdk-dimina/README.md#dimina-版本告警)
