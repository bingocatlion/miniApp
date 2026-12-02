# BF-20261202-19 平台会话的临时密码入口范围

- `account.getTmpPassword` 原先只判断 Wire2 调用者已经认证，随后根据请求字段生成旧版临时密码格式的回包。平台凭据及会话由 Auth 建立。
- 本机协议分发回归使用已验证的平台绑定，旧实现未返回预期的 501，断言失败。
- 迁入 `mp-im` 后，方法在处理请求字段及生成回包前检查平台绑定。本机分发回归确认平台会话返回 501，原有旧账号回包回归通过。平台设备凭据继续由 Auth 签发。

[平台会话与旧回包回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/account.rs)
