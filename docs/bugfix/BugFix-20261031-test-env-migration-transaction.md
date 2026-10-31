# test-env 迁移不在事务内执行，`SET LOCAL` 失效

- 日期：2026-10-31
- 影响模块：`scripts/migrate/test-env.sh`（一次性测试环境的 `migrate`）
- 发现于：f2 任务 6.15（测试环境改为应用 `db/migrations`）

## 现象

`MP_TEST_ENV_MIGRATE_IM=1` 时 `db/migrations/im/…_0100_ab_im_baseline` 失败：

```
WARNING:  SET LOCAL can only be used in transaction blocks
ERROR:  relation "ab_im.tenant_app_id_mappings" does not exist
```

## 根因

`apply_dir` 用 `psql < up.sql` 逐条自动提交执行。基线迁移依赖 `SET LOCAL`（只在事务内生效），而 `mp-migrate`（diesel）
总是把每个迁移放在一个事务里执行，所以生产路径正常、测试环境路径失败。两条路径的执行语义不一致。

## 修复

`apply_dir` 改用 `psql --single-transaction`，每个迁移文件与 diesel 一样在一个事务内执行；失败时整文件回滚。

## 防回归

- `MP_TEST_ENV_MIGRATE=1 MP_TEST_ENV_MIGRATE_IM=1 scripts/migrate/test-env.sh run -- true` 必须成功（`scripts/migrate/gen-diesel-schema.sh` 每次生成 schema 都会走这条路径）。
- 经验：凡是“另一条路径执行同一批迁移”的脚本，都要与 `mp-migrate` 的事务语义保持一致。
