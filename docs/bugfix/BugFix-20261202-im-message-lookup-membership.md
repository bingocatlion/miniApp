# 按消息 ID 查询的当前成员资格

`messages.getMessages` 的近期候选原先只检查记录应用和消息 ID。应用索引允许原发送方读取群或频道记录。在退群或失去频道访问后，仍可通过已知消息 ID 读取发送记录。

`mp-im::routing::history::lookup::MessageLookupScope::can_read` 校验消息应用、解析后的目标应用和可见性。私聊允许同应用的发送方或收件方读取。群聊要求当前成员资格。频道沿用当前成员或有效创建者的读取权限。兼容宿主通过现有仓储提供两类群组查询，在一次 RPC 内按需取一次，近期和索引都使用同一状态。

## 回归

- 兼容 RPC 测试让退群记录落在近期候选，把退频道记录压出近期窗口。旧实现返回 `[9001, 9002, 9003]`，预期为 `[9003]`，其中 `9003` 为私聊消息。
- PostgreSQL 合同在 `ab_im_app` 角色下首次返回群、频道和私聊；撤销当前应用的两条成员资格后，只保留私聊。另一租户应用留有指向相同群和频道 ID 的成员记录。

本机兼容消息 RPC 套件通过 321 项，PostgreSQL 17.12 租户合同通过 19 项。用 `cargo test --locked -p mp-server --no-default-features --features diesel-backend,im,mq-nats --lib --test im_tenant_scope_postgres_contract_test --no-run` 构建测试程序，再运行完整兼容消息 RPC 模块和 PostgreSQL 合同。

[兼容 RPC 用例](../../crates/mp-server/src/messaging/message_ops_handlers/tests/history_queries.rs) [实库用例](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)
