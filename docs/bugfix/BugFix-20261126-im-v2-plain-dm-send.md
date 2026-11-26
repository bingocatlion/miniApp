# BF-20261126-47 IM v2 文本私聊批量发送

在本地 PostgreSQL 17 和真实 Noise 会话建立后，`messages.send` 的网关入口 RED 返回 `501 messages.send not implemented`。

按 zymi-windows 服务端详细设计 `8a8d18b` 的 §10，网关只接收已认证且完成同步基线的 v2 会话，并检查现有发送配额。迁移 0116 以租户、宿主及规范对话为持久键。会话行串行化序号和去重判定。存储层在一个事务写消息、会话列表、首次回执和双方 PTS，提交后才发布在线通知。同一宿主的接收方必须是有效账号，且同步反馈共用 `CONVERSATION_NOT_ALLOWED` 保护拉黑信息。

```sh
cargo test --locked -p mp-server --features im --test message_envelope_sync_postgres_test should_commit_plain_dm_batch_and_read_it_for_both_participants
```
