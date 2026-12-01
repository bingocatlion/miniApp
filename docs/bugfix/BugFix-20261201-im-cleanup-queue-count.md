# Updates 待处理清理队列按仓储计数

本机 PostgreSQL 17.12 回归经兼容宿主写入一条非活跃频道清理任务。仓储报 1 条待处理任务，原 `updates_cleanup_queue_size` 为 0。日志记录 `LIMIT must not be negative`。队列枚举传入 `usize::MAX`，在 64 位环境转换成 SQL 的负数 `LIMIT`。

宿主继续报告 0 号分片的待处理数，改用仓储的 `count_by_status`。计数失败时保留最近一次读数。实时调度采用 `mp-im` 的 `RetentionScheduler`，由仓储以确定性任务 ID 幂等提交。任务领取、失败重排和已完成任务清理由协调器与仓储负责。 [共享调度](../../crates/mp-im/src/updates/cleanup/scheduler.rs) [兼容宿主](../../crates/mp-server/src/updates/manager.rs)

PostgreSQL 回归覆盖真实入队与指标一致性。独立调度用例覆盖非零分片，重复提交后原领取状态及首次创建时间继续保留。 [PostgreSQL 回归](../../crates/mp-server/tests/updates_postgres_runtime_test.rs)
