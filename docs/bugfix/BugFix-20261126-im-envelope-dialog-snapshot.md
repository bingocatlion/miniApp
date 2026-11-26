# BF-20261126-57 Wire2 新设备读不到已有规范私聊

RED 用真实 SDK 在新设备完成首次同步后调用 `messages.getDialogs`。响应中的规范会话数为 0，预期是 2。规范私聊和置顶顺序已经提交到 PostgreSQL，旧版列表只查询旧会话行。

按 `zymi-windows@8a8d18b` 服务端补充设计第 11.3 节与 G31 接入 `DialogItem`、完整账号位置和毫秒游标。会话排序键和游标比较统一使用毫秒精度，在时间相同时按规范会话 ID 比较。读取账号位置、会话和顶层消息共用只读 PostgreSQL 快照。旧欢迎消息继续由首屏的旧投影提供。

联合用例覆盖受限 PG17 与真实 Wire2 下的新设备、同步前返回 428、置顶顺序、账号隔离、同毫秒分页、非法游标和超过 JavaScript 安全整数的顶层消息位置。默认文件夹提供规范 PLAIN 私聊，SDK 快照落库由同步任务跟踪。

欢迎消息用例沿同一连接追加列表尾页时，RPC 请求编号须严格递增。尾页用编号 5，随后的差量用编号 6，避免网关先按 `MSG_REQUEST_ID_REUSED` 关闭连接。

```sh
cargo test --locked -p mp-server --features im --test im_send_atomic_postgres_test \
  --test message_envelope_sync_postgres_test -- --test-threads=1
cargo test --locked -p mp-im-protocol --features full --test message_envelope_contract_test
```
