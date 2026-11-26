# BF-20261126-36 受限角色的会话列表看不到已发送私聊

T-P2-02 要求首次同步前发送的欢迎消息能在会话列表中出现。旧版发送已经持久化消息，`ab_im_app` 调用 `messages.getDialogs` 却读到零条会话。会话快照和消息读取会独立从池中取连接，原调用缺少事务级租户上下文。

Diesel 仓储用宿主映射建立租户事务。会话快照按宿主、所属账号与对端读取和写入。会话列表的顶部消息读取和没有快照的旧消息回退也按同一宿主查询。旧版回退加载私聊时核对双方账号。查询在池连接归还前结束事务，租户上下文随事务释放。

PG17 回归在受限角色下发送和读取非默认宿主的明文私聊，覆盖会话顶部消息、默认文件夹、其他租户复用账号、同宿主其他账号的快照，以及从没有快照的旧消息重建列表。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im,redis-cache \
  --test im_send_atomic_postgres_test should_list_the_pre_sync_welcome_in_the_recipient_dialog_under_rls -- --exact
```
