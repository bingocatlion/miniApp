# 兼容置顶和重排的写入范围

旧版群或频道置顶在存储前只解析了对端 ID。加入到其他应用的同账号可以修改当前应用的共享快照。批量顺序也会加入已失权的历史群。已有回归确认缺少成员访问时旧接口仍确认成功。 [RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/dialogs.rs)

生效应用决定协议选择器和仓储分区。群校验本应用成员，频道校验本应用成员或创建者。显式重排请求逐一校验后才提交，合并时只追加仍可访问的快照。同一授权顺序同时驱动仓储和 Updates。对端解析、去重和协议更新进入 `mp-im`。 [共享置顶逻辑](../../crates/mp-im/src/routing/dialog_state/pinned.rs)

PostgreSQL 和 ScyllaDB 的写入以完整应用、快照所有者和对端坐标修改顺序字段。兼容群和频道使用共享快照，私聊优先使用账号行并允许已有历史行回退。PostgreSQL 的批量重排在一个租户事务内完成，实库合同注入后续写入失败并验证先写行回滚，PTS 保持原位置。 [实库回归](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)
