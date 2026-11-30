# BF-20261201-09 ScyllaDB 空库无法启动兼容 IM 宿主

源码包的兼容宿主以 `DATABASE_BACKEND=scylla` 启动时，从部署选定的 keyspace 加载 Casbin 策略。旧版 11 条 CQL 迁移执行成功后，启动仍报 `unconfigured table casbin_rule`。只应用旧迁移并查询策略列，在另一新建 keyspace 复现了相同错误。

`000039_create_casbin_rule` 为新环境创建空策略表。主键为 `id`，与 ScyllaDB 仓储按 ID 删除策略的语句一致。`CREATE TABLE IF NOT EXISTS` 保留已有部署的表和记录。测试环境在应用迁移后读取全部策略列，提前发现初始化缺失。

本机 ScyllaDB 5.4.9 应用迁移后查询通过。重跑 `000039` 保留已有的测试策略，随后可按 ID 删除该策略。包内 `mp-migrate` 在 PostgreSQL 17.12 应用 `core,im` 的 92 条迁移。包内 `mp-server` 使用受限 PostgreSQL 登录启动，确认 Updates 选择 ScyllaDB、节点登记使用 Redis、事件总线接入 NATS JetStream。HTTPS 就绪响应的 `checks.im` 为 `ok`，`/ws/integrated` 的 WSS 升级返回 101。

本次覆盖空库初始化、宿主就绪和 WSS 升级。已认证收发及跨节点恢复由各自的场景验收。 [部署说明](../detailed-design/ops/deployment.md)
