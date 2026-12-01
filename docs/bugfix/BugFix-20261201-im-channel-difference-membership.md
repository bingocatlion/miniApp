# 频道补差先校验成员权限

原兼容 `updates.getChannelDifference` 有已认证账号就会查询频道水位及差量。新回归在未装配成员权限的处理器上预期得到 403，原实现未返回该结果。PostgreSQL 的频道日志及成员表同时要求在事务内选择租户。

共享 RPC 从认证连接取得应用和账号，核对频道选择器显式携带的应用 ID，随后调用宿主的成员授权。兼容宿主按应用查询有效频道，允许创建者和有效成员。拒绝发生在 PTS 和日志查询之前。两种 PostgreSQL 适配器按应用租户读取频道日志，频道和成员查询也使用应用租户事务。 [共享 RPC](../../crates/mp-im/src/updates/rpc.rs) [宿主接线](../../crates/mp-server/src/messaging/updates_handlers.rs)

实库回归通过实际注册的 RPC，以 `ab_im_app` 检查创建者和有效成员得到已持久化的更新。用例同时检查非成员、封禁、移除成员和应用不匹配均返回 403，并从旧 PostgreSQL 适配器读回相同频道更新。 [回归用例](../../crates/mp-server/tests/updates_postgres_runtime_test.rs)
