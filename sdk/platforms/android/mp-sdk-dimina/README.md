# Android Dimina 宿主适配

`mp-sdk-dimina` 使用 Dimina v1.8.0 的公开 JVM 接口。容器由宿主应用提供，平台 SDK 仍可独立使用。适配模块使用 Java 接入现有 Kotlin SDK 的 suspend ABI，兼容现有 Android SDK 的 Kotlin 1.9 工具链与 Dimina 的 Kotlin 2.4 元数据。

## 接入

加入 Android 项目中的 `:mp-sdk-dimina`，并在应用中声明 Dimina v1.8.0。以已登记的 `MpConfig` 和 `PlatformDeviceSigner` 初始化宿主。以下代码在创建任何小程序容器前调用。

```kotlin
val dimina = Dimina.init(applicationContext, Dimina.DiminaConfig.Builder().build())
MpPlatform.init(applicationContext, config, deviceSigner) { platform, error ->
    if (platform == null) {
        showHostInitializationError(requireNotNull(error))
    } else {
        platform.registerExtModules(dimina)
        keepHost(platform)
    }
}
```

关闭宿主时调用 `platform.close()`。SDK 初始化和桥执行离开主线程，结果经 Android 主 Looper 交还。注册目录由 SDK 就绪 JSON 中的 `modules` 和共享 `BridgeEvents.ALL` 的交集得出。旧版 SDK 仅登记 `MPAuth` 与 `MPUpdate`。

一次性调用通过 Dimina 的 `BaseApiHandler` 取得实际 appId，再交给共享 Rust 路由校验票据。适配器使用与其绑定同批构建的平台 SDK，通过 `bridgeInvokeWithDetails` 将规范桥错误送回失败回调。

`wx.extOnBridge` 也走标准 API 路由。宿主以 Dimina 提供的 Activity 和 appId 找到本次启动票据，SDK 在后台接入订阅，事件由主 Looper 交给同一个 worker 回调。容器销毁或宿主关闭时释放对应订阅。缺少可信调用者的全局扩展入口拒绝接入。

宿主可调用 `MpPlatform.init(context, config, signer, consentUi, callback)`，在 SDK 初始化前安装受信的 `PlatformConsentUi`。小程序只提交授权请求，授权选择由宿主回调交付。拒绝会经过 Auth 确认，并以桥协议的 `9003` 返回给小程序。

## 启动小程序

在宿主 Activity 中使用 `startMiniProgram`。第三个参数接受平台发布的 appId 或别名。入口传 `null` 时沿用启动检查返回的路径，传入具体路径时从该页面进入。

```kotlin
platform.startMiniProgram(dimina, this, appId, displayName, 1001, null, false) { _, refusal ->
    if (refusal != null) showLaunchError(refusal.code, refusal.reason)
}
```

SDK 先完成设备登记、启动检查和票据校验。Dimina 收到规范 appId、只包含 `__mpt` 的入口 query 及 SDK 原样提供的清单 URL。允许启动时，回调在容器 Activity 恢复后由 Android 主 Looper 交还。容器销毁后旧票据失效。记录启动日志时应将票据和清单 URL 中的令牌视作凭据处理。

平台拒绝时回调提供 `9018`、`reason` 和 `action`。`keep` 保留本地安装包。`uninstall` 触发 Dimina 卸载，使用宿主传入的 `clearUserData`，并在 `packageRemoved` 中报告本地包的删除结果。

无可用离线启动授权时回调提供 `9001` 和 `launch_offline_no_cache`。这一数字来自 `prepareLaunchWithDetails` 的结构化错误，应用可直接按 `code` 处理。适配器需要与该 Kotlin 绑定同批构建的原生 SDK。

页面需要从启动 query 构造桥请求时，可用 `startMiniProgramWithBridgeContext`，参数和回调与原入口一致。宿主在票据旁注入已核验的规范应用 ID `__mpa` 与传输标识 `__mpTransport=dimina-android`。Android worker 将 `__mp` 直接放入 `wx.extBridge` 的 `data`，其中 `appId` 和 `ticket` 分别取自 `__mpa` 与 `__mpt`。

使用 Dimina v1.8.0 时，在 Android 应用打包阶段启用启动日志脱敏插件，避免 QuickJS 将完整启动查询写入 DEBUG 日志。 [宿主 Gradle 配置](../dimina-launch-log-redaction/README.md)

### Dimina 版本告警

适配器支持稳定版 `[1.8.0, 1.9.0)`。初始化读取宿主实际加载的 Dimina AAR 版本。越界或缺失版本元数据时，适配器在 `MpPlatform` 写一条 warn，并在 `complete` 前调用一次 `InitCallback.onDiminaVersionWarning`。可覆盖该回调，把版本和支持区间送入宿主自己的诊断系统。应用和票据尚未绑定时，该事件属于宿主诊断。调用方仍可通过 `complete` 获得初始化成功的宿主。

## 本机验证

直接指定 `mp-sdk-dimina` 的任务会载入适配模块。需要同步整个项目时使用 `-Pmp.android.dimina=true`，并安装 Android SDK 36。原 SDK 的默认构建和测试仍使用自身的工具链。

```sh
cd sdk/platforms/android
./gradlew :mp-sdk-dimina:test :mp-sdk-dimina:assembleRelease
```

单元测试覆盖注册目录、旧版 SDK 回退、异步交接、失败回调、未绑定调用拒绝和 suspend 完成语义。生成的 `mp-sdk-dimina-release.aar` 仍由宿主分别提供平台 SDK 与 Dimina 容器依赖。
