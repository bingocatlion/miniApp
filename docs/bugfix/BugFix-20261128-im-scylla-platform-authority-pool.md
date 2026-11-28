# ScyllaDB 网关的平台 PostgreSQL 授权池

选择 ScyllaDB 仓储时，仓储管理器只持有 ScyllaDB 会话。平台 Wire2 启动之前错误地要求仓储管理器交出 PostgreSQL 连接池。启用数据库审计时，审计也需要同一个独立的 PostgreSQL 连接池。

启用平台 IM 的网关在通过迁移和服务角色检查后解析授权池。如果当前仓储使用 PostgreSQL，就复用原池。使用 ScyllaDB 时，通过现有 `DATABASE_URL` 打开 PostgreSQL 池。启动时授权、宿主推送凭据、审计和 PostgreSQL 就绪探针共用该池。端点仓储继续由 `DATABASE_BACKEND` 选择。

双后端构建的基准用例在缺少仓储 PostgreSQL 池时返回 `platform Wire2 credentials require PostgreSQL authority`。修复后的同一用例在抛弃式 PG17 执行真实查询，并验证传入的单连接池已经借出连接时，选出的池也没有空闲连接。

[IM 部署与运行](../detailed-design/services/mp-im.md#7-部署与运行)
