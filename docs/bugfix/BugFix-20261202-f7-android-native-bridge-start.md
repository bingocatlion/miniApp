# BF-20261202-F7-04 · Android 宿主桥初始化

Android BD-03 仪器测试在首次启动时发现，ART 根据 Kotlin 包名 `co.mp.sdk` 查找 JNI 入口，ARM64 原生库却导出了 `com.mp.sdk` 对应符号。对齐导出后设备报告 `runtime=initialized`。

下一次设备测试在创建 SDK 时超时。Java suspend 适配原先使用空协程上下文，可能在原生未来回调的调用栈中继续轮询。为此延续同一后台执行器作为协程调度器，避免从该回调内联进入下一次轮询。最终结果仍由 Android 主 Looper 分发。

实际 Dimina v1.8.0 容器由两个不同的小程序加载同一桥请求。A 收到成功回调，B 收到 1302，`details.reason` 为 `ticket_mismatch`，原始请求号保留。应用 A 的有效票据仍可验证。 [本机回执](../gates/evidence/f7-local-android-bd03-c6246677/receipt.json)
