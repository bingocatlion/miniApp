# 兼容网关停机等待已领取的授权和审核派发批次

五个派发循环原先在收到广播停机信号后自行退出。兼容网关只清除启动标记，停机调用没有等待它们结束。用修复前的宿主停住已经领取的授权自然过期批次时，测试报出 `shutdown returned before the claimed policy could commit`。

兼容宿主把授权会话 outbox、策略事件 outbox、授权策略自然过期、ScyllaDB 策略修复和审核 outbox 交给 `mp-im::BackgroundWorkers` 持有。同名任务在当前启动周期只登记一次。宿主仍提供各自的循环、仓储和配置。循环优先处理已有的停机信号，网关等待已领取批次结束后才关闭 Redis 并清理连接。 [共享任务生命周期](../../crates/mp-im/src/runtime.rs) [宿主装配](../../crates/mp-server/src/messaging/protocol_server/dispatchers.rs)

等待被取消时，原任务的 `JoinHandle` 仍由共享运行态持有。再次调用停机等待同一任务。宿主回归暂停已领取的策略处理，取消第一次停机等待，解除暂停后核对一次领取、一次写回。G2 使用正常的兼容 IM 宿主构建执行该回归。 [宿主回归](../../crates/mp-server/src/messaging/protocol_server.rs) [G2 配置](../../.github/workflows/im-g2.yml)

真实 Redis 下的共享 IM 与网关 900 项通过。兼容宿主的协议生命周期等 33 项与会话 outbox 2 项通过。基础 `mp-im/server` 与含 PostgreSQL、NATS 和 ScyllaDB 的兼容宿主编译成功。迁移依赖边界、21 项 CI 配置合同及 13 项 OpenSpec 严格校验通过。
