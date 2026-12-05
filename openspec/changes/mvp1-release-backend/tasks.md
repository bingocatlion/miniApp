# 发布生命周期实现任务

进入编码前阅读本地 `AI-TDD.md` 和 [Bug 修复索引](../../../BugFixIndex.md)。各阶段更新任务状态、记录验证回执并独立提交。

## 1. 发布创建

- [x] 1.1 接入 `dev.releases.create` 的路由、类型契约、`mp_rel_` 和共享租户组织授权；生成契约并验证路由清单、公开 ID 往返、Owner/Admin 正例以及 Viewer、跨组织和跨租户反例。
- [x] 1.2 实现聚合门禁和真实包校验，必要时以可逆迁移补齐受限读权限；以测试覆盖 3003 优先级、3300 完整门禁列表、审批/能力/scope/semver、对象键/大小/摘要、显式和默认套餐、历史用量及超额；有迁移时运行本地 up/down/up 和最小权限合约。
- [x] 1.3 实现灰度创建、全量替换、首次上架和共享事务写入，接入发布事件、审计、outbox 与提交后快照失效；用真实路由测试稳定与候选槽、3303、过期修订、并发同修订、幂等重放和副作用失败回滚，并提供创建 API 请求示例。

[发布创建本地验收回执](../../../docs/gates/evidence/mvp1-release-create-20261205/README.md)

## 2. 开发者下架

- [x] 2.1 接入 `dev.apps.delist` 的类型化原因校验及 listing 事务，保留活动发布，写入事件、审计、outbox 后失效快照；测试空原因、角色与非法起始状态、重放、版本 `offline`、清单拒绝与启动检查 `keep`，同步下架 API 示例。

## 3. 本地发布与搜索验收

- [x] 3.1 对 Typesense 和 Meilisearch 分别运行完整 SA-01，使用本地 Docker 依赖、真实开发者发布与下架 API、原生投影消费者和签名分发搜索。断言命中正确版本号、下架后过滤、最新 generation 完成及索引状态；保存可重跑命令和双引擎回执，再更新 [搜索任务 4.3](../mvp2-search-backend/tasks.md)。 [本地双引擎回执](../../../docs/gates/evidence/mvp2-search-sa01-20261205/README.md)

## 4. 补齐开发者发布生命周期

- [x] 4.1 接入 `dev.releases.list`，提供版本槽、可操作的发布引用与事件历史；用 HTTP 测试 Viewer、跨组织隔离、时间相同记录的确定性排序与续页，并记录列表接口及时间线示例。
- [x] 4.2 接入 `dev.releases.rollout`，复用门禁和事务写入，支持相等幂等、递增和按原号晋升；测试 10 → 30 → 100、旧稳定槽退出、缩量 3303、无副作用重放和终端分桶连续性，提供放量示例。 [本地历史与放量验收](../../../docs/gates/evidence/mvp1-release-history-rollout-20261205/README.md)
- [x] 4.3 接入 `dev.releases.rollback`，实现显式目标、历史稳定目标和撤销灰度；用 HTTP 测试丢包、外部应用目标、无历史、拒绝强制下架以及回滚版本号高于之前稳定和候选，并提供回滚示例。
- [x] 4.4 接入 `dev.apps.relist`，验证原因、恢复原活动槽和当前快照，保持强制下架授权边界；用 HTTP 合约验证上下架往返、版本号保持、禁止强制下架恢复和下游副作用，提供上架示例。

## 5. 开发者控制台接口集成验收

- [x] 5.1 用全量 Rust catalog、TypeScript SDK 和 PostgreSQL 集成合约验证六条路由同时注册，复核已提交事务能被分发读取；把可用的接口、合约版本和验证回执交给 [开发者控制台 D1.9](../mvp1-web-pages/tasks.md)。 [六接口验收与交接](../../../docs/gates/evidence/mvp1-release-lifecycle-20261205/README.md)
