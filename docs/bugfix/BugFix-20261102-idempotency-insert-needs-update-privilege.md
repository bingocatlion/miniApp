# 幂等记录写入需要 UPDATE 权限，非 platform 域的 app 角色写入失败

- 日期：2026-11-02
- 影响模块：`crates/mp-server/src/idempotency/store.rs`（`store::insert`），以及使用它的 `idempotency::tx::run`
- 发现于：f2 任务 9.3（编写幂等事务时核对 `db/roles.sql` 的授权）

## 现象

以 `mp_review_app` 等非 platform 域的 app 角色写幂等记录时报错：

```
permission denied for table idempotency_key
```

各业务域的 handler 都在自己的 `TenantTx` 里写这张表，所以只要某个域开启幂等写，该域的写接口在生产环境就会全部失败。

## 根因

- 任务 9.1 的 `store::insert` 用 `INSERT … ON CONFLICT … DO UPDATE … WHERE expires_at <= now`，意图是就地覆盖已过期的记录。
- PostgreSQL 执行 `ON CONFLICT DO UPDATE` 时要求 UPDATE 权限。`db/roles.sql` 只给 `mp_<d>_app` 授予 `SELECT, INSERT`，这与设计一致：过期记录由 `ttl_cleaner` worker 删除。
- `mp_platform_app` 是 platform 域自己的角色，对本 schema 有完整权限，所以用它测试也会通过。
- 契约测试以超级用户连接，绕过了所有授权，问题因此一直没有暴露。

## 修复

- `store::insert` 改为 `ON CONFLICT DO NOTHING`，只需要 INSERT 权限。并发重复请求仍会在主键上等待先到的事务结束，「只执行一次」的语义不变。
- 已过期但还没清理的记录继续占用它的键。`idempotency::tx::run` 遇到这种情况时回滚本次写入并返回 `TxOutcome::Conflict`（3900），同时记一条 warn 日志。客户端在 24 小时后复用同一个 `request_id`，本来就是另一个请求。
- 授权保持不变，仍然只有 SELECT 和 INSERT。

## 防回归

- `idempotency_repository_postgres_contract_test::insert_and_conflict_work_as_the_app_roles`：分别以 `mp_platform_app`、`mp_review_app`、`mp_release_app` 执行插入和冲突路径。
- `expired_record_is_ignored_and_still_holds_its_key`、`reuse_after_expiry_is_conflict_until_cleaned`：覆盖过期记录占用键的行为。
- 经验：写共享基础设施表的仓储测试，至少要有一例在非属主域的 app 角色下执行（`SET LOCAL ROLE mp_<d>_app`）。只用超级用户或属主角色测试，查不出授权问题。
