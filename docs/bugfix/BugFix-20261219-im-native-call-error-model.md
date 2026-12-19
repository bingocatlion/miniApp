# BF-20261219-IM-282 TURN 原生探针仍使用旧 SDK 错误枚举

## 现象

`wire2_turn_grant_native` 在 SDK 错误模型迁移后无法编译，错误集中在 `Api`、`Auth` 和 `InvalidInput` 模式匹配。

## 修复

将 P2P 呼叫密钥示例的错误断言改为匹配 `SdkError { diagnostic: SdkErrorKind::..., .. }`，不改变呼叫目录合同和公开错误码。

## 验证

- `cargo build --locked -p mp-sdk-core --no-default-features --features p2p,updates --example wire2_turn_grant_native` 通过。
- 真实 Auth/WSS、临时 PostgreSQL、Redis 的 P2P 呼叫密钥目录合同 **1/1** 通过。
