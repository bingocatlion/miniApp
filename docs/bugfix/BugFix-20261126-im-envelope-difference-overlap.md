# BF-20261126-24 同连接的差量请求重叠进入存储

真实 Noise 握手后的首个 `getDifference` 在 PG17 等待基线表读取时，同连接的第二个差量请求也进入等待。释放 PostgreSQL 锁后，两个请求都返回成功。

- 每条 transport 连接持有独立的差量槽，两条 RPC 分发路径均传递当前连接的同一份状态。有效请求在借用数据库连接前竞争差量槽，重叠请求立即返回 `409 SYNC_DIFFERENCE_IN_PROGRESS`。
- 参数校验先于差量槽竞争，位置或上限无效时仍返回 400。处理器退出时释放槽。另一条认证连接即使共用设备和授权 UUID 也可独立续拉。
- 验证时先从 `pg_locks` 确认首个请求已阻塞，再从另一条分发路径发起同连接请求。随后确认另一条连接进入 PostgreSQL，并在释放锁后完成原请求和重试。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --test message_envelope_sync_postgres_test \
  v2_difference_rejects_overlaps_only_on_the_same_connection -- --exact
```
