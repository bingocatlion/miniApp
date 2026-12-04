# BF-20261204-F3-LAUNCH-TX-01 · 启动票据事务

启动检查进入租户事务后，PostgreSQL 锁定租户、宿主和设备，票据插入原先又开启同租户 savepoint 并设置租户变量。新增的 PostgreSQL 17 合同记录 Diesel 事务开始事件。首次运行得到 `[1, 2]`，预期 `[1]`。

授权签发在现有租户事务内直接插入票据摘要。独立签发入口自己启动租户事务。受限数据库账号的用例观察到单一签发事务，验证了设备并发吊销、插入约束失败时回滚及同连接复用。票据摘要与到期清理合同同批运行。

以下命令在本机一次性 Docker 数据库执行，三组共 20 项通过。 [回归用例](../../crates/mp-server/tests/launch_check_device_postgres_contract_test.rs)

```sh
scripts/migrate/test-env.sh run -- cargo test --locked -p mp-server \
  --features redis-cache,tenant-audit \
  --test launch_check_device_postgres_contract_test \
  --test launch_ticket_repository_postgres_contract_test \
  --test launch_check_decision_test --no-fail-fast -- --test-threads=1
```
