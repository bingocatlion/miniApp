# F2 13.5 本地告警规则验收

本地监控配置已装配 mp-server 的平台告警、IM 更新兼容告警与 SLO 记录。修复后 Compose 的告警与组件配置路径都能解析到现有文件。

- Node 回归共 20 项通过，`promtool` 通过四份规则的解析和平台告警测试。
- 本机 Prometheus 规则 API 返回 83 条规则，覆盖设计文档中的 22 个告警 ID。
- CT-30 继续跟踪真实业务触发后的 `/metrics` 样本及 exporter 配置。规则加载验收在关闭指标抓取的本机进程执行。

[规则加载回执](../gates/evidence/f2-local-observability-rules-20261204/receipt.json)

## 2026-12-05 清单令牌告警

`A-MANIFEST-TOKEN` 已接入 HTTP 凭据拒绝计数。CT-30 从 `/metrics` 读取 `invalid`、`expired`、`revoked` 三类样本，规则测试覆盖从基线到持续拒绝峰值。其余应用指标与外部 exporter 的采集验收继续按 F2 13.5 跟踪。 [回归记录](../bugfix/BugFix-20261205-manifest-token-alert-counter.md)

## 2026-12-05 OAuth 令牌告警

Device 与开发者令牌入口现在共享固定标签的失败计数和刷新重用汇总。实际令牌路由与指标合同 6 项通过，隔离 PostgreSQL 17 的 OAuth 合同 16 项通过。两条刷新路径都从 `/metrics` 读到一次重用。Prometheus 校验普通授权失效、持续失败及持续重用三种场景。 [回归记录](../bugfix/BugFix-20261205-oauth-token-alert-counters.md)

## 2026-12-05 分析积压告警

配置了分析后端的工作进程导出最早未确认出箱行的年龄。隔离 PostgreSQL 17 和 ClickHouse 24 的 flusher 契约 8 项通过。指标端点显示断线后积压 3,601 秒、恢复后 0 秒、租约释放后样本移除。`A-ANALYTICS-LAG` 的规则用例覆盖 3,600 秒、持续窗口内外及恢复。 [回归记录](../bugfix/BugFix-20261205-analytics-flush-lag-alert.md)

## 2026-12-05 搜索回退告警

查询库按搜索面、配置引擎及实际兜底导出计数，告警仅计算配置了外部引擎的查询。PostgreSQL 17 与双引擎的查询合同 13 项通过，规则覆盖关闭、短时回退和持续超限。三条 HTTP 路由的接线已纳入 MVP2 搜索后端。 [本机回执](../gates/evidence/f2-search-fallback-alert-20261205/receipt.json) · [后端任务](../../openspec/changes/mvp2-search-backend/tasks.md)
