# 搜索回退告警指标

实际 PG17 搜索合同确认控制台在引擎不可用时回退，终端保持 `3501`。修复前 `/metrics` 缺少查询样本。Prometheus 规则用例还复现了主动关闭外部引擎时的误报。

搜索执行路径以固定的查询面、配置引擎和是否实际调用 PG 兜底计数。一条请求只增加一次；无效参数和分发侧主动关闭的请求未执行查询，保持原响应。告警计算中排除 `engine=none`。

本地 PostgreSQL 17、Typesense 27.1 和 Meilisearch 1.12.8 的 13 项搜索契约通过。Prometheus 验证主动关闭、短时回退和持续超限，无引擎构建检查通过。HTTP 路由接线由 MVP2 搜索后端跟踪。 [本机回执](../gates/evidence/f2-search-fallback-alert-20261205/receipt.json) · [MVP2 搜索后端](../../openspec/changes/mvp2-search-backend/proposal.md)
