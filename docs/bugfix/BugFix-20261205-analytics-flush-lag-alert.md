# 分析积压告警指标

`A-ANALYTICS-LAG` 查询 `mp_analytics_flush_lag_seconds{backend}`。本机用隔离 PostgreSQL 17 和 ClickHouse 24 建立正常连接，随后停止专用回环转发。分析探针进入 degraded，正常 HTTP 服务保持就绪。flusher 将待投递事件保留在 PostgreSQL，指标端点缺少对应的 3,601 秒样本。

flusher 每次成功提交租约事务后，复用出箱快照里的最早待处理记录年龄。启用的后端以固定 `duckdb` 或 `clickhouse` 标签导出。重试中的行继续计入积压，恢复并清空后输出 0。工作进程交出租约时移除样本，避免将上一次租约的观测留在告警里。

Prometheus 规则用例验证了恰好 3,600 秒、尚未持续 15 分钟、持续超限和清空积压四种状态。

恢复同一回环地址后，待投递行从 1 降至 0，ClickHouse 样本从 3,601 秒降至 0。解除租约后样本消失。flusher 契约 8 项通过，零失败、零忽略。 [本机验收回执](../gates/evidence/f2-analytics-flush-lag-20261205/receipt.json)
