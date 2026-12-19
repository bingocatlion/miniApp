# 分发压测的 PostgreSQL 检查点采样

分离 k6 容器后的满载复验触及服务容器 5 GiB 限额前，较慢的 WAL 采样区间记录了 135 次同步，平均 71.75 ms。同一阶段 API 匿名内存增长。原始诊断缺少检查点计数，因此需要补充同一时间轴上的写盘证据。

资源采样同时保留 `pg_stat_checkpointer` 的定时和请求次数、写盘与同步耗时、写入缓冲块及统计重置时间。阶段回执记录 `checkpoint_timeout`、`checkpoint_completion_target`、`max_wal_size` 的实际值，时间及大小保留 PostgreSQL 返回的单位。各计数为累计值，可按同一重置窗口计算增量。

隔离 PostgreSQL 17.12 上执行一次手动检查点，请求次数从 0 到 1，写入缓冲块从 0 到 69，统计重置时间一致。分发冷测回执同时保留 WAL、等待事件和检查点数据。

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s perf/k6 -p test_dist_baseline_resources.py -v
```
