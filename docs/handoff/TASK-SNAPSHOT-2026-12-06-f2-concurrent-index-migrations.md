# F2 并发索引迁移

迁移门禁现在要求 `CREATE INDEX CONCURRENTLY` 和 `DROP INDEX CONCURRENTLY` 所在 SQL 文件各只有一条语句。同目录的 `metadata.toml` 显式设置 `run_in_transaction = false`。新增配置加入迁移锁，Rust 迁移器启动时也校验配置字节。已有迁移的 SQL 与 SHA-256 均保持原值。 [编写规则](../detailed-design/ops/cicd-and-migrations.md#62-规则)

修复前，两种本机脚本都在执行并发索引夹具时收到 PostgreSQL 报错 `CREATE INDEX CONCURRENTLY cannot run inside a transaction block`。静态检查还放行了缺少事务配置、同文件追加语句和仅删除配置的改动。回归用例覆盖这些情况，以及配置歧义、篡改、删除和向已锁迁移追加配置。

在不含其他会话改动的临时源码目录中，建立 `core/2026-12-06-000191_0191_concurrent_index_probe` 夹具。它在 `mp_search.search_outbox(tenant_id)` 上创建独立索引，回退时并发删除索引。

- 本机 Docker PostgreSQL 17 从 141 条迁移的快照升级到 142 条，启动角色与 RLS 重复应用幂等。完整回滚并重建后，4,748 行结构指纹一致。
- Docker 测试环境的预迁移入口和实际构建的 `mp-migrate up --set core,im` 均把索引建为有效。实际迁移器再次运行时应用了 0 条迁移。
- 在锁内容保持不变时，把夹具的配置改成 `true` 后重新构建。实际迁移器在连接数据库前以 `Changed` 拒绝执行。源码移位测试复验配置字节随新的源码路径加载。

夹具只用于临时数据库，本轮生产迁移清单仍有 282 个 SQL 文件。全库 expand-only 检查仍报告与改动前相同的 49 条告警，Node 套件的唯一失败仍是历史 0015 的两处普通索引。F2 6.13 的 CI 签收继续跟踪。 [任务清单](../../openspec/changes/f2-server-skeleton/tasks.md)
