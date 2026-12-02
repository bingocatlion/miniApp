# Android Dimina 重开恢复旧入口

## 现象

Android API 34 ARM64 上，按正常出口关闭 Dimina v1.8.0 Activity 后，立即以同一个 appId 再次调用容器。系统从最近任务恢复旧 Intent，给 Activity 带回上次启动入口。Android 启动适配器等不到本次入口，返回 `container_start_timeout`。

## 修复

适配器依据实际恢复的根 Activity 持有票据。根 Activity 销毁时撤销该票据，并仅移除属于该小程序的独占任务，使下一次启动可以交付新的 Intent。宿主与小程序共用任务时只走正常 Dimina 关闭路径。配置变化继续由 Android 重建容器。

当拒绝响应仅含 `reason` 和 `action`，且核心未返回规范 appId 时，适配器使用本宿主此前批准过的别名映射定位本地包。

## 回归

`HostLaunchTest.shouldLaunchWithWorkerTicketAndHonorBothRefusals` 在同一个 appId 连续启动实际 Dimina worker 两次，检查新旧票据、容器销毁后撤销，以及别名上的两种拒绝对已安装包的影响。

[复验命令](../../examples/host-demo/android/README.md#android-启动准入br-08bd-02)
