# BF-20261125-20 Redis 缓存启动与就绪探针

启用 Redis 缓存后，`mp-server` 缺少 `REDIS_URL` 时仍初始化其他依赖。配置了 Redis 的真实 API 进程在连接中断时，`/api/v1/health/ready` 中的 `checks.redis.status` 仍为 `disabled`。

启动阶段已按 `CACHE_BACKEND` 检查 Cargo feature，但服务未创建平台 Redis 客户端。原有配置加载器会把未知模式回落为单节点，旧客户端的构造还会立即连接 Redis，无法用于需要带着故障启动的就绪探针。

服务启动读取并校验 `REDIS_URL` 和 `REDIS_MODE`，沿用原有 `RedisMode` 及种子设置。启动构造客户端时无网络访问。就绪探针发起 PING，连接失败返回固定摘要。现有可选探针逻辑在其他必需依赖正常时保持 HTTP 200。后续探针复查连接，恢复后报告 `ok`。

`startup_adapter_config_test` 覆盖缺失 URL、未知模式和日志脱敏。`redis_startup_runtime_test` 以受限 PostgreSQL 登录启动真实 API 进程，在隔离 Redis 连接中断和恢复时检查 HTTP 状态与 Redis 状态。
