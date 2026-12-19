# Android Dimina DEBUG 日志写出完整启动票据

Dimina v1.8.0 的 `QuickJSEngine.publishFromJS(String, JSONObject)` 直接调用 `android.util.Log.d` 输出原始 JSON。真实启动时，`firstRender.query` 带有 `__mpt`，导致凭据进入 DEBUG 日志。

宿主 Gradle 插件根据已发布字节码的类名、方法签名、字符串拼接和 DEBUG 调用定位这一处输出。转换移除该输出和拼接，保留原始参数和 `Handler.post` 派发。其他 QuickJS DEBUG 调用继续进入应用 DEX。

同一 API 34 ARM64 环境下，转换前后都通过两次启动和真实桥握手。转换前日志审计发现 2 行完整凭据，转换后为 0 行。转换后仍观察到其他 QuickJS DEBUG 日志。审计回执只记录计数。 [设备与打包回执](../gates/evidence/f7-local-android-launch-log-redaction-cd35cca5/receipt.json)
