# F3 撤销链清单缓存失效

2026-12-04 完成 F3 9.3 的清单令牌缓存验证。F3 目前 69/78。访问令牌与设备会话的正缓存及各撤销入口的对应失效仍需验收。

设备换钥和 R8 宿主封禁从各自的 PostgreSQL 撤销语句取得受影响的未过期摘要，事务提交后等待精确删键。R8 保留任务创建后签发的令牌及其他宿主的缓存。回滚保留原缓存。Redis 超时和并发写入旧绑定时，当前数据库状态仍约束每次鉴权。R7 执行用户确认的规则，暂停期间拒绝清单请求，恢复后有效的原令牌可继续使用。

本地 Docker PostgreSQL 17 和 Redis 的 10 项合同测试通过。真实注册进程在换钥失败时保留两个旧键，在重试提交后删除两键。受限 worker 完成 2,500 个 refresh 族的三批处理，最终批回滚时保留缓存，重试成功只删除旧宿主键。完成通知和 R7 撤销合同同批通过。

迁移 `0092` 从 `bca9d20b` 的 92 条核心迁移增量升级。迁移往返后，93 条核心迁移生成的 2,748 行结构指纹一致。旧撤销函数入口继续可用。

关闭默认功能，启用 `diesel-backend,im,redis-cache` 的 `mp-server` 独立编译检查通过。

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server --features redis-cache \
  --test device_key_repository_postgres_contract_test \
  --test device_registration_route_postgres_contract_test \
  --test oauth_revocation_worker_postgres_contract_test --no-fail-fast -- --test-threads=1
MP_PREV_RELEASE_REF=bca9d20b scripts/migrate/test-env.sh run -- scripts/migrate/reversibility.sh
cargo check --locked --offline -p mp-server --no-default-features \
  --features diesel-backend,im,redis-cache --bin mp-server
```
