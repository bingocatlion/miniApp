# BF-20261126-55 Wire2 规范私聊重排未生效

实际 Wire2 RPC 返回成功后，RED 从 PostgreSQL 读到第一项规范私聊的置顶排序值为 0，预期为 2。现有重排写入旧对话表，规范会话仍保持原顺序。

按 `zymi-windows@8a8d18b` 服务端补充设计第 9.1、9.3 节和信封架构附录 A.6，默认文件夹的规范私聊重排按账号串行。事务先清理受影响行的旧位置，再写新位置，以支持交换唯一排序值。发生变化的会话各写入 `DialogPinnedState`，完整重排列表另写入 `PinnedOrderState`。状态提交后才发布通知。

受限 PG17 与 Wire2 SDK 的联合用例覆盖请求去重、非强制追加、强制移除和空顺序、其他账号隔离、非默认文件夹及混合请求拒绝。注入最后一个状态条目写入失败，验证会话、SEQ 和发布队列仍处于提交前的状态。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  --test message_envelope_sync_postgres_test -- --test-threads=1
```
