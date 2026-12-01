# 兼容会话列表先按应用授权再分页

旧入口在首屏用所有快照计数，也可为当前账号没有成员资格的群返回资料和消息。偏移页在定位游标前截断可能漏掉后续会话。回归中，当前应用只有两个可见群，旧入口返回总数 3。 [兼容 RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/dialogs.rs)

宿主按认证应用和账号查询群成员。PostgreSQL 在映射租户事务内读取群和成员记录。群、频道及私聊快照通过各自的授权后才参与计数和排序。分页前应用置顶、活动时间和同序键规则。宿主只为选中的行加载消息和派生计数。 [宿主入口](../../crates/mp-server/src/messaging/message_ops_handlers/dialogs.rs)

`mp-im` 共享排序、游标及回复类型。旧游标仍可用已授权但后来删除的群快照作为边界。未获授权或来自其他应用的游标只能使用请求中的日期和消息位置。例如有两个可见群且每页一条时，两页都报告总数 2。 [共享规则](../../crates/mp-im/src/routing/dialog_state/list.rs) [PG 受限角色回归](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)
