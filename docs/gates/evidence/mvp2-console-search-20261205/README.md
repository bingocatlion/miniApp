# MVP2 控制台搜索运行验收

2026-12-05 接通 `dev.search` 和 `tenant.search`，使用隔离的 Docker PostgreSQL 18.6、Redis 7、Typesense 27.1 与 Meilisearch 1.12.8。控制台实际 API 通过 JWT 登录、Casbin 授权和租户上下文进入查询。开发者结果限当前有效成员组织。

- 真实 API 的初次用例收到 `404/3500`。将关闭占位路由放在已装配的业务路由之后，外部引擎关闭时应用、版本和组织查询均由 PostgreSQL 返回。真实请求涵盖同名对象隔离、字面 `%`、分页大小上限和未发布版本的 `null`。
- 迁移前，数据库版本投影的 `org_id` 和 `version_code` 两字段均缺失。迁移 0094 添加受限的版本投影读取函数，旧函数随滚动升级保留。已在隔离数据库事务内验证回滚与重新应用。
- Typesense 和 Meilisearch 均验证应用、版本、组织的索引选择，以及两租户和两个组织的隔离。将版本别名指向旧结构时回退到 PostgreSQL，切换到新结构后恢复索引查询。`mp-server routes --json` 包含两个控制台搜索方法。
- 类型目录哈希为 `c2269d10`。控制台版号可空，分发版号仍为整数。

服务回归 44 项、Rust 契约 292 项、生成器契约 54 项、控制台 SDK 214 项均通过。完成 2.1，OpenSpec 进度 2/10。1.2 仍需接通分发查询，2.2 仍需验收版本与组织的实际断线及恢复。 [任务清单](../../../../openspec/changes/mvp2-search-backend/tasks.md)
