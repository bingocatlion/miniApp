# Spec Delta

## Purpose

为所有业务模块提供可靠处理保证：写请求的幂等重放、后台 worker 的租约互斥与栅栏、业务变更与 outbox 的同事务投递、持久异步任务、分区与过期数据维护、分级限流以及优雅停机。

## ADDED Requirements

### Requirement: 幂等键接收
所有面的 `POST/PUT/PATCH/DELETE` 请求 MUST 接受 `request_id`（body 字段、multipart 表单字段或请求头 `X-Request-Id`，UUID v7）；不是 UUID v7 的值 SHALL 被忽略并由服务端生成新的请求 id，此时该请求不参与幂等重放。

#### Scenario: 非 v7 请求 id
- **WHEN** 请求头 `X-Request-Id: 123`
- **THEN** 响应头 `X-Request-Id` 为服务端新生成的 UUID v7，且不写入幂等记录

### Requirement: 幂等重放与冲突
服务端 MUST 以 `(tenant_id, surface, principal, request_id)` 为键、在业务事务内保存请求哈希、状态码与响应，保留 24 小时；同键同哈希的重复请求 SHALL 返回首次响应（相同状态码与 body）并带头 `X-Idempotent-Replay: true`，不再执行业务；同键不同哈希 MUST 返回 HTTP 409 `code=3900`。

#### Scenario: 重放
- **WHEN** 同一主体用相同 `request_id` 与相同 body 重复调用已挂载的写接口
- **THEN** 第二次响应与第一次状态码、body 相同，带 `X-Idempotent-Replay: true`，业务表只有一次写入

#### Scenario: 同键不同内容
- **WHEN** 同一主体用相同 `request_id` 但不同 body 再次调用
- **THEN** 响应 HTTP 409 `code=3900`

#### Scenario: 不同主体同键
- **WHEN** 两个不同用户使用相同 `request_id` 各调用一次
- **THEN** 两次都正常执行，互不重放

### Requirement: 并发重复请求只执行一次
同键同哈希的请求并发到达时，业务副作用 MUST 只发生一次，后到者 SHALL 在首个请求提交后得到重放响应；首个请求的事务回滚时不保存幂等记录，后续同键请求 SHALL 重新执行。

#### Scenario: 并发提交
- **WHEN** 10 个相同 `request_id` 与 body 的请求同时到达
- **THEN** 业务表只新增 1 行，1 个响应无重放头，其余 9 个带 `X-Idempotent-Replay: true` 且 body 相同

#### Scenario: 首次失败可重试
- **WHEN** 首次请求因 `code=3901` 回滚，客户端修正后用同一 `request_id` 与同一 body 重试
- **THEN** 第二次请求被执行而不是重放

### Requirement: worker 租约互斥
同名后台 worker 在全部实例中 MUST 同一时刻至多一个持有者处理；租约存于 `mp_platform.worker_lease`，默认 `lease_ttl = 30s`，持有者 SHALL 每 `lease_ttl/3` 续约，续约影响 0 行时立即停止处理（失主）。租约过期后其他实例 MUST 能接手。

#### Scenario: 两实例竞争
- **WHEN** 两个实例同时启动名为 `ttl_cleaner` 的 worker
- **THEN** 只有一个实例获得租约并执行 tick，另一个按间隔重试

#### Scenario: 持有者失联后接手
- **WHEN** 持有者进程被强制终止，30 秒后租约过期
- **THEN** 另一实例在下一次重试时获得租约，`fencing` 比之前大 1

### Requirement: 栅栏阻止旧持有者写入
租约每次换主 MUST 使 `fencing` 加 1；worker 的每个写事务开头 SHALL 校验 `(name, holder, fencing)` 仍有效且未过期，校验失败时事务回滚且 worker 停止，旧持有者的任何写入不得提交。

#### Scenario: 暂停后恢复的旧持有者
- **WHEN** 持有者 A 暂停 40 秒期间 B 接手（`fencing` 从 5 变 6），A 恢复后尝试提交一批处理
- **THEN** A 的事务被回滚，该批数据保持未处理状态，由 B 处理

### Requirement: 有界批处理与退避
worker 每次拉取 MUST 使用 `FOR UPDATE SKIP LOCKED` 且不超过 `batch_limit`（默认 1000）；本轮处理数达到上限时 SHALL 立即进入下一轮，为 0 时休眠 `interval`；tick 出错时 MUST 按 1s 起倍增至 30s 退避，并累加 `mp_worker_tick_errors_total{name}`。

#### Scenario: 积压超过一批
- **WHEN** 待处理行为 2500 条
- **THEN** worker 连续三轮分别处理 1000、1000、500 条，三轮之间无休眠

#### Scenario: 连续失败退避
- **WHEN** tick 连续失败 6 次
- **THEN** 相邻重试间隔依次约为 1、2、4、8、16、30 秒，错误计数为 6

### Requirement: outbox 与业务同事务写入
业务变更产生的 outbox 记录（搜索、分析、Webhook、邮件）MUST 与业务变更在同一数据库事务中写入；业务事务回滚时 SHALL 不留下 outbox 记录，提交后 outbox 记录 MUST 至少被投递一次，投递成功后标记为已处理。

#### Scenario: 业务回滚
- **WHEN** 写入业务行与 `search_outbox` 行后事务因后续错误回滚
- **THEN** `search_outbox` 中不存在该行

#### Scenario: 投递失败重试
- **WHEN** 投递处理器对某 outbox 行第一次返回错误
- **THEN** 该行 `attempts` 加 1、保持未处理且 `next_attempt_at` 延后 1 秒；到期后再次投递，成功后标记为已处理

