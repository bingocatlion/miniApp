# 私聊未读提及和近期位置的查询范围

旧版兼容消息按私聊对端的收件地址读取。账号 42 查询与账号 77 的私聊时，未读提及返回 `[703]`，近期位置返回 `[703, 701]`。另一段私聊中的 703 混入结果，77 发给 42 的记录未被读取。正确的未读提及为 `[702]`，近期位置为 `[706, 702, 701]`。已读的 706 仍属于近期位置。 [RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/history_queries.rs)

宿主先授权连接应用和对端。PostgreSQL 按租户、应用、双方账号和可见状态定位私聊，再按时间取有界候选记录。无原生读取的仓储归并双方近期记录。`mp-im` 按协议 ID 分页，沿用旧版提及和位置的元数据写法及文本标记，生成各方法的原有响应。未读提及排除出站消息和当前账号已读记录。 [共享实现](../../crates/mp-im/src/routing/history/recent.rs)

受限 PostgreSQL 合同为当前私聊及其他会话写入新的记录，确认四条上限在双方筛选后应用，另一应用及只含一方的记录均不占用名额。另验证缺少原生协议 ID 的记录仍可作为候选。 [实库合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

本机兼容消息 RPC 308 项、PostgreSQL 17.12 租户合同 10 项通过。`cargo check --locked -p mp-im --features server`、迁移生产依赖检查和 OpenSpec 严格校验通过。
