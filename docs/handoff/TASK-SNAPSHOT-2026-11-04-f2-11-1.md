# 任务快照：f2-server-skeleton 11.1–11.5

- 日期：2026-11-04
- 任务：f2 第 11 组 11.1–11.5 已完成。
- OpenSpec：`openspec/changes/f2-server-skeleton/tasks.md` 第 95–99 行；当前总进度 66/84，11.1–11.5 已完成。
- 本轮状态：完成 11.1–11.5。`OutboxWriter` 覆盖四类 outbox；中继支持持久化退避与积压指标；`AsyncJobWriter`/fenced runner 提供持久异步任务；`PartitionMaintainer` 提供滚动分区、保留与归档安全编排。
- 架构确认：`TenantTx::run` 当前把裸 `PgConnection` 传入事务闭包；`design.md` §9 要求 `&mut TenantTxConn` 能力封装，覆盖 `search_outbox`、`analytics_outbox`、`webhook_delivery`、`mail_queue` 四表。租户 ID 应从事务上下文取得或由入口绑定，不能允许调用者伪造跨租户 ID。
- 阻塞处理：Cargo.lock 的 AWS / Smithy 组合偏离只读上游锁定版本，导致 `aws-runtime` SigV4 event-stream 代码 E0282。恢复兼容版本后记录为 BF-20261104-01，测试可编译。
- RED：`should_leave_no_outbox_row_when_business_tx_rolls_back` 在 PostgreSQL 上因显式 `todo!` 桩失败。
- GREEN：目标契约通过；`cargo test -p mp-server` 全量通过（单元与集成均通过，保留原有 2 项 ignored）；`cargo clippy -p mp-server --all-targets -- -D warnings` 通过；`openspec validate f2-server-skeleton --strict` 通过。
- 持久化退避：用户确认新增字段。迁移 `2026-11-04-000015_0015_outbox_retry_schedule` 为 search 增加 `next_attempt_at`，analytics 增加 `attempts` 和 `next_attempt_at`；统一退避 1s→30s。
- 验证：outbox 中继集成测试 3 项、监控端点目标测试、`cargo test -p mp-server` 全量测试、clippy、fmt、diff 与 OpenSpec strict validation 均通过。全量测试保留仓库原有 ignored 项。
- 异步任务验证：RED 时三个 PostgreSQL 集成场景均在 `todo!()` 桩处失败；GREEN 后成功完成、第三次失败转终态、接管时恢复旧 `running` 行均通过。mp-server 全量套件、clippy、fmt、diff 检查通过。
- 11.4 设计裁定：使用受限 SECURITY DEFINER DDL；审计 encoder/uploader 作为注入接口并失败时保留分区；`release_event` 按 NFR 永久保留。
- 11.4 验证：`partition_maintainer_test` 3 项通过，覆盖跨月计划、PG 日/月滚动、函数执行权限、归档成功/失败和回执；`cargo test -p mp-server` 全量、clippy、fmt、diff、迁移锁、OpenSpec strict validation 均通过。
- 运行边界：归档接口已提供 fenced 分页读取与稳定 `.parquet` key；实际 Parquet encoder/uploader 尚由应用层注入；`main.rs` 已注册 TTL cleaner，async job 与 partition worker 尚未组合。
- PostgreSQL 验证：`should_delete_5000_expired_keys_in_5_batches` 先因 `todo!()` 显式桩失败；实现后通过，断言 5 批各删除 1000 条并保留未来到期键。`cargo test -p mp-server` 全量通过（330 库、333 二进制、所有集成套件；原有 2 项 ignored），clippy `-D warnings`、fmt、diff、迁移锁和 OpenSpec strict validation 均通过。
- 权限：仅 `mp_platform_worker` 被授予 `mp_platform.idempotency_key` DELETE；其他表 TTL 项留给属主模块。
- 后续步骤：f2 第 12 组 12.1 分级限流。
