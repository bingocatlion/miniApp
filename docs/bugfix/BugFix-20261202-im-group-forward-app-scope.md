# 兼容转发按应用授权来源群和目标群

`messages.forwardMessages` 解析来源和目标后直接构造写入计划。回归确认群转发在缺少成员仓储时仍能进入写入，原实现未通过 403 断言。 [RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/send.rs)

共享路由现在要求对来源和目标中涉及的每个群进行成员检查。同群只查询一次。宿主以写入消息的应用查询成员，403 在消息、PTS 和 outbox 写入前返回。成功的群转发沿用引用载荷、发送方账号更新和 `random_id` 幂等。 [共享路由](../../crates/mp-im/src/routing/send/batch.rs)

实库合同分别以跨应用成员身份使用来源群和目标群，核对拒绝后没有新记录、位置分配或投递。合法转发及重试只落一条消息和一条 outbox，发送方 PTS 计数只推进一次。`UpdatePtsChanged` 沿用原回执规则。 [PostgreSQL 合同](../../crates/mp-server/tests/im_send_media_channel_postgres_test.rs)
