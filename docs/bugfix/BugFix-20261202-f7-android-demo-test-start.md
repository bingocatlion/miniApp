# BF-20261202-F7-01 · Android 宿主演示测试启动与安装

测试 APK 需显式包含 AndroidX Test Runner。缺少该组件时，设备的仪器进程在执行断言前退出。使用 Gradle 9 的 Android 内置 Kotlin 时，按需增加的仪器测试目录放到 `androidTest.kotlin.directories`，由同一任务编译 Kotlin 测试。

宿主启动用例通过 `startActivitySync` 启动干净的宿主任期并等候主线程空闲，然后检查原按钮和 WeUI 正文。实际点击、界面与正文断言均保留。

旧 1 GiB 用户分区的测试 AVD 更换带 SDK 的 APK 时返回 `INSTALL_FAILED_INSUFFICIENT_STORAGE`。Gradle 仍可能输出 `BUILD SUCCESSFUL`，验收要核对设备 XML 的测试数、失败和跳过项。独立新 AVD 复跑得到 2 项通过。真实 Auth、PG17 与 WSS 另通过双 Android 界面的在线、断线补收和登出回归。[验证回执](../gates/evidence/f7-local-android-host-im-6b195e17/receipt.json)
