# BF-20261126-53 Wire2 规范私聊置顶缺少 SEQ

真实 SDK 调用 `messages.toggleDialogPin` 后，RED 在 PG17 中读取 `dialog:dm:11:30:pinned`，条目数为 0，预期为 1。旧处理器只写旧版对话仓储和更新流，规范会话缺少置顶顺序和对应 SEQ。

补充设计来自 `zymi-windows@8a8d18b` 的服务端设计第 9.1、9.3 节与信封架构附录 A.6。按业务行与状态队列同事务的规则，打开租户事务后锁会话行和账号计数。会话置顶顺序、SEQ 和按键合并后的 `StateEntry` 一起提交。提交后广播 `UpdateState`，回滚时无事件。取消置顶用内联 protobuf 默认值，空字节仍是完整值。

联合用例经受限 IM 角色调用真实 Wire2 RPC，验证对端宿主检查、SQLite 实时读取、触发器注入失败回滚，以及只用差量恢复取消置顶。状态载荷在推送链路日志中使用类型名称。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  --test message_envelope_sync_postgres_test -- --test-threads=1
```
