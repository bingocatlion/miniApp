# f4 搜索任务快照

任务 8.3 提供 `SearchOutboxWriter::enqueue`。`TenantTx::run_outbox` 将写入绑定到调用方的业务事务与租户。小程序、版本和组织使用同一 PostgreSQL 序列，worker 通过文档引用读取最新业务状态。接入示例见 [搜索服务设计](../detailed-design/services/mp-search.md)。

RED 在真实 PG17 与 `mp_miniapp_app` 角色下运行到 enqueue 实现桩。GREEN 先分配 generation 41，再由业务唯一约束错误回滚，outbox 无该行。之后跨两个租户提交 generation 42–45，包含同一小程序的 Upsert 和 Delete，四条 payload 均为 SQL `NULL`。

PG17 严格执行 CT-23、CT-24、通用 outbox writer 和 relay 共 10 项，全部通过。旧 generation 过滤与合并同一文档的 Upsert、Delete 跟踪在 8.5。

任务 8.2 已完成。`IndexKind` 统一 outbox 中的逻辑名称、租户别名和物理名。小程序、版本、组织共享租户和代字段。小程序的中、英、日名称和描述按语言配置分词，同一语言的地区变体共用字段。

RED 中命名和 schema 测试触发实现桩。启用 schema 后，真实 Typesense 27.1 拒绝未索引的租户 facet，真实 Meilisearch 1.12.8 返回的设置缺少 `name_ja`。GREEN 中两个 loopback 原生引擎各成功建立三类索引并读回字段设置。命名单测、两项原生契约、两项原搜索集成测试和 PG17 CT-23 均通过。两个搜索 feature 的严格 Clippy 和无默认 feature 编译均通过。 [BF-20261124-14](../bugfix/BugFix-20261124-search-schema-adapters.md)
