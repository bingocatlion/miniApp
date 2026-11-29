# BF-20261130-01 独立 IM 网关在线会话撤销

独立网关在 Noise 握手时验证平台凭据。连接建立后，宿主会话撤销的 Redis 通知和 PostgreSQL 定时复查仍由兼容网关维护。独立进程中的已认证设备因此可以在宿主会话撤销后保持连接。

## 复现

使用生产迁移运行器初始化 PostgreSQL，以受限登录启动独立 Auth 和两台独立 WSS 网关。接收者跨网关恢复会话并补齐消息后，撤销宿主会话并运行真实 OAuth 撤销 worker。测试收到 `host_session_revoked` 事件，在五秒期限内未收到加密的终态和 WebSocket 关闭帧。断言报错为 `online connection did not receive REVOKED followed by policy close`。

## 修复

两种网关使用 `mp-im` 内的同一套在线授权复查。连接登记只保存状态和出站队列的弱引用。Redis 事件触发 PostgreSQL 批量复查，每 30 秒的定时复查覆盖未送达的事件。发送终态之前在连接锁内核对身份，避免并发刷新凭据时关闭新授权。复用 Wire2 的加密终态和后续关闭顺序。

## 回归

`should_deliver_and_catch_up_with_separate_auth_and_gateway_processes` 覆盖四种情形。只有 Redis 提示时连接保持可用。真实撤销通知在五秒期限内触发加密终态及 WebSocket 1008，另一账号仍可调用 RPC。停止事件发布后撤销第二个会话，测试要求在 35 秒内由 PostgreSQL 定时复查关闭。兼容入口复跑两条既有撤销合同。
