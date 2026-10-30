# Spec Delta

## Purpose

定义 Redis 缓存层的部署模式选择、键命名与租户分段、TTL 纪律、故障时的降级行为与一致性契约，使缓存永远只是加速层而不是真相源。

## ADDED Requirements

### Requirement: Redis 必选与模式选择
自 F 起 `REDIS_URL` SHALL 为必填配置，缺失时启动失败；部署模式按配置在 standalone、sentinel、cluster 三者中选择，模式名非法 MUST 启动失败。启动时 Redis 不可达不阻塞启动，就绪检查中 `checks.redis` 标为 `degraded` 而整体仍为 200。

#### Scenario: 缺少 REDIS_URL
- **WHEN** 未配置 `REDIS_URL` 启动 `mp-server`
- **THEN** 进程以非零码退出，日志指明 `REDIS_URL`

#### Scenario: 启动时 Redis 不可达
- **WHEN** 配置正确但 Redis 未启动时启动 `mp-server`
- **THEN** 服务启动，`/api/v1/health/ready` 返回 200 且 `checks.redis="degraded"`

### Requirement: 键前缀与环境隔离
所有业务代码 SHALL 只使用以 `mp:` 开头的逻辑键；客户端包装层 MUST 在发出命令前把开头的 `mp:` 替换为 `REDIS_KEY_PREFIX`（默认 `mp:{RUN_MODE}:`），业务代码不得绕过包装层直接发送原始命令。

#### Scenario: 物理键
- **WHEN** `RUN_MODE=staging` 时写入逻辑键 `mp:hostkey:hk_ABC`
- **THEN** Redis 中实际键为 `mp:staging:hostkey:hk_ABC`

#### Scenario: 非 mp: 开头的键
- **WHEN** 调用方以 `foo:bar` 作为逻辑键写入
- **THEN** 包装层拒绝该调用并返回编程错误，不发出命令

### Requirement: 租户数据键带租户分段
承载租户数据的缓存键 SHALL 采用 `mp:{tenant_id}:{domain}:…` 形式；租户作用域的缓存访问接口 MUST 以租户上下文为必填参数构造键，不接受调用方传入完整键，使跨租户读取在接口层不可表达。

#### Scenario: 发布快照键
- **WHEN** 租户 T 读取小程序 M 的发布快照缓存
- **THEN** 逻辑键为 `mp:T:manifest:M`

#### Scenario: 租户 A 无法读取 B
- **WHEN** 以租户 A 的上下文按 B 的资源 id 读取缓存
- **THEN** 构造出的键位于 `mp:A:` 下，不会命中 `mp:B:` 下的数据

### Requirement: 写入必须带 TTL
每次缓存写入 SHALL 带过期时间，包装层对无 TTL 的写入 MUST 拒绝；Redis 中业务键不得以永久键存在（租约互斥只用 PG，不用 Redis 锁）。

#### Scenario: 无 TTL 写入
- **WHEN** 调用方以不带 TTL 的方式写入 `mp:x:y`
- **THEN** 包装层返回编程错误，不发出命令

#### Scenario: 键空间巡检
- **WHEN** 契约测试结束后扫描 `mp:test:*` 并检查每个键的 `TTL`
- **THEN** 不存在 `TTL = -1` 的键

### Requirement: 缓存故障不影响正确性
缓存读写失败 SHALL NOT 作为错误返回给业务调用方：读失败视为未命中并回落真相源（PostgreSQL），写失败被忽略并计数 `mp_cache_errors_total{op}`；负结果（如吊销）MUST NOT 被缓存为"有效"。

#### Scenario: 读取时 Redis 断开
- **WHEN** Redis 断开时读取发布快照
- **THEN** 请求成功返回且数据来自 PostgreSQL，`mp_cache_errors_total{op="get"}` 增加

### Requirement: 三种模式共用契约测试
缓存包装层 SHALL 在 standalone、sentinel、cluster 三种模式上通过同一组契约断言：GET / SET EX / SET NX EX / DEL / EXPIRE / INCR 带 TTL / PUBLISH 与 SUBSCRIBE、前缀替换与 TTL 纪律。

#### Scenario: SET NX 语义
- **WHEN** 在三种模式上对同一键先后两次执行 `SET NX EX 600`
- **THEN** 三者都是第一次成功、第二次返回未设置

#### Scenario: 发布订阅
- **WHEN** 在三种模式上向 `mp:casbin:reload` 发布一条消息
- **THEN** 已订阅的客户端在 1 秒内收到该消息
