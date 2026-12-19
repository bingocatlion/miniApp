# F7 Harmony 异步设备签名

2026-12-02 ArkTS SDK 接入平台配置和异步设备签名。NAPI 接收签名 Port 的 Promise，在真实 Rust 内核校验前等待结果，超时或关闭后忽略迟到回执。同步 Port 的既有接口继续通过回归。

macOS Node NAPI 与真实内核的两项回环合同通过。实际包装代码通过 TypeScript 兼容检查，并通过同一合同。C++ 测试共 21 项通过，arm64-v8a 和 x86_64 OHOS 原生库重新链接成功。

10.1 仍待 Harmony 系统密钥实现、ArkTS 构建和设备运行。应用会话 IM 继续由 12.1 验收。 [验收回执](../gates/evidence/f7-local-harmony-async-port-fa5c74fb/receipt.json) · [绑定说明](../detailed-design/sdk/bindings.md)

## Asset Store 安全存储

10.2 修复覆盖写入中断丢失旧值的问题。新别名经 Asset Store 新建，已有别名直接更新秘密值，保留访问条件和标签。实际包装源码在 API 12 夹具中通过 6 项，覆盖命名空间、二进制数据、缺键和删除，以及返回 9020 后保留旧值和重试。设备 Asset Store 和 ArkTS 构建待验。 [安全存储回执](../gates/evidence/f7-local-harmony-asset-port-c594ffde/receipt.json)
