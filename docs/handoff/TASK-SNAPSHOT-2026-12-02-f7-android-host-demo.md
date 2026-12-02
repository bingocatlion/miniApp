# F7 Android 宿主任务快照

## 2026-12-02 · 内置 Dimina 示例

- 需求是可离线打开的 Android 原生宿主，用于后续 F7 12.1 的宿主内 IM 验收。
- Android APK 装配 Dimina v1.8.0 AAR、WeUI 描述和 ZIP。宿主从描述读取应用 ID、入口路径与版本，并调用 Dimina 公开入口启动。
- AndroidX Test Runner 显式声明为仪器测试依赖。缺少这条依赖时，测试 APK 安装成功但仪器进程无法装载 Runner，无法执行断言。
- RED 在真实 API 34 ARM64 模拟器点击启动按钮，WeUI 正文断言失败。GREEN 在同一模拟器通过 ADB 执行同一用例，结果为 `OK (1 test)`。设备 Wi-Fi 与移动数据已关。
- `:app:connectedCheck` 的 Gradle 编排需要复验。离线缺少 UTP 依赖，下载依赖后设备因磁盘空间压力停机。后续继续 Android IM 界面及 Auth/Wire2 联调。

[启动和复验命令](../../examples/host-demo/android/README.md)
