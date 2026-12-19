# 发布生命周期后端

## Why

开发者发布、查询历史、放量、回滚和上下架已进入 API 目录，服务端目前已有审核结果、分发快照和搜索投影，仍缺少开发者发布生命周期入口。实现发布和下架后，搜索 SA-01 才能通过真实业务动作验收，开发者控制台 D1.9 也需要全部六条接口。

## What Changes

- 实现 `dev.releases.create/list/rollout/rollback` 和 `dev.apps.delist/relist`，覆盖租户与组织授权、发布门禁、版本槽和上下架状态机。
- 发布生命周期写入与发布事件、审计和所需 outbox 同事务提交，提交后失效分发快照。
- 先交付发布与下架，使用本地 Docker 的 PostgreSQL、Redis 和两种搜索引擎执行 SA-01，再完成开发者控制台所需的其余入口。

## Capabilities

### New Capabilities

- `platform/release-lifecycle` 提供组织范围内的开发者发布、发布历史、灰度放量、回滚及上下架。

### Modified Capabilities

## Impact

- 复用 `mp-server` 的 PostgreSQL 租户事务、幂等、outbox 与分发快照设施，按需补齐发布路由的类型契约和数据库最小权限。
- 为 `mvp2-search-backend` 的 SA-01 与 `mvp1-web-pages` 的 D1.9 提供前置能力。租户和平台强制上下架、宿主绑定审批由对应管理接口负责。

依据见 [发布服务设计](../../../docs/detailed-design/services/mp-release.md)、[状态机](../../../docs/detailed-design/db/state-machines.md)和[开发者 API 目录](../../../docs/detailed-design/api/catalog.md)。
