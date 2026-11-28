# 启动票据上的账号和授权订阅

RED 在有效启动票据调用 `MPAuth.watch` 时返回 `9012 not_implemented`。小程序因此无法订阅后续的设备绑定或者 SDK OAuth 授权变化。

授权监听跟随启动票据。绑定前发送 `unbound`。绑定后根据实际未过期的 SDK access receipt 和本次启动批准的范围发出 `auth_changed`。事件体只携带账号状态和 scope。OAuth 返回 3414 时，发起兑换的同一容器收到 `authorization_revoked`。切换应用账号代次时，队列过滤旧账号的 scope 和撤销消息。票据关闭时以 `end` 结束。

Rust 签名测试验证真实 device session、PKCE、授权发放、虚拟时钟推进后的过期、平台确认的撤销和两个同应用票据的范围隔离。Chrome 通过真实 WASM 和 Dimina worker 验证绑定前后状态与重复取消。完整授权清单、显式撤销入口及管理 UI 仍由对应桥事件跟踪。
