# BF-20261128-02 · IM 旧账号 RPC 退役

## 复现

通过真实 WebSocket 完成 Noise_XK 握手，在待认证状态调用 `auth.signUp`。网关仍注册旧账号处理器，Wire2 在分派前返回 `AUTH_REQUIRED`（1）。预期是 `METHOD_NOT_SUPPORTED`（12）。

## 修复

网关停止注册 27 个独立账号凭据方法。接收 Wire2 REQUEST 时先检查退休编号，返回协议错误后结束该请求。编号继续保留在协议定义，RPC 清单生成器记录名称及编号。认证后的会话退出仍通过现有 `auth.logout` 和 `auth.logOut` 注册。

## 验证

真实 Wire2 连接逐个调用清单中的 27 个编号，全部返回 12。实际网关的普通与流式处理器均无这些注册。前后对比 `mp_auth.mp_user`、`mp_im.user_map` 和 `public.users`，行数保持原值。

认证单测 34 项、RPC 清单 15 项、PG17 身份 13 项、消息同步 13 项、路由 4 项和原生 SDK 令牌换绑及登出 1 项全部通过。
