# F7 Android 全量桥接验收

F7 7.5 已在本机 API 34 ARM64 模拟器和 Dimina v1.8.0 通过。全能力 Android 制品和关闭 P2P 的缩减制品均运行了 `:app:connectedCheck`，Gradle XML 确认指定设备各执行一项测试并通过。 [设备回执](../gates/evidence/f7-local-android-bridge-catalog/receipt.json)

- 真实 Dimina worker 按共享目录核对 **75 个一次性入口和 6 条事件流**。所有入口的无效票据、已交付接口的成功体、未交付业务的 `9012` 和 **15 类共享失败样本**得到覆盖。订阅注册失败经 Kotlin 绑定核对，实际流内事件由 worker 接收。
- Android 宿主授权覆盖静默签发和可信回调拒绝，拒绝返回 `9003`。批准域名下的 `MPRequest.request` 携带真实签名交换获得的 Bearer 请求回环 HTTPS 并返回 `200`。
- Wire2 凭据请求使用设备签名完成本机合同，worker 收到 `3801`。单个订阅通过 256 条未投递事件触发 `9015`，重建后首帧从 `seq=1` 开始。
- 同版 BR-06 完成 32 次预热和 1,000 次采样。处理器 p99 **0.115792 ms**，主 Looper 回调 p99 **0.435834 ms**。全部 1,000 个回调都在主 Looper。

开发者 HTTPS 只访问 `localhost`，临时 CA 只在仪器测试进程内生效。独立的实体设备与旧系统版本矩阵按 F7 13.1 继续验收。 [Android 本机复验命令](../../examples/host-demo/android/README.md#android-全量桥接目录f7-75)
