# BF-20261127-08 · Web 规范私聊已读

Chrome RED 中，规范会话调用 `markRead` 得到未实现错误。旧 Web 已读入口只接收群聊或频道和旧消息 ID。

Web `MessagingClient.markRead` 使用调用实例的在线 Wire2 账号，将正十进制会话位置传给已验证的 Rust 账号方法。响应以字符串保留完整账号 PTS，`ptsCount` 为 0 或 1。未配置实例拒绝调用，临时断线返回 `NotConnected`。

浏览器回归检查超过 2^53 的会话和账号位置、输入校验、另一未配置实例隔离、一次 RPC 和断线时拒绝写入。两个公开 TypeScript 入口共享回执类型。
