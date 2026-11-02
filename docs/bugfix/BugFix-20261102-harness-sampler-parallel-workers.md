# 测试库串行建库断言把并行 worker 计为第二个迁移

- 日期：2026-11-02
- 影响模块：`crates/mp-server/tests/pg_test_db_harness_contract_test.rs`（`fresh_databases_are_created_and_migrated_one_at_a_time_per_process`）
- 发现于：agent-base 迁移收尾，im 严格全量

## 现象

全量负载下偶发 `saw 2 concurrent migrations`，单独运行稳定通过。

## 根因

采样查询统计 `pg_stat_activity` 中匹配库名、`state <> 'idle'` 的会话。迁移里扫系统目录的查询可能走并行计划，PostgreSQL 会启动 parallel worker。worker 在 `pg_stat_activity` 中带同一个 `datname`、状态为 `active`，于是一个迁移被计成了两个。im 迁移和 `roles.sql` / `rls.sql` 扫的目录更多，负载高时更容易出现。

## 修复

采样条件加上 `backend_type = 'client backend'`，只统计客户端会话。夹具的串行门控本身没有问题。

## 防回归

- 原用例保留；im 严格全量通过。
- 经验：用 `pg_stat_activity` 统计「连接 / 会话」时，必须按 `backend_type` 过滤 parallel worker、autovacuum 等后台进程。
