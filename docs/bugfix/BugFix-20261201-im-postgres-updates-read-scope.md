# PostgreSQL 账号和设备差量使用应用租户事务

本机 PostgreSQL 17 的 `ab_im_app` 能读取已推进的账号和设备同步水位。原来的 `updates.getDifference` 却无法返回已提交的更新。迁移后的日志表启用行级安全策略，要求查询事务设置 `ab.tenant_id`。

两个 PostgreSQL 适配器共用读取事务。迁移后的日志表通过应用 ID 查找租户，拒绝未绑定的应用和已固定的其他租户。列表、区间和计数同时按应用 ID 和分区键过滤。事务结束后 PostgreSQL 恢复连接原有设置，传统独立表仍按应用和分区读取。 [共享事务](../../crates/mp-im/src/updates/backends/journal_pg.rs)

运行态回归为两个租户写入同号账号和设备的不同更新，然后让单连接池交替服务两边的兼容差量 RPC。用例同时验证两种适配器的列表、区间和计数，以及固定租户的连接拒绝其他租户的请求。频道差量开放给受限应用角色前，兼容网关需要校验频道成员身份。 [运行态回归](../../crates/mp-server/tests/updates_postgres_runtime_test.rs)
