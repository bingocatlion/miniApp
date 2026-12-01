# 收藏会话按应用和对端类型选取

旧版 `messages.getSavedDialogsById` 对群和频道分别执行父对端过滤。指定父群 612 时，同号频道 612 仍进入结果，测试返回两条。列表方法也会用其他应用的选择器匹配当前应用的裸 ID。 [兼容 RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/saved_dialogs.rs)

两条入口共用 `mp-im` 的选择规则。显式父对端、游标和批量 ID 先验证当前应用。父群或父频道限制类型及编号。重复 ID 只保留首项，按请求顺序返回。合法可见游标按活动时间及稳定对端键推进。例如从群 771 继续时，较早的同号频道 771 和频道 772 仍可出现在下一页。无匹配游标时使用请求日期和数字位置。

宿主提供当前应用内的群成员、频道成员及频道创建者快照。PostgreSQL 在映射的租户事务内读取这三类结果。应用验证完成后，宿主只为实际返回的条目加载顶部消息和资料。 [共享选择和回包](../../crates/mp-im/src/routing/dialog_state/saved.rs) [实库合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)
