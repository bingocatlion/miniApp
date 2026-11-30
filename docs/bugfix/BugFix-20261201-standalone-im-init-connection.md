# BF-20261201-01 独立 IM 网关的 `initConnection`

- 复现时，用平台 Auth 签发的凭据完成独立网关的 Noise 认证和 `updates.getState`。紧接着调用 `initConnection`，旧进程返回 `1005 Invalid constructor ID: -1043505495`。
- 独立进程在共享注册表安装 `initConnection` 和 `messages.getDhConfig`。请求继续经过会话认证、RPC 频控和审计。嵌套查询沿用外层认证上下文，DH 查询核对已验证的宿主列表。
- 独立和兼容入口共用 PostgreSQL 设备资料仓储。写入和读取按完整租户、应用、账号、设备范围执行。原生 `RETURNING` 在同一租户事务返回本次更新的版本，省去写后查询。ScyllaDB 适配沿用原接口和资料验证。
- WSS 合同检查嵌套 DH 查询返回缓存版本回执，并用受限 PostgreSQL 连接读取同一设备资料。测试请求中的嵌套 `app_id` 与真实宿主不同，持久化范围来自认证会话。关闭来源网关后，同一客户端在第二个网关完成恢复。
