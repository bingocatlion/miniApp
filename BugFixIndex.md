# BugFixIndex

每个 `fix:` 提交都必须在本表追加一行（`pr-check` 作业校验）。详情写在 `docs/bugfix/BugFix-YYYYMMDD-<slug>.md`，本表只做索引。

| 日期 | 编号 | 标题 | 影响模块 | 根因一句话 | 回归测试 | 详情 |
|---|---|---|---|---|---|---|
| 2026-10-31 | BF-20261031-01 | test-env 迁移不在事务内执行，`SET LOCAL` 失效 | scripts/migrate/test-env.sh | `psql` 逐条自动提交，与 diesel 每迁移一个事务的语义不一致 | `gen-diesel-schema.sh` 全链迁移（core + im） | [详情](docs/bugfix/BugFix-20261031-test-env-migration-transaction.md) |
| 2026-11-02 | BF-20261102-01 | mp-migrations 连接在 `connect_timeout` 下 panic | crates/infra/migrations | diesel-async 默认运行时未启用计时器 | `serving_role_gate_test` | [详情](docs/bugfix/BugFix-20261102-migrations-connect-timeout-panic.md) |
| 2026-11-02 | BF-20261102-02 | 幂等记录写入需要 UPDATE 权限，非 platform 域写入失败 | crates/mp-server/src/idempotency | `ON CONFLICT DO UPDATE` 要求 UPDATE 权限，app 角色只有 SELECT、INSERT；测试以超级用户运行未暴露 | `insert_and_conflict_work_as_the_app_roles` | [详情](docs/bugfix/BugFix-20261102-idempotency-insert-needs-update-privilege.md) |
