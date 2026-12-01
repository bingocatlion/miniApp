# 兼容置顶会话和顶部消息范围

旧版 `messages.getPinnedDialogs` 按对方账号读取最新入站记录，再把该记录放到当前私聊。置顶快照记录对方发来的消息时，响应可能包含第三方发给对方的较新消息。群和频道使用全局 ID 查询资料，缺少当前应用成员授权。 [RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/dialogs.rs)

宿主先按应用及账号读取快照，再校验群和频道的访问资格。显式应用内没有所有者的旧私聊行，需要有双方会话记录才会返回。旧协议连接继续使用账号应用编号回退。置顶顺序和原有响应字段由 `mp-im` 的共享投影构造。 [共享投影](../../crates/mp-im/src/routing/dialog_state/pinned.rs)

PostgreSQL 在限定双方后读取最近记录。顶部指针已记录时精确匹配，近期结果缺失时用应用索引补查，再核对消息所属会话。空指针选本会话按发送时间排序的最新有效记录，回包内的顶部 ID 与消息一致。实库合同覆盖同应用不同会话的相同编号、另一应用的相同编号，以及失去成员资格的群快照。 [实库合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)
