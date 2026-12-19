# 原生账号绑定保留平台错误码

UniFFI 的 `bindApp` 通过通用 `SdkError` 返回错误，平台拒绝折叠为 `ApiError`。宿主登录界面需要区分 9011（设备尚未登录）与 1302（启动票据无效）。如果把所有 `ApiError` 都当成 9011，无效票据和其他服务端拒绝也会触发登录提示。

新增 `bindNativeApp(appId, launchTicket)`，仅允许原生账号模式，复用原绑定执行路径，在异步操作完成后按 `NativeAccountError` 返回稳定错误码。宿主收到 9011 后可发起登录，并在成功后用同一张票据重试。 [接口与用法](../detailed-design/sdk/bindings.md#swift-和-kotlin-原生账号)

生成契约首先复现 Swift 缺少 `bindNativeApp`。实现后 Swift 与 Kotlin 生成契约通过。两套真实 Auth 探针分别核对无效票据 1302、有效票据触发 9011、注册后原票据可用、退出后原票据恢复为 1302。 [任务快照](../handoff/TASK-SNAPSHOT-2026-12-03-f6-native-bind-codes.md)
