# 分发压测的 WAL 同步方式

独立数据库的串行探针在单次和两次写入时得到不同的同步方式排序。混合压测运行器原来没有切换入口，阶段回执也缺少数据库实际设置。

本地一次性 PostgreSQL 支持通过 `--wal-sync-method fsync` 或 `--wal-sync-method fdatasync` 选择同步方式。外部测试服务拒绝该参数。回执从 `pg_settings` 读取数据库实际设置，可与分时 WAL 计时核对。

```sh
python3 -m unittest discover -s perf/k6 -p 'test*.py'
```

修改前 CLI 报未知参数，外部实例保护回归失败。修改后 7 项通过。独立 Docker 实例回读确认 `wal_sync_method=fsync`，`fsync` 与 `synchronous_commit` 均为 `on`。

## 宿主休眠造成的计时偏差

macOS 休眠使 k6 报告的 120 秒预热耗时约为 1,665 秒。旧运行器会把它归入完成阶段。复现测试以 k6 退出 0 和该耗时重放，首次运行未观察到预期的拒绝。

运行器现在对已结束的阶段检查 k6 实际耗时，给 10 秒 k6 收尾窗口和 1 秒驱动开销。超过上限时停止聚合，并保留该阶段的原始 k6 JSON 及已完成阶段的回执。回归同时验证 10 秒收尾可用。 [休眠中断回执](../gates/evidence/f3-dist-20261205-fsync-host-sleep/receipt.json)
