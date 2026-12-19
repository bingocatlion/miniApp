# mp-server 告警规则

`alerts.mp.rules.yml` 包含 [可观测性设计 §6](../../../../docs/detailed-design/ops/observability.md#6-告警规则阈值均为默认值) 的 22 个告警。告警的 `runbook` 标签对应 [部署手册 §13](../../../../docs/detailed-design/ops/deployment.md#13-事故分级与-runbook-索引)。本地 Compose 与服务端的 Prometheus 配置均加载平台规则、IM 兼容告警及 SLO 记录。

在 Prometheus 加载之前，先核对规则和运行数据：

```sh
promtool check rules crates/mp-server/config/prometheus/alerts.mp.rules.yml
promtool test rules crates/mp-server/config/prometheus/alerts.mp.tests.yml
cargo test -p mp-server --test alert_rules_contract_test
node scripts/ci/check-platform-alert-inputs.mjs /path/to/mp-server-metrics.txt
```

最后一步需要在运行中采集 `/metrics`，采集前触发已启用的业务处理器、就绪探测和各域 worker。脚本列出任何未观察到的服务指标。对于计数器和直方图，应验证触发后的样本或计数增量。

服务抓取数据提供 HTTP、日志脱敏、outbox 和就绪信号。其他业务事件依赖其域的实际实现，例如宿主签名在 f3 5.5，搜索降级和分析 flush 在 f4。生产规则启用前需要逐一实测这些来源。PostgreSQL、TLS、时钟指标分别依赖 postgres_exporter、blackbox_exporter 和 node_exporter。为同步副本的 PostgreSQL 抓取目标设置 `replication_role="sync"` 标签。Prometheus 自身提供 `up` 及本文件定义的 recording rules。

同步副本的 postgres_exporter 加载 [`replication.yml`](../../../../deploy/observability/config/postgres-exporter/replication.yml)，监控账号使用 `pg_monitor`。`pg_wal_receiver_streaming` 直接观测 `pg_stat_wal_receiver`。即使 `pg_up` 仍为 1 且复制延迟为 0，只要同步副本持续两分钟没有 streaming 接收器，`A-PG-REPL` 也会触发。同步角色标签随拓扑切换更新。 [postgres_exporter v0.15.0](https://github.com/prometheus-community/postgres_exporter/blob/v0.15.0/README.md)

快速燃烧率依据同一 SLO 的 5 分钟与 1 小时窗口，慢速燃烧率依据 6 小时窗口。规则采用服务请求计数监测 [SLO 目录](../../../../docs/detailed-design/nfr/slo-capacity-limits.md#1-slo30-天滚动窗口) 中八组 HTTP 请求。CDN、外部合成探测和异步处理需分别配置对应采集。
