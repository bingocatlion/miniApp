# Android Dimina 启动日志脱敏

Android 宿主通过这个 Gradle 插件处理 Dimina v1.8.0 的 `QuickJSEngine.publishFromJS`。插件只移除包含原始 JSON 的那次 DEBUG 输出及其字符串拼接。原始消息仍按原路径交给 QuickJS 回调。

在宿主项目的 `settings.gradle.kts` 中加入 SDK 的插件目录。

```kotlin
pluginManagement {
    includeBuild("../miniApp/sdk/platforms/android/dimina-launch-log-redaction")
}
```

在应用模块启用插件。仓库内的 Android 宿主演示已配置该步骤。

```kotlin
plugins {
    id("com.android.application")
    id("co.mp.sdk.dimina-launch-log-redaction")
}
```

插件处理应用各打包变体的依赖类，适配层 AAR 由宿主照常声明。该转换已按 Dimina v1.8.0 的字节码指令校验。升级 Dimina 时，请用新 AAR 复验这段代码与真机日志。

使用 Android 示例的 `--scenario launch` 在本机设备运行 BR-08 和日志验收。回执包含启动次数、QuickJS DEBUG 行数和命中完整凭据的行数。 [运行命令](../../../../examples/host-demo/android/README.md#android-启动准入br-08bd-02)
