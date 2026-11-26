# BF-20261126-34 首次同步前的明文私聊无法读取

补充设计 T-P2-02 要求在首次同步前写入的欢迎消息可从历史读取。生产发送处理器已写入消息，但 `messages.getHistory` 的私聊分支返回 501。切换到 `ab_im_app` 复验还发现，历史 RPC 的原有宿主授权会联查 `public.tenants`，受限角色收到 `permission denied for table tenants`。

历史 RPC 先通过现有的协议应用归属查询校验认证租户。消息仓储在租户事务内按租户、应用、双方账号和两个发送方向查询。查询在数据库内按有效协议消息 ID 应用上下界和偏移，过滤已删除的墓碑，再返回当前页。缺少原生私聊查询能力的仓储继续返回 501。

使用实际明文发送和 `ab_im_app` 读取回归。夹具覆盖两个发送方向、同一应用中其他对话、另一租户复用相同账号标识、认证租户与应用不匹配、已删除的消息和分页边界。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features im,redis-cache \
  --test im_send_atomic_postgres_test should_read_plain_history_only_for_the_authenticated_app_and_dm_pair -- --exact
```
