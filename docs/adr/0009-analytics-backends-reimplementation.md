---
status: proposed
date: 2026-11-24
contracts: []
changes: [f4-platform-adapters]
---
# ADR-0009 分析后端重建与连接约束

## 背景

f4 设计 D-7 允许从 UakWeb 取回旧实现，或按分析服务契约重写。本机交接指定的上游目录均不可用，当前仓库各引用的历史无 `duckdb_impl.rs` 或 `clickhouse_impl.rs`。

## 决定

按现有 D-7 取舍重写。DuckDB 读取使用同一实例的独立连接和事务级只读，写入连接保留给 flusher。ClickHouse 的单节点与集群从同一份列定义渲染，DAU 物化视图采用精确去重。锁定的 ClickHouse 客户端显式请求 LZ4。

## 后果

文件和建表接口已能用真实引擎验证。业务事件写入、幂等水位、保留期和六项读查询按 SA-05 补齐后进行双后端对照。

## 影响的契约文件

服务实现说明更新于 `docs/detailed-design/services/mp-analytics.md`。API catalog 和 PostgreSQL 迁移契约沿用现有定义。
