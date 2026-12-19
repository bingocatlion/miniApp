# F2 PostgreSQL 同步复制告警

副本数据库仍可连接、WAL 接收器断开并且已回放到最后接收位置时，postgres_exporter 可以同时报告 `pg_up=1` 和 `pg_replication_lag_seconds=0`。旧规则因此漏报。Prometheus 规则回归在第 5 分钟预期有一个同步副本告警，实际返回空列表。 [复制延迟指标定义](https://github.com/prometheus-community/postgres_exporter/blob/v0.15.0/collector/pg_replication.go) [规则回归](../../crates/mp-server/config/prometheus/alerts.mp.tests.yml)

本地监控栈的 postgres_exporter 通过独立查询读取 `pg_stat_wal_receiver`，输出 `pg_wal_receiver_streaming`。`A-PG-REPL` 对标记为 `replication_role="sync"` 的目标在该值持续为 0 两分钟后触发。规则用例核对等待窗口、恢复和异步副本的标签范围。 [exporter 配置](../../deploy/observability/config/postgres-exporter/replication.yml)

本机 Docker 以 PostgreSQL 17.12 建立实际同步复制，exporter 0.15.0 以 `pg_monitor` 登录副本，Prometheus 3.1.0 抓取实际指标。五个阶段回执如下。

| 阶段 | `pg_up` | WAL 接收 | 延迟（秒） | 告警 |
| --- | ---: | ---: | ---: | --- |
| 同步副本健康 | 1 | 1 | 0 | inactive |
| 暂停回放后收到新 WAL | 1 | 1 | 11.199 | pending |
| 回放恢复 | 1 | 1 | 0 | inactive |
| WAL 网络断开 | 1 | 0 | 0 | pending → firing |
| WAL 网络恢复 | 1 | 1 | 0 | inactive |

Compose 配置渲染确认查询以只读方式挂载。部署同版本 Prometheus 2.54.1 校验并执行全部规则用例。五项 CT-30 Rust 合同通过。F2 仍为 74/84，其他未接入的业务指标与 exporter 采集继续按 13.5 验收。 [OpenSpec 清单](../../openspec/changes/f2-server-skeleton/tasks.md)
