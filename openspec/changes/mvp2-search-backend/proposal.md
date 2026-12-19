# Proposal

## Why

F4 已提供双引擎索引、租户过滤与 PostgreSQL 兜底。三个搜索方法仍缺业务路由，分发客户端和 MVP2 控制台因此无法使用这些能力，也缺少发布与下架全链路的搜索验收入口。

## What Changes

- 接入目录已有的 `dist.search`、`dev.search` 和 `tenant.search`，为三条路由提供明确的请求与结果类型。
- 分发查询按已验证宿主、租户套餐和索引语言执行，并在返回前用当前发布快照校验上架与宿主绑定。
- 开发者按当前成员组织检索应用和版本；租户按当前租户检索应用、版本和组织。控制台在外部引擎停机时使用受限的 PostgreSQL 查询。
- 使用本地 PostgreSQL、Typesense 和 Meilisearch 验证身份范围、分页、降级、索引滞后和搜索告警指标。

## Capabilities

### New Capabilities

- `platform/search-queries` 提供分发与控制台的认证搜索、查询范围、分页与故障行为。

### Modified Capabilities

（无）

## Impact

- 依赖 `f4-platform-adapters` 的搜索索引、投影与查询库，以及 F2/F3 的目录挂载、宿主签名、Casbin 和租户上下文。
- 涉及 `crates/mp-contract` 的生成源、`mp-server` 的分发和控制台路由，以及部署配置与验收脚本。
- 为 `mvp2-web-pages` 的 D2.2 和 T2.4 提供搜索接口；为 F4 的 SA-01 提供查询侧，完整流程同时需要实际发布和下架入口。
