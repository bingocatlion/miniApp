# 兼容私聊浏览和回复计数

旧版 `messages.getMessagesViews` 按收件人读取近期记录。账号 42 查询与账号 77 的私聊时，来自 77 的消息 802 回执为零，其他私聊的 805 返回 91 次浏览，消息 801 的回复计数为 3。按双方授权范围读取后，802 返回 20 次浏览，805 的三个计数为零，801 返回浏览 12、转发 3、直接回复 2。 [消息 RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/history_queries.rs)

宿主检查租户及应用绑定，授权对端后使用已有的双向近期查询。PostgreSQL 在选择候选前检查租户、应用、双方和可见状态。兼容私聊回退仍归并双方记录，群与频道沿用会话读取。`mp-im` 使用已有元数据别名，按每个请求 ID 生成浏览、转发和回复计数。同条回复中的重复元数据别名只计一次，重复请求 ID 各占一个响应位置。计数仍使用最多 1,200 条近期候选，`increment` 返回 501。 [共享实现](../../crates/mp-im/src/routing/history/views.rs)

实库合同以受限 `ab_im_app` 直接调用兼容处理器，核对入站消息、出站回复、另一私聊、另一应用和重复项。仓储调用单独检查 900 条候选的请求不会被限制为 800。 [PostgreSQL 合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

本机兼容消息 RPC 309 项、PostgreSQL 17.12 租户合同 10 项、`mp-im/server` 独立编译和迁移依赖检查通过。
