# F7 Harmony 异步设备签名

2026-12-02 ArkTS SDK 接入平台配置和异步设备签名。NAPI 接收签名 Port 的 Promise，在真实 Rust 内核校验前等待结果，超时或关闭后忽略迟到回执。同步 Port 的既有接口继续通过回归。

macOS Node NAPI 与真实内核的两项回环合同通过。实际包装代码通过 TypeScript 兼容检查，并通过同一合同。C++ 测试共 21 项通过，arm64-v8a 和 x86_64 OHOS 原生库重新链接成功。

10.1 仍待 Harmony 系统密钥实现、ArkTS 构建和设备运行。应用会话 IM 继续由 12.1 验收。 [验收回执](../gates/evidence/f7-local-harmony-async-port-fa5c74fb/receipt.json) · [绑定说明](../detailed-design/sdk/bindings.md)
