# F7 iOS 全量桥接验收

F7 8.3 已通过。iOS 27.2 模拟器运行 DiminaKit 1.8.0、真实 Swift/Rust SDK 与 Release XCTest，全能力制品和关闭 P2P 的制品合计通过五项 XCTest。 [验收回执](../gates/evidence/f7-local-ios-bridge-catalog/receipt.json)

- 与 Android 共用的目录覆盖 **75 个一次性入口、6 条事件流、15 类失败样本**。实际 worker 验证账号、就绪、IM 三类首帧，以及六个模块在票据撤销后的终止事件。文件、媒体和 P2P 流的业务载荷随各模块验收。
- 回环服务核对宿主签名、S256 和真实 Wire2 设备签名。测试验证授权取消 `9003`、批准域名 HTTPS Bearer `200`、流内拒绝 `3801` 及溢出 `9015` 后从 `seq=1` 恢复。关闭 P2P 的制品返回 `9012 not_compiled`。
- 使用通过全量目录的同一 Release 制品运行 BR-06，预热 32 次后采样 1,000 次。处理器 p99 **0.012875 ms**，主线程回调 p99 **0.015666 ms**。重开订阅隔离及发布启动与两种拒绝回归也通过。

F7 已完成 **47/67 项**。实体设备矩阵继续由 F7 13.1 跟踪。 [复验步骤](../../examples/host-demo/ios/README.md#ios-全量桥接目录f7-83)
