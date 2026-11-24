# f4 分析存储任务快照

本机交接路径中的 UakWeb 和上游服务目录不存在，当前仓库各引用的历史也未找到 `duckdb_impl.rs` 或 `clickhouse_impl.rs`。按 f4 设计 D-7 从 DuckDB schema 恢复实现。10.1 的来源说明待纳入 PR。

11.1 在 `analytics-duckdb` 下提供 `DuckDbAnalyticsStore`。本机用锁定 DuckDB 2.0.0 的动态库运行验证。初始化事务创建 `events`、`_meta` 和租户时间索引；读取通过同实例的独立连接和数据库只读事务执行。

RED 在真实构建中触发初始化未实现桩。运行测试覆盖重开后保留数据、拒绝读取路径的写入、建索引失败回滚和非法目录。

12.1 提供 `ClickHouseAnalyticsStore`。单实例和集群模板共用列定义与键。实库证明两次建表结果一致，并用两条同设备启动事件得到 DAU 1、启动次数 2。Rust 驱动使用显式 LZ4 兼容较新服务端。

两个分析 feature 同开，本机单元测试 15 例及 ClickHouse 实库合同 1 例通过。ClickHouse 单节点容器验收和 SA-05 双后端读写对照待补。来源与实现取舍见 [ADR-0009](../adr/0009-analytics-backends-reimplementation.md)。

11.2 已用 DuckDB 2.0.0 实库验证。Appender 与 `last_flush_id` 同事务，重开后同批重放与区间交叠不增行。用 outbox ID 唯一索引识别已写入事件，允许 PostgreSQL 延迟提交较小 ID。模拟检查点约束失败时 Appender 刷入的行一并回滚。补充启动、四种更新事件、批大小和顺序契约。DuckDB 专项共 7 例通过。

下一阶段处理 ClickHouse 批写、六项指标查询与双后端对照。PostgreSQL flusher 还需按实际处理 ID 标记，f2 14.2 继续跟踪完整 G4。
