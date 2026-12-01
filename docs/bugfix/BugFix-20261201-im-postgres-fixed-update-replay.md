# PostgreSQL 固定 Updates 事件可用原 ID 重投

本机实库用三个约束阻断账号 PTS、设备 QTS 和频道 PTS 日志写入。旧兼容消费者出错后，三个水位仍推进到了 7、4、9。已提交的去重记录也会让随后重投的同一事件被视为完成。

原生 PostgreSQL 计数路径在一条连接上将去重领取、单调水位更新和日志写入放入同一事务。已迁移的 `ab_im` 通过当前事件的应用绑定租户，传统独立 PostgreSQL schema 使用常规事务。事务提交后才报告领取结果。角色受限的宿主可使用原有启动入口。 [共享事务](../../crates/mp-im/src/updates/backends/diesel_unified_backend.rs) [宿主接线](../../crates/mp-server/src/updates/manager.rs)

实库回归在受限应用角色下启动消费者，注入写入故障并核对三个水位和日志。解除约束后重新创建消费者，重投原事件及带不同位置的重复 ID，验证每个分区只保留原位置的记录。其他存储组合、设备 SEQ 的区间恢复和历史死信修复仍分别跟踪。 [实库用例](../../crates/mp-server/tests/updates_postgres_runtime_test.rs)
