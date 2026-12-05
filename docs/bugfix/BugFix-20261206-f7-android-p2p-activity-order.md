# Android P2P 双界面启动顺序

首次双应用回归中，两个 `P2pActivity` 的启动请求相隔 1 ms。Android 先显示其中一个窗口，另一个窗口迟迟未恢复。Rust 夹具等待第二份监听端点时报告 `native SDK probe timed out waiting for BOUND_P2P_LISTENER`。其中一个端点已完成绑定和监听，问题发生在两个仪器进程同时请求前台窗口时。

双界面模式先等待发送应用报告界面上的监听端点，再启动接收应用。保留在后台的界面仍可执行主线程上的 P2P 操作。依序启动后，两份端点都能提交，原接收专用 APK 的负向对照推进到发现设备命令，并按预期拒绝缺失的操作。

同机增加其他双应用仪器场景时，使用 Activity 已完成启动的回执作为启动下一界面的条件。 [复验命令](../../examples/host-demo/android/README.md#android-双界面回归)
