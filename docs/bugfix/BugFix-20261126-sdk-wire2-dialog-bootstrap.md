# BF-20261126-60 · Wire2 SDK 新设备会话快照

真实 Wire2 SDK 连接完成首次差量并重开 SQLite 后，`get_dialog(1, 3301)` 返回空值。服务器在基线之前已有这条私聊，差量不包含已越过的位置。SDK 在完整的 Wire2 差量后发起 `messages.getDialogs`，原子保存会话及下一游标。现有本地列表和详情读取按已认证宿主、账号和设备分区的数据。

会话记录保留独立的 64 位规范消息位置和顶层信封。旧历史入口继续使用其原来的消息编号。实时和差量把新的规范顶层消息及计数与 PTS 同批提交，后到的快照读取不能覆盖并发已提交的新 PTS。快照本身不推进任何账号游标。较新的 SEQ 置顶条目仍能覆盖快照中的位置。

```sh
cargo test --locked -p mp-sdk-core --features im --lib --test wire2_envelope_sync
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  --test message_envelope_sync_postgres_test -- --test-threads=1
```
