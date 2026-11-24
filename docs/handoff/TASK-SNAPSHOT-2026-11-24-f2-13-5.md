# f2 13.5 告警定义和输入

- 21 条告警定义和 HTTP SLO recording rules 已写入 `crates/mp-server/config/prometheus/alerts.mp.rules.yml`。
- `promtool check rules` 和 `promtool test rules` 通过。访问耗时、探测状态、PG checkout、脱敏模式命中和 outbox 积压年龄的合同使用实际样本。
- RLS 缺失租户写入的拒绝通过连接池导出 `mp_db_rls_unset_rejections_total`。PG17 合同从写入到 `/metrics` 验证两类策略和多个域，同时覆盖正确租户、租户错配、worker 和 SQL 审计捕获。
- 用历史基线 `7aa4cb2` 实测 core + IM 迁移。角色和策略重复应用后结果一致，回退重建后 3831 行 schema 指纹一致。
- 13.5 的其余应用信号依赖分发、身份、审核、通知、搜索和分析的实际业务入口。外部 exporter 数据需在目标环境核对。