#### Scenario: 重试退避可跨进程恢复
- **WHEN** 某 outbox 行连续投递失败
- **THEN** source 将重试时间持久化为指数退避（1、2、4、8、16、30 秒封顶），worker 重启后仍只拉取到期记录

#### Scenario: 积压指标
- **WHEN** `search_outbox` 有 42 行未处理
- **THEN** `/metrics` 中 `mp_outbox_pending{domain="search"}` 为 42

### Requirement: 持久异步任务
导出与用户删除等长任务 MUST 创建 `mp_platform.async_job(state='pending')` 并立即返回 `{job_id}`；任务执行器 SHALL 推进 `pending → running → done`（写 `result_ref`）或在 `attempts ≥ 3` 后置 `failed`；执行器换主时，旧持有者遗留的 `running` 任务 MUST 回到 `pending` 继续执行。

#### Scenario: 正常完成
- **WHEN** 创建 `kind='audit_export'` 任务
- **THEN** 接口立即返回 `job_id`，任务最终 `state='done'` 且 `result_ref` 非空

#### Scenario: 三次失败
- **WHEN** 任务处理连续失败 3 次
- **THEN** `state='failed'`、`attempts=3`，不再被拉取

#### Scenario: 执行中崩溃
- **WHEN** 执行器在任务 `running` 时进程崩溃，另一实例接手租约
- **THEN** 该任务回到 `pending` 并被新执行器完成

### Requirement: 分区维护
分区维护 worker MUST 每日为 `access_token`、`device_session` 预建未来 7 天的日分区并删除超过 8 天的日分区；每月为 `audit_log`、`analytics_outbox`、`webhook_delivery`、`release_event` 预建未来 3 个月分区。前三者 SHALL 按保留规则删除过期月分区；`release_event` MUST 永久保留。`audit_log` 分区 SHALL 在删除前先导出归档；worker 仅通过受限的 `SECURITY DEFINER` 分区接口执行 DDL。

#### Scenario: 日分区滚动
- **WHEN** 分区维护在某日运行
- **THEN** 未来 7 天的日分区均存在，创建日早于 8 天前的日分区不存在

#### Scenario: 月分区滚动
- **WHEN** 分区维护在 12 月运行
- **THEN** 当前月和未来 2 个月分区均存在，`release_event` 的旧分区仍存在

#### Scenario: 审计分区先归档
- **WHEN** 某 `audit_log` 月分区超过保留期且归档导出失败
- **THEN** 该分区不被删除，worker 记录错误并在下一轮重试

#### Scenario: 审计归档成功
- **WHEN** 归档接口成功写入完整分区并返回
- **THEN** worker 记录归档回执后删除分区，回执保留作审计证据

### Requirement: 过期数据有界清理
TTL 清理 worker MUST 按每批至多 1000 行删除或推进 `expires_at` 已过期的记录（含 `idempotency_key` 24 小时过期），单批之间释放事务，SHALL NOT 以单个大事务清理全部过期数据。

#### Scenario: 大量过期幂等键
- **WHEN** 存在 5000 条过期 `idempotency_key`
- **THEN** 清理分 5 个事务完成，每个事务删除 1000 条

### Requirement: 分级限流
服务端 MUST 提供三级限流并在超限时返回 HTTP 429 `code=1005`、`Retry-After`：每 IP（公开面与授权中心面，默认 60 秒 120 次）、每租户（控制台与开放 API，按套餐 `rate_limit_rpm`，基础 600、标准 3000）、每凭据（清单令牌 60 rpm、OAuth 客户端 token 端点 300 rpm 等，默认值可配置）。租户级限流 SHALL 在身份解析之后执行。所有被限流面的响应 MUST 带 `RateLimit-Limit`、`RateLimit-Remaining`、`RateLimit-Reset`。

#### Scenario: IP 超限
- **WHEN** 同一 IP 在 60 秒内第 121 次请求公开面
- **THEN** 响应 HTTP 429 `code=1005`，带 `Retry-After` 与 `RateLimit-Remaining: 0`

#### Scenario: 租户套餐限额
- **WHEN** 基础套餐租户在 1 分钟内第 601 次请求控制台
- **THEN** 响应 HTTP 429 `code=1005`，同一时间其他租户请求不受影响

#### Scenario: 正常请求带额度头
- **WHEN** 租户首次请求控制台
- **THEN** 响应带 `RateLimit-Limit: 600` 与 `RateLimit-Remaining: 599`

### Requirement: 限流在 Redis 不可用时降级
Redis 不可用时限流 MUST 退化为进程内固定窗口，每实例阈值为全局阈值除以实例数；限流故障 SHALL NOT 使请求失败。

#### Scenario: Redis 宕机
- **WHEN** Redis 不可达、实例数配置为 3、IP 阈值 120 / 60s
- **THEN** 单实例对同一 IP 在 60 秒内的第 41 次请求返回 `code=1005`，前 40 次正常处理

### Requirement: 优雅停机
收到 SIGTERM 或 SIGINT 后服务 MUST 立即使 `/api/v1/health/ready` 返回 503，等待 `SHUTDOWN_DRAIN_SECS`（默认 5s）后取消全部 worker（上限 30s，结束时删除自己持有的租约行），再停止 HTTP 服务并等待在途请求（上限 15s），最后以退出码 0 结束。

#### Scenario: 停机期间在途请求
- **WHEN** 发送 SIGTERM 时有一个耗时 3 秒的请求在处理
- **THEN** `/ready` 立即 503，该请求正常完成，进程退出码 0

#### Scenario: 停机释放租约
- **WHEN** 持有 `partition_maintainer` 租约的实例收到 SIGTERM
- **THEN** 退出前 `worker_lease` 中该名称、该 holder 的行被删除，其他实例可立即获得租约
