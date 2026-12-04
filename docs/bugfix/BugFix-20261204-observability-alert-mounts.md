# BF-20261204-F2-OBS-MOUNTS-01 · 本地监控规则加载

两份 Prometheus 配置遗漏平台规则文件。Compose 同时从已搬移的 `crates/backend/config/` 读取十个告警规则、面板及采集配置。真实的 `docker compose config` 回归列出了这 12 个问题。

监控栈从 `crates/mp-server/config/` 挂载配置。平台规则和原有 IM 告警及 SLO 记录一起加载。Rust CI 在格式检查作业中校验 Compose 展开后的规则挂载和文件存在性。

20 项 Node 回归通过，`promtool` 检查四份规则并通过平台告警时间序列用例。本机 Prometheus 从 Compose 解析的规则挂载加载了 83 条规则，其中 22 个平台告警 ID 与可观测性设计 §6 一致。此次本机进程关闭抓取，服务端和外部 exporter 的指标采样仍属 CT-30。 [规则加载回执](../gates/evidence/f2-local-observability-rules-20261204/receipt.json)
