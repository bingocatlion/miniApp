# Spec Delta

## Purpose

定义进程内 Basu 与可选 NATS 两种消息总线的选择方式与投递语义，明确总线只承载可丢失的通知类消息，需要持久与恰好一次语义的事件一律走 PostgreSQL outbox。

## ADDED Requirements

### Requirement: 总线后端选择
系统 SHALL 按 `MQ_BACKEND ∈ {basu, nats}` 选择总线，默认 `basu`；`nats` 需要 feature `mq-nats`，值非法或所选后端未编译时 MUST 启动失败；`nats` 不可达时启动不阻塞，就绪检查报告 `degraded`。

#### Scenario: 未编译 NATS
- **WHEN** 未启用 `mq-nats` 的二进制配置 `MQ_BACKEND=nats`
- **THEN** 启动失败并指明缺少 feature `mq-nats`

### Requirement: 总线不是真相源
业务事件（搜索投影、分析事件、Webhook、审计）SHALL 通过与业务同事务写入的 PostgreSQL outbox 传递；总线 MUST 只用于可丢失的通知（如缓存失效、策略重载提示），任何业务正确性不得依赖总线消息送达。

#### Scenario: 总线消息丢失
- **WHEN** 发布一次小程序更新后进程在总线消息投递前崩溃
- **THEN** 重启后 `search_outbox` 中对应行仍待处理并最终被投影，结果与消息送达时相同

### Requirement: Basu 进程内语义
`basu` 后端 SHALL 只在同一进程内投递，进程重启后未消费的消息丢失；同一主题内按发布顺序投递给每个订阅者。

#### Scenario: 主题内顺序
- **WHEN** 向同一主题依次发布消息 1、2、3
- **THEN** 订阅者按 1、2、3 的顺序收到

#### Scenario: 跨进程不可见
- **WHEN** 进程 A 的 basu 发布消息，进程 B 订阅同名主题
- **THEN** 进程 B 收不到该消息

### Requirement: 消费组单消费者
使用消费组订阅时，同一组内每条消息 SHALL 只交给一个消费者；不同组各自收到全部消息。

#### Scenario: 两个组
- **WHEN** 组 G1 有 2 个消费者、组 G2 有 1 个消费者，发布 10 条消息
- **THEN** G1 两个消费者合计收到 10 条且无重复，G2 收到 10 条

### Requirement: 发送重试
发送失败 SHALL 按配置的指数退避（初始退避、最大退避、倍数与抖动）重试至 `max_retries`，仍失败时返回错误并计数 `mp_mq_send_failures_total{backend}`，不阻塞调用方事务。

#### Scenario: 重试耗尽
- **WHEN** NATS 持续不可达且 `max_retries=3`
- **THEN** 发送共尝试 4 次后返回错误，指标增加 1

### Requirement: 两后端共用契约测试
`basu` 与 `nats` SHALL 通过同一组契约断言：主题创建与存在性、单条与批量发送、订阅、消费组、ack / nack、健康检查与 `backend_name`；NATS 用例以容器运行。

#### Scenario: 契约测试矩阵
- **WHEN** 在 CI 中以 `--features mq-nats` 运行 `mq_contract_test`
- **THEN** 同一测试集合对 basu 与 nats 两个后端全部通过
