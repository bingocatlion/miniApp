# F7 iOS Dimina 宿主桥

2026-12-02 完成 8.1 的一次性调用适配。iOS 27.2 模拟器通过真实 DiminaKit v1.8.0 容器调用 SDK，XCUITest 1 项通过。握手成功，票据与应用声明不符返回 1302，参数字段大小写违反合同返回 1001。拒绝回调保留请求 ID。JS SDK 24 项测试及类型检查通过。

DiminaKit 的按键读取接口经 `data.request` 传递请求。iOS 依据启动票据及其应用绑定判定一次性调用的权限。全局订阅入口未提供绑定票据，流式桥由完整容器验收继续跟踪。

[验收回执](../gates/evidence/f7-local-ios-dimina-bridge/receipt.json) · [宿主接入与复验](../../examples/host-demo/ios/README.md)
