# BF-20261126-50 Wire2 握手缺少宿主 v2 能力投放

RED 使用正式网关的 `ProtocolServerConfig` 配置宿主，实际 Rust SDK 在 Noise 握手中提出 `im.envelope.v2`。`rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2)` 仍为 `false`。此前联合用例在测试中直接设置了全局协商策略。

节点启动后从同一宿主配置选择能力和校验凭据。启用项包含精确 `app_ref`、协议应用 ID 和租户 UUID。初始授权、延迟认证及恢复都在发出已认证 SESSION 或重放帧之前校验这一绑定。关闭宿主后的新连接根据重新启动的节点配置走旧协议，原 v2 恢复令牌按协商模式不符处理。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  should_apply_postgres_wire2_dm_push_and_offline_difference_in_the_sdk -- --test-threads=1
cargo test --locked -p mp-im-protocol --features full --lib
```
