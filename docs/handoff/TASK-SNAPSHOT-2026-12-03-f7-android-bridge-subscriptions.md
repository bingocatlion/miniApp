# F7 Android 桥订阅回归

Android 的 `wx.extOnBridge` 已接通真实 SDK 事件流。宿主使用 Dimina 实际传入的 Activity 和 appId 绑定准入票据，事件异步送回主 Looper。Activity 替换后旧票据失效，旧回调被释放。 [问题与修复](../bugfix/BugFix-20261203-f7-android-bridge-subscriptions.md)

- API 34 ARM64 模拟器使用 Dimina v1.8.0。从同一个原生 SDK AAR 构建负例和修复版。负例在 `MP_BR03_READY` 失败。修复版通过 2 条首帧、重复取消、Activity 替换和票据关闭后的 `end`。
- 同版 BR-06 完成 1,032 次握手。扣除 32 次预热后，处理器 p99 **0.11825 ms**，主 Looper 回调 p99 **0.548583 ms**。1,000 项回调全部到达 Android 主 Looper。
- 同版 BD-03 通过，外部容器使用相同票据发起一次性桥调用仍返回 1302。Android 适配器 Debug 与 Release JVM 测试各 18 项通过。模拟器 IPv4、IPv6 仅允许回环流量，分发夹具通过本机 ADB 转发接入。

F7 7.5 还需按完整目录运行 Android `connectedCheck`。实体设备矩阵由 F7 13.1 跟踪。 [OpenSpec 任务](../../openspec/changes/f7-host-integration-harmony/tasks.md)

## 复验

```sh
scripts/test/android-bridge-probe.py --scenario br03 --serial "$ANDROID_SERIAL" \
  --sample-dir "$DIMINA_SAMPLE_DIR" --sdk-aar "$MP_ANDROID_SDK_AAR" \
  --adapter-aar "$MP_ANDROID_DIMINA_AAR"
```

同样参数改用 `br06` 测量主线程回调窗口。 [Android 复验说明](../../examples/host-demo/android/README.md#android-桥订阅br-03)
