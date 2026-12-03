# iOS Dimina 订阅按启动路由投递

DiminaKit 1.8.0 的全局 `extOnBridge` 回调只有事件名、空映射和回调对象，Swift 无法在该入口从原生容器读取票据。JS SDK 因此拒绝所有 iOS 桥订阅。修复前，iOS Release XCTest 在首次启动和再次启动都观察到「iOS 订阅缺少启动路由」。

iOS 宿主准入后为本次启动生成独立随机标识，随启动参数交给当前 worker。`watch` 按原协议校验票据，JS 随后以 `onEvent_<标识>` 注册该模块的物理回调。Swift 由标识取得原生 SDK 实例、票据和 appId，交由现有 UniFFI 订阅校验与投递。该标识与启动票据一样属于私有启动参数。关闭时移除路由，Dimina 清理回调时取消原生订阅。

真实 worker 在同一物理回调上取得两条 `MPAuth` 逻辑订阅的首帧。关闭后重新启动，新的监听继续收到首帧，裸 `onEvent` 与旧标识没有收到事件。 [验收回执](../gates/evidence/f7-local-ios-bridge-stream-route/receipt.json)
