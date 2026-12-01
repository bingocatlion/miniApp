# PostgreSQL 同步 Updates 在同一事务提交位置和日志

受限应用角色调用宿主的同步 Updates 入口。在数据库拒绝三种日志写入后，账号 PTS、账号 SEQ、设备 QTS 和频道 PTS 从 0 分别推进到 1。

配置 PostgreSQL 原生计数器时，兼容宿主将原生日志后端注入共享写入器。账号写入在同一事务分配 PTS、分配需要的新 SEQ 并提交日志。已经给定位置的账号、设备和频道更新共用固定位置的事务，按需要同时领取去重 ID。所有日志写入在应用租户事务执行，固定租户和分区应用必须与更新相符。两个 PostgreSQL 适配器继续提供各自原有的更新字段。 [共享事务](../../crates/mp-im/src/updates/backends/diesel_unified_backend.rs) [宿主装配](../../crates/mp-server/src/updates/manager.rs)

实库回归在每条日志上注入约束失败，核对四个位置都保持为 0。解除约束后，由同一宿主、同一受限角色再次执行并立即读回三条日志。回归同时覆盖两个适配器的直接追加及分区应用不匹配。外部计数器组合和写入前已经独立提交的位置由各自调用路径处理。 [本机实库回归](../../crates/mp-server/tests/updates_postgres_runtime_test.rs)
