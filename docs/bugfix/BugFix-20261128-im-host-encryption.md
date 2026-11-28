# UniFFI 和浏览器 IM 加密模式门禁

Rust 容器、UniFFI 和 Web 绑定复用 `ImEncryption::check_supported`。保留模式返回 9012。显式模式在连接建立、切换会话、交换凭据和请求宿主签名之前检查。

UniFFI 新构造器用异步接口进入持有 Wire2 的原生运行时。`PlatformImOpenError.EncryptionUnavailable` 暴露数值 `code`，`OpenFailed.reason` 暴露 PLAIN 建连失败的原有 SDK 错误类型。富错误字段避免使用 Kotlin `Throwable` 已占用的 `cause` 名称。

Web 拒绝使用 JS Error 的数值 `code`。Chrome 测试覆盖连接前拒绝，生成后的 JS 绑定覆盖 PLAIN 已连接时的拒绝，并在同一客户端继续完成令牌登记、退出和离线队列回归。
