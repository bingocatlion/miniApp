# BF-20261219-IM-281 原生群探针错误匹配网络 ACK 丢失

## 现象

错误模型迁移后，群历史、群回复、群角色和 ACK 丢失恢复四个原生合同都在 `unknown ACK was not retained` 处失败。网关已提交群创建，探针随后关闭连接。

## 根因

探针通过 `RpcError::Network(...)` 构造 `SdkErrorKind::Network`，错误模型迁移时只把匹配改成了 `SdkErrorKind::NetworkError`。两者都是网络诊断，但枚举值不同，导致提交成功后的回执丢失没有进入耐久队列保留路径。

## 修复

将 `group_operations_native` 的 ACK 丢失断言改为匹配 `SdkErrorKind::Network`，保持探针注入的网络失败和 SDK 错误模型一致。

## 验证

- 原生群历史、ACK 丢失恢复、群回复、群角色四项真实 Auth/WSS/PostgreSQL 合同 **4/4** 通过。
- 群回复回执核对 `source_position=1`、`reply_position=4`、`reply_count=1`、幂等和离群拒绝。
- 三账号群资料及成员操作验收继续 **2/2** 通过。
