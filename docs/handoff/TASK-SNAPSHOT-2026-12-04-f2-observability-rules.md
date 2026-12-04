# F2 13.5 本地告警规则验收

本地监控配置已装配 mp-server 的平台告警、IM 更新兼容告警与 SLO 记录。修复后 Compose 的告警与组件配置路径都能解析到现有文件。

- Node 回归共 20 项通过，`promtool` 通过四份规则的解析和平台告警测试。
- 本机 Prometheus 规则 API 返回 83 条规则，覆盖设计文档中的 22 个告警 ID。
- CT-30 继续跟踪真实业务触发后的 `/metrics` 样本及 exporter 配置。规则加载验收在关闭指标抓取的本机进程执行。

[规则加载回执](../gates/evidence/f2-local-observability-rules-20261204/receipt.json)
