# 兼容撤回按会话分发

`messages.deleteMessages` 原先用账号近期消息页识别私聊接收人，用受影响会话快照识别群成员，然后把原始请求的完整 ID 列表发给每个账号。一次请求包含多个会话时，列表可含其他会话、重复项或并未删除的消息。双私聊回归的初次运行还发现内存测试仓储只查旧版 metadata，导致仅有原生协议 ID 的消息查不到。测试仓储现按原生 ID 优先读取。

兼容宿主在连接应用内按协议 ID 查找并授权，持久层仅删除选中的存储 UUID，返回已删除的 UUID。PostgreSQL 在应用租户事务内执行 `DELETE … RETURNING`。共享 `mp-im::routing::message_deletion::route_deletions` 按请求顺序向调用者及各自的私聊对端或群成员投影已删除消息。客户端只收到本账号的会话状态，PTS 步长随该账号的消息 ID 数量推进。

例如账号 42 撤回分别发给 71 和 72 的两条消息。两个收件人的补差各包含一条，各推进 1 个 PTS。调用者收到两条并推进 2 个 PTS。重复请求没有新的删除记录，也不再次发送。该契约适用于兼容 `messages.deleteMessages`。 [共享路由](../../crates/mp-im/src/routing/message_deletion.rs) [宿主回执回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/message_mutations.rs)

兼容宿主的 305 项消息 RPC 测试通过。9 项 PostgreSQL 17.12 租户合同通过，新增断言在 `ab_im_app` 角色下同时提交外应用 UUID 和重复 UUID，只返回本应用的一条实际删除结果。 [受限角色回归](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)
