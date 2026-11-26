# BF-20261126-28 v2 恢复令牌丢失原连接的角色与闸门

实际 WebSocket 在旧的实现上复现问题。客户端建立媒体连接后断开，使用该连接的恢复令牌收到 `SESSION(RESUMED)`。连接管理器此时报告 `Pending`，媒体连接失去了原来的文件专用角色。

- 停止 WebSocket 时，先从协议在线表取出并移除连接，再与推送状态一起保存断开时的 v2 角色及闸门。恢复令牌仍然单次使用。服务端重新检查授权及 Noise 设备绑定。
- 认证后的新连接从恢复条目重建状态。媒体连接保持 `FileTransferOnly`。已开启闸门的主连接重放未确认推送并继续接收实时推送。其余 v2 连接从 `Pending` 开始。
- 已投递 QTS 随新连接重新计算。协商模式发生变化时，客户端可以用访问令牌登录并建立该模式下的初始状态。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --lib test_ws_v2_resume_restores_role_and_gate_but_restarts_delivery_tracking
cargo test --locked -p mp-im-protocol --features full resume_requires_the_same_envelope_mode
```
