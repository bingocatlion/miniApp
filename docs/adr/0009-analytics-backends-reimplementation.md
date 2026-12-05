---
status: proposed
date: 2026-11-24
contracts: []
changes: [f4-platform-adapters]
---
# ADR-0009 分析后端重建与连接约束

## 背景

F4 设计 D-7 落实分析决策 D4，允许从 UakWeb 取回旧实现，或按分析服务契约重写。本机交接指定的上游目录均不可用。复查 `miniApp` 各引用的新增记录，DuckDB 和 ClickHouse 的同名实现分别由 F4 提交 `ecfcea0b`、`4d730ee6` 加入。补充检查 `zymi-windows` 本机检出 `5e0706e5184c` 和各引用，仅在当前目录检到通用分析接口和看板配置，未找到这两个实现文件。

## 决定

按现有 D-7 取舍重写。DuckDB 读取使用同一实例的独立连接和事务级只读，写入连接保留给 flusher。ClickHouse 的单节点与集群从同一份列定义渲染，DAU 物化视图采用精确去重。锁定的 ClickHouse 客户端显式请求 LZ4。

## 后果

两套实现复用归一化事件与查询契约。ClickHouse 24 的 Compose 实库合同已验证鉴权连接、重复建表、批次重放和水位恢复。DuckDB 与 ClickHouse 的逐项读结果和 PostgreSQL outbox 验收由 SA-05 和 CT-24 跟踪。 [ClickHouse 回执](../gates/evidence/f4-clickhouse-compose-rust-20261205/receipt.json)

## PR 来源说明草稿

交接提供的本机 UakWeb 路径不可用，`miniApp` 历史与同架构的 `zymi-windows` 检出也未发现可取回的两个旧适配器。按 D4 选择基于现有分析数据契约重写 DuckDB 和 ClickHouse 后端。DuckDB 先实现本地文件存储，ClickHouse 先实现单节点和集群共用的 DDL。两端按 SA-05 的同一组事件和查询逐项对照，ClickHouse 24 的 Compose 鉴权、建表和重放合同已在本机通过。

## 影响的契约文件

服务实现说明更新于 `docs/detailed-design/services/mp-analytics.md`。API catalog 和 PostgreSQL 迁移契约沿用现有定义。
