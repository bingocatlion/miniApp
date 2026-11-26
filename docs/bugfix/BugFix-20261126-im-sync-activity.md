# BF-20261126-25 已有基线的授权再次同步后仍记录旧活跃时间

PG17 中同设备的三个授权各有一行同步会话。已有基线的授权成功执行 `getState` 或 `getDifference` 后，`last_seen_at` 仍停在两小时前。

- 成功同步后按租户、宿主、用户、设备、授权 UUID 检查当前记录。`last_seen_at` 距数据库当前时间超过一小时时更新。保留 `created_at` 与 `first_state_at`，只触碰已有基线的授权。
- 差量读取仍在只读事务。刷新活跃时间使用独立事务，错误写入脱敏日志。缺少基线和超前游标保持原时间。
- Noise 与 PG17 验证两条成功入口、同一小时重复同步、同设备其他授权以及两个失败分支。

```sh
DATABASE_URL="$TEST_PG_URL" cargo test --locked -p mp-server --features im,redis-cache \
  --test message_envelope_sync_postgres_test \
  v2_sync_refreshes_only_the_active_authorization_once_per_hour -- --exact
```
