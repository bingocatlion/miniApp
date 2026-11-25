# BF-20261125-23 平台总线选择与就绪探针

配置 `MQ_BACKEND=nats` 后，真实 API 进程启动了，但 `/api/v1/health/ready` 的结果一直缺少 `checks.mq`。NATS 离线时整个进程仍报告 `ready`，默认 Basu 的状态也无法观察。

旧启动路径校验了后端名称和编译特性。校验的总线选择没有传到服务装配，也没有为总线注册探针。

适配器校验现在返回总线后端，服务用它创建进程共享的 `PlatformBus`。Basu 始终可用。选用 NATS 时按需连接 Core NATS，首次连接失败可重试。就绪探针观察同一个总线客户端。其他必需依赖正常时，NATS 不可达报告 `degraded` 且 HTTP 为 200。

`nats_startup_runtime_test` 使用受限 PG17 登录启动真实 API，验证 NATS 离线启动、恢复、断连和重连，以及 Basu 在无可用 NATS 地址时仍然就绪。`startup_adapter_config_test` 验证未编译 `mq-nats` 时选择 NATS 以 2 退出，并报告缺失特性。
