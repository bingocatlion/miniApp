# Web SDK 的平台设备凭据

浏览器消息客户端需要由宿主提供既有 Wire2 授权。Rust 核心 SDK 已实现平台设备会话交换与续期，但 Web 客户端无法从设备会话调用这条路径。

`MessagingClient.configureProtocolRuntimeFromPlatform` 通过核心凭据提供者完成同源 Auth 请求、认证连接及续期。宿主签名回调获得待签名的字节，返回 64 字节 Ed25519 签名。平台设备号来自 Auth 及 Wire2 确认的会话。WSS 地址来自凭据响应。两个浏览器入口共用差量、发件箱及消息订阅装配。显式断开后停止续期。

测试用临时 Chrome 配置只信任本地 WSS 测试证书的公钥，使用 WebCrypto 设备签名调用实际 Auth。网关断开时保存的 PG17 恢复快照可核对续期后的有效期。Chrome 单测验证签名尺寸错误会在 HTTP 交换前拒绝。
