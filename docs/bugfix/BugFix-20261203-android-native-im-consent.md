# BF-20261203-F6-AUTH-06 Android 原生登录后的 IM 授权

Android 演示宿主绑定已注册的原生设备后直接调用静默 IM 入口。在首次需要 `im.session` 许可时，实际登录和通知均已通过，UI 测试找不到应出现的拒绝按钮。SDK 已有交互式授权入口和受信 UI 回调。

宿主在构建原生账号 SDK 时安装 `MpNativeConsentUi`，再从已绑定应用调用 `imWithConsent()`。授权窗在 Activity 主线程显示，一次性回调处理允许、拒绝和窗口关闭。关闭宿主会话时结束仍显示的授权窗。连接完成后界面展示经 Wire2 验证的账号，退出时清除。

模拟器实测拒绝、按返回键关闭、重新打开授权并同意，随后通过独立 Wire2 WSS 双向收发并验证服务端撤销。 [复验步骤和回执](../handoff/TASK-SNAPSHOT-2026-12-03-f6-android-native-wire2.md)
