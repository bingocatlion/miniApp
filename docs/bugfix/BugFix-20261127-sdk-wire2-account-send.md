# BF-20261127-01 Wire2 Rust 账号发送入口

## 复现与修复

原有网关联合测试需要直接编码并调用 `messages.send`。将测试改为通过 `AccountSession::messages_send` 调用时，最小签名桩在实际 Wire2 发送路径触发 `not yet implemented: Wire2 messages.send account API`。

公开账号入口检查当前连接的 `im.envelope.v2` 协商和 1 至 30 条批次范围，复用有类型的 RPC 请求及响应编解码。网关继续校验基线及会话权限。回执中的消息键、64 位位置和服务端错误保留原值。

## 回归用例

受限 PostgreSQL 17 的实际 Wire2 联合测试通过公开账号入口发送文本、位置和回复。旧客户端及未配置能力的宿主拒绝规范发送。空批次和 31 条批次由公开入口拒绝，正常回执仍保留大于 JavaScript 安全整数范围的消息位置。
