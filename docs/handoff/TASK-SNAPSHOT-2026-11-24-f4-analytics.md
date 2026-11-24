# f4 分析存储任务快照

本机交接路径中的 UakWeb 和上游服务目录不存在，当前仓库各引用的历史也未找到 `duckdb_impl.rs` 或 `clickhouse_impl.rs`。按 f4 设计 D-7 从 DuckDB schema 恢复实现。10.1 的来源说明待纳入 PR。

11.1 在 `analytics-duckdb` 下提供 `DuckDbAnalyticsStore`。本机用锁定 DuckDB 2.0.0 的动态库运行验证。初始化事务创建 `events`、`_meta` 和租户时间索引；读取通过同实例的独立连接和数据库只读事务执行。

RED 在真实构建中触发初始化未实现桩。运行测试覆盖重开后保留数据、拒绝读取路径的写入、建索引失败回滚和非法目录。

DuckDB 的 Appender、持久化水位、Active Devices 等查询和 ClickHouse 双后端对照仍待验收。f2 14.2 仍跟踪完整 G4。
