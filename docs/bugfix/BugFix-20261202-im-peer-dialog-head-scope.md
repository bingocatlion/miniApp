# 指定私聊的顶部消息按会话双方选取

旧连接调用 `messages.getPeerDialogs` 时，私聊分支只按收件人取最近消息。测试请求中，账号 42 和 77 的顶部位置返回 33。位置 33 由另一账号发给 77，正确的顶部位置是 32。重复对端仍只产生一条会话，空会话返回顶部位置 0。 [兼容 RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/dialogs.rs)

旧连接和已协商 Wire2 的兼容 `result` 使用同一条原生近期私聊查询。PostgreSQL 在租户事务内按应用和双方筛选后按时间取最新记录。这包括只在元数据保存协议编号的旧消息。ScyllaDB 分方向按同一应用筛选发件方和收件方，合并后保留请求数量以内的最新记录。 [PostgreSQL 合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs) [ScyllaDB 合同](../../crates/mp-server/tests/storage_parity_contract_test.rs)

选择器解析和兼容 `Dialog` 投影进入 `mp-im`。宿主继续检查认证应用及群频道权限。Wire2 的规范 `state`、`items` 与旧版 `result` 并存。 [共享规则](../../crates/mp-im/src/routing/dialog_state/peer_dialogs.rs) [Wire2 合同](../../crates/mp-server/tests/support/envelope_sdk_acceptance.rs)
