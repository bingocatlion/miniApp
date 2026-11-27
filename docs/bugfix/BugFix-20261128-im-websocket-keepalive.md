# BF-20261128-12 · 原生 IM 的 WebSocket 心跳

本地 Auth 与 PG17 的 20 分钟长连测试在网关发出首次 WebSocket Ping 时断开。SDK 将传输层 Ping 交给了仅接受 Wire2 二进制数据的错误分支，接收循环随即退出，续期任务也停止。

原生 WebSocket 读取循环消费 Ping 和 Pong 控制帧。继续轮询让 tungstenite 写出其自动排队的 Pong，之后将二进制数据交给 Wire2。收到文本应用帧时仍按 `WIRE_UNEXPECTED_FRAME` 报错。

本地 TCP 上的 WebSocket 回归先发 Ping，等 SDK 返回相同载荷的 Pong，再发带外 Pong 与二进制数据。RED 命中 `Only binary wire2 frames are supported`，修复后应用数据可以继续读取。

20 分钟用例使用标准 900 秒 OAuth 凭据和系统时钟，每 5 秒复核认证状态、会话对象与 Wire2 心跳，等待原连接自动续期。它标记为长耗时用例，使用下列命令单独运行。

```sh
cargo test --locked -p mp-server --features im \
  --test im_platform_device_id_postgres_test should_keep_platform_im_online_for_twenty_minutes \
  -- --ignored --exact --nocapture
```

2026-11-28 本地完整重跑通过，耗时 1,202.98 秒。标准 900 秒凭据续期一次，原 Noise 会话、认证状态和心跳在整个测试窗口内保持正常。
