# ScyllaDB 清理任务的原子状态切换

旧表根据状态分区。领取任务、写入终态、失败重入队都要跨分区搬行，快照校验与写入之间仍可能出现并发领取。新增 schema 合同在旧布局上因缺少稳定的任务 ID 主键失败。

新表 `cleanup_tasks_by_id` 使用 `id` 主键和 `status` 索引。领取、重试、更新分片和归档操作在同一行条件写入，按状态、分片、创建时间和重试次数校验当前尝试。 [ScyllaDB 轻量事务](https://docs.scylladb.com/manual/stable/features/lwt.html)

初始化停止旧写入后，分页复制旧任务，保留任务字段。若旧分区搬行中断产生多个状态行，优先保留已经结束或已经开始的状态，再考虑待处理行。条件插入保护已迁入任务。导入任务归档后保留一个 ID 记录，防止迟到的导入恢复已处理任务。回填结束后才写入就绪标记。

## 验证

- `mp-im` 基础套件 612 项和 Scylla 功能套件 639 项通过。
- 本地 Cassandra 5.0.9 实际执行 CQL。两条独立驱动连接验证就绪门禁、旧任务与重复状态回填、并发领取、重试上限、换分片、归档重跑和物理删除。
- 提交 `b043dcbd` 在隔离 Linux ARM64 上通过 ScyllaDB 5.4.9 实库复验。官方 ARM64 镜像清单为 `sha256:c525d20455a528c05fd47d5fbe7fb7075bfd53fb734f03cbf130c285e12d270c`。容器内 `scylla --version` 为 `5.4.9-0.20240703.fdcbbb85adcd`，CQL 的 `system.local.release_version` 返回兼容值 `3.0.8`。
- `updates_scylla_runtime_test` 的 12 项均实际执行，包括显式运行的 LWT 诊断和重开后恢复。旧任务迁移合同独立运行及全套复跑均过。`updates_store_parity_contract_test` 在 PG17.12 和 Scylla 上各通过 6 项。
