# Android 演示 SDK 冷启动阻塞主线程

用实际 Android 演示、真实签名启动和本机 PostgreSQL 测量首次 `buildLocalHostSdk`。原实现从主 Looper 开始同步构造签名器、加载原生绑定和配置 SDK；首次构建的最长主线程片段达 87.267 ms，触发 16 ms 门禁。该次已经完成 20 轮真实应用绑定与 SQLite 写后读，其最长主线程片段为 8.195 ms。

私聊与 P2P 演示共用的构建入口现在在后台执行。调用方取消时关闭尚未交付的 JNI 句柄，已持有同一 SDK 的其他调用方可继续工作。 [Android 构建入口](../../examples/host-demo/android/app/src/main/kotlin/co/mp/demo/android/LocalHostProfile.kt)

重新构建后从三个独立进程复验。全部完成 20 轮绑定和写后读，均通过 16 ms SDK 同步片段门禁。原双 Android 界面在线互发及断线补齐也通过。 [基线](../../sdk/perf-baseline.json) [本机验收命令](../../examples/host-demo/android/README.md#android-sdk-冷启动与主线程基线)
