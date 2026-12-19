# Android 无离线启动授权的 9001 错误码

首次离线启动时，共享 SDK 无法取得分发决策，且本地无有效缓存，会返回 9001。旧 UniFFI 启动接口使用平面 `SdkError`，在跨语言调用时只保留通用 API 错误。Android 宿主因此收到 1000。

新增 `prepareLaunchWithDetails` 与 `LaunchCheckError`，继续走同一条 Rust 启动检查路径。数字平台错误由 `Platform(code)` 携带，执行器和本地校验错误由 `Sdk(reason)` 携带。旧 `prepareLaunch` 保持原错误契约。Android 宿主将 9001 和 `launch_offline_no_cache` 一并交给回调，拒绝计划继续由 9018 路径处理。

Rust 原生宿主和实际 Swift UniFFI 运行验证无缓存 9001、无效输入和旧接口行为。Android JVM 从生成绑定的二进制格式解码并核对宿主回调字段。 [本机回执](../gates/evidence/f7-local-android-launch-error-784821a3/receipt.json)

同一个 Android 仪器用例在旧 AAR 得到 1000，在匹配新版 ARM64 原生库和 Kotlin 绑定的 AAR 得到 9001。离线拒绝过程中 Dimina 没有打开 Activity，也没有安装该应用包。 [设备回执](../gates/evidence/f7-local-android-offline-device-89a5e1be/receipt.json)
