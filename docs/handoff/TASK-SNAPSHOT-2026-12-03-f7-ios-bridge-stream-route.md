# F7 iOS 桥接订阅阶段验收

本轮接通 iOS 宿主的 Dimina 桥事件回调。真实 worker 在每次启动中用同一条物理回调领取两个 `MPAuth` 逻辑订阅的首帧并取消。关闭后重新启动，新路由继续接收事件，裸 `onEvent` 与旧路由收不到事件。 [验收回执](../gates/evidence/f7-local-ios-bridge-stream-route/receipt.json)

- iOS 27.2 ARM64 模拟器、DiminaKit 1.8.0、Release XCTest，在本机回环服务上通过订阅、BR-06 和发布启动与拒绝共三项。修复前同一订阅测试在缺少启动路由的断言处失败。
- BR-06 预热 32 次后各采样 1,000 次，处理器 p99 为 **0.014583 ms**，主线程回调 p99 为 **0.027584 ms**。
- JS SDK 通过 28 项测试、类型检查、CommonJS 入口与包体积预算。

F7 已完成 46/67 项。F7 8.3 的剩余工作是把共享目录的其他模块与失败样本接入 iOS XCTest。实体设备验收继续在设备矩阵中跟踪。 [复验步骤](../../examples/host-demo/ios/README.md#启动订阅和旧路由隔离)
