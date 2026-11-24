# f2 13.5 告警定义和输入

- 21 条告警定义和 HTTP SLO recording rules 已写入 `crates/mp-server/config/prometheus/alerts.mp.rules.yml`。
- `promtool check rules` 和 `promtool test rules` 通过。访问耗时、探测状态、PG checkout、脱敏模式命中和 outbox 积压年龄的合同使用实际样本。
- 完整验收仍需指标生产者。RLS 未设租户拒绝计数待接入。身份、审核、通知、搜索、分析等信号依赖相应业务链。外部 exporter 数据需在目标环境核对。
- 3.5 实测发现无 IM 的 Scylla 组合错误收入 IM 租户映射测试，继续修正测试目标门控。
