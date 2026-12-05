# MVP2 搜索断线、恢复与接入验收

2026-12-05 使用本机 Docker PostgreSQL 18、Redis 7、Typesense 27.1 和 Meilisearch 1.12.8。在受 PostgreSQL 行级安全约束的服务登录下启动真实 API。测试用 PostgreSQL 投影函数在两个引擎建立租户索引，随后关闭并重新绑定同一个本地转发端口。断线和恢复期间沿用同一个 API 进程和登录会话。

## HTTP 与分页

| 状态 | `dev.search` 版本 | `tenant.search` 版本及组织 | `dist.search` |
|---|---|---|---|
| 引擎健康 | `fallback=false`，25 个本组织版本 | `fallback=false`，26 个本租户版本及 24 个组织 | 签名请求返回稳定版 1043 |
| 转发端口关闭 | `fallback=true`，两页合计 25 项 | `fallback=true`，两类结果分别两页，合计 26 和 24 项 | HTTP 503，`3501` |
| 端口恢复 | 重新返回同一索引的授权范围 | 重新返回同一索引的租户结果 | 重新返回稳定版 1043 |
| 配置 `SEARCH_ENGINE=none` | `fallback=true`，25 项 | `fallback=true`，26 和 24 项 | HTTP 404，`3500` |

所有回退请求上限为 20 项。版本与组织的两页引用无重复。三个控制台查询将 `%`、`_` 和反斜杠同时作为字面字符，其中版本各匹配 24 条，组织匹配 1 条。返回使用公开引用，字段权限与登录会话保持一致。分发继续校验宿主签名、稳定发布与当前绑定。

## 真实指标与告警

以下是每个引擎各自独立进程的 `/metrics` 累计值。两个控制台路由共用固定 `surface=console` 标签，分发使用 `surface=dist`。

| 状态 | `console`，`fallback=false` | `console`，`fallback=true` | `dist`，`fallback=false` |
|---|---:|---:|---:|
| 引擎健康 | 3 | 0 | 1 |
| 断线后 | 3 | 9 | 2 |
| 恢复后 | 6 | 9 | 3 |
| `engine=none`，独立进程 | 0 | 9 | 0 |

用上述增量回放 Prometheus 规则，验证健康阶段安静、短时故障未达持续条件、连续回退触发 `A-SEARCH-DOWN`、恢复后清除，以及不把 `engine=none` 算进告警。生产规则阈值保持为五分钟速率中超过一半的外部引擎请求回退，持续十分钟。 [规则回放](../../../../crates/mp-server/config/prometheus/alerts.mp.tests.yml)

## 验收来源与交接

- 真实控制台会话和宿主签名覆盖认证、组织和租户隔离。真实分发合同覆盖显式语言、检测语言、默认语言、关键词及向量回退。
- 分发合同复验签名游标、跨宿主和跨租户拒绝、二次发布校验以及索引内残留的下架和解绑应用。 [分发验收](../mvp2-dist-search-20261205/README.md) · [混合搜索验收](../mvp2-dist-hybrid-search-20261205/README.md)
- D2.2 / T2.4 接入说明明确了生成 SDK 的参数、公开引用、分页、回退和目标菜单规则。 [接入指南](../../../server/console-search-integration.md)

服务及引擎合同 73 项、Rust 目录合同 284 项、控制台 SDK 214 项通过。类型检查、目录生成检查和 Prometheus 规则检查通过。OpenSpec 完成 2.2、4.1、4.2，累计 9/10。

SA-01 继续由 4.3 跟踪。当前实际路由清单包含 `dev.search`、`tenant.search` 和 `dist.search`，`dev.releases.create` 与 `dev.apps.delist` 仍待业务挂载。发布和下架的数据库种子用于验证搜索读路径。 [OpenSpec 任务](../../../../openspec/changes/mvp2-search-backend/tasks.md)
