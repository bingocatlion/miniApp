# BF-20261128-13 · 原生 IM WSS

Auth 签发 `wss://` 网关地址时，原生 SDK 的 WebSocket 依赖只有握手和普通流功能。TCP 回归在读取 TLS 首包时收到 EOF。IM 构建启用 WebSocket Rustls 及证书根校验后，同一用例收到 TLS ClientHello。

SDK 宿主入口使用 Auth 回执的 WSS 地址、Noise 公钥、协议 App ID 和设备范围完成首连，并在当前通道启动续期。本地回归在独立测试进程配置证书信任，运行真实 OAuth、PG17、TLS WebSocket 和 Noise 网关。Bearer 账号取得信封 v2 会话，续期后继续使用同一 Noise 通道。
