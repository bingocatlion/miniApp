# BugFixIndex

每个 `fix:` 提交都必须在本表追加一行（`pr-check` 作业校验）。详情写在 `docs/bugfix/BugFix-YYYYMMDD-<slug>.md`，本表只做索引。

| 日期 | 编号 | 标题 | 影响模块 | 根因一句话 | 回归测试 | 详情 |
|---|---|---|---|---|---|---|
| 2026-10-31 | BF-20261031-01 | test-env 迁移不在事务内执行，`SET LOCAL` 失效 | scripts/migrate/test-env.sh | `psql` 逐条自动提交，与 diesel 每迁移一个事务的语义不一致 | `gen-diesel-schema.sh` 全链迁移（core + im） | [详情](docs/bugfix/BugFix-20261031-test-env-migration-transaction.md) |
