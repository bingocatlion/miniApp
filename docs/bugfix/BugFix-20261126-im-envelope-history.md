# BF-20261126-62 · Wire2 私聊历史

使用真实 Wire2 连接请求 `before_conv_seq = 9007199254741000` 时，服务器返回 `400 peer is required`。规范类型原本还走旧版按协议消息编号读取的路径。

按上游补充设计 §11.1 添加字段，使用已认证宿主、租户、账号和私聊对查询规范消息。PG17 的只读快照先确定可见会话头，再按主键范围读取由 `before`、`after`、`around` 或默认最新位置决定的页。返回原始消息信封和当前读者的发送方向。Rust `AccountSession` 支持显式选择新的会话坐标，已有旧欢迎消息继续使用原路由。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  --test message_envelope_sync_postgres_test -- --test-threads=1
cargo test --locked -p mp-im-protocol --features full --test message_envelope_contract_test
```
