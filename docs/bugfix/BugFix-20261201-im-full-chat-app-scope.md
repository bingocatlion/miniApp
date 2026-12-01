# 完整群资料按认证应用读取

旧 `messages.getFullChat` 使用无应用参数的成员检查、群号查找和分页。新回归复现了调用方在应用 A 的成员关系被用于应用 B 的同号群。兼容入口现在先核对认证租户与应用绑定，按同一应用查询成员资格、群资料及每一页成员。拒绝访问时返回原有权限错误。 [兼容 RPC 回归](../../crates/mp-server/src/messaging/message_ops_handlers/tests/history_queries.rs)

PostgreSQL 群资料、成员检查和成员分页复用应用租户事务。成员页以加入时间和账号 ID 排序，保证时间相同的记录能稳定跨页。ScyllaDB 的显式应用成员分页使用同一排序。`mp-im` 归并分页并编码群角色、邀请人、加入时间和用户条目。诊断记录使用应用、群号和成员数量。 [共享实现](../../crates/mp-im/src/routing/chat_details.rs)

实库合同使用 `ab_im_app`，在同一个连接池交替读取两个租户的请求。当前群含 202 名同一时间加入的成员，覆盖两页。核对其他应用的同群号成员不授权读取，也不会进入当前群列表，并检查请求结束后连接已清除当前租户。 [PostgreSQL 合同](../../crates/mp-server/tests/im_tenant_scope_postgres_contract_test.rs)

本机兼容消息 RPC 310 项、PostgreSQL 17.12 租户合同 11 项通过。`mp-im/server` 独立编译和兼容宿主 ScyllaDB 组合编译通过。
